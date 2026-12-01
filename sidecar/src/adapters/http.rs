use crate::*;
use reqwest::{Client, RequestBuilder, Response};
use serde::Deserialize;
use serde_json::json;

pub struct HttpPlatform {
    base: String,
    secret: crate::adapters::production::Secret,
    client: Client,
}
impl std::fmt::Debug for HttpPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpPlatform")
            .field("base", &self.base)
            .field("secret", &self.secret)
            .finish_non_exhaustive()
    }
}
impl HttpPlatform {
    pub fn new(base: &str, secret: String) -> Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Ok(Self {
            base: base.trim_end_matches('/').into(),
            secret: crate::adapters::production::Secret::new(secret),
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
    fn url(&self, path: &str) -> String {
        format!("{}/api/{path}", self.base)
    }
}
// Invite URLs contain a credential. Strip URLs before propagating transport errors.
async fn send(req: RequestBuilder) -> Result<Response> {
    checked(req.send().await.map_err(reqwest::Error::without_url)?)
}
/// A refused bot token is `PlatformError::Unauthorized` (the scheduler signs in
/// again); any other non-success status is an error without the URL.
fn checked(res: Response) -> Result<Response> {
    if res.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(PlatformError::Unauthorized.into());
    }
    Ok(res.error_for_status().map_err(reqwest::Error::without_url)?)
}
#[derive(Deserialize)]
struct Auth {
    token: String,
}
#[derive(Deserialize)]
struct League {
    id: i64,
    archived_at: Option<Instant>,
}
#[derive(Deserialize)]
struct Event {
    id: i64,
}
#[derive(Deserialize)]
struct View {
    event: Event,
    stages: Vec<Stage>,
}
#[derive(Deserialize)]
struct Stage {
    groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Group {
    matches: Vec<Card>,
}
#[derive(Deserialize)]
struct LineupPlayer {
    id: i64,
}
#[derive(Deserialize)]
struct CardLineups {
    team_a: Vec<LineupPlayer>,
    team_b: Vec<LineupPlayer>,
}
#[derive(Deserialize)]
struct Card {
    id: i64,
    team_a: Option<Team>,
    team_b: Option<Team>,
    lineups: Option<CardLineups>,
    format: Format,
    scheduled_start: Option<Instant>,
    lock: Lock,
    my_prediction: Option<i64>,
    #[serde(default)]
    my_mvp_left_lineup: bool,
}
#[derive(Deserialize)]
struct RawMatchesView {
    event: Event,
    stages: Vec<RawStageView>,
}
#[derive(Deserialize)]
struct RawStageView {
    ordinal: u8,
    kind: String,
    groups: Vec<serde_json::Value>,
}
#[derive(Deserialize)]
struct Lock {
    can_predict: bool,
}
#[async_trait::async_trait]
impl LeaguePlatform for HttpPlatform {
    async fn login(&self, b: &BotProfile) -> Result<String> {
        let profile = json!({
            "bot_key": b.bot_key,
            "nickname": b.nickname,
            "avatar_url": b.avatar_url,
            "language": b.language.as_deref().unwrap_or("en"),
        });
        let req = self
            .client
            .post(self.url("auth/bot"))
            .bearer_auth(self.secret.expose())
            .json(&profile);
        // A 401 here is the shared secret, not a bot token.
        let res = send(req).await.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> {
            if e.is::<PlatformError>() {
                "the Bot secret was refused (401 unauthorized)".into()
            } else {
                e
            }
        })?;
        Ok(res.json::<Auth>().await?.token)
    }
    async fn join(&self, token: &str, invite: &str) -> Result<Join> {
        let url = reqwest::Url::parse(invite).ok();
        let Some(code) = url.as_ref().and_then(|url| {
            url.path().strip_prefix("/join/").filter(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
        }) else {
            return Ok(Join::InviteInvalid);
        };
        let res = self
            .client
            .post(self.url(&format!("invites/{code}/join")))
            .bearer_auth(token)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        let status = res.status();
        if matches!(
            status,
            reqwest::StatusCode::CONFLICT | reqwest::StatusCode::NOT_FOUND
        ) {
            let body = res
                .json::<serde_json::Value>()
                .await
                .map_err(reqwest::Error::without_url)?;
            return match body["error"]["code"].as_str() {
                Some("league_archived") => Ok(Join::LeagueArchived),
                Some("invite_invalid") => Ok(Join::InviteInvalid),
                _ => Err(format!("joining through an Invite Link answered {status}").into()),
            };
        }
        checked(res)?;
        Ok(Join::Member)
    }
    async fn leagues(&self, token: &str) -> Result<Vec<i64>> {
        let leagues = send(self.client.get(self.url("leagues")).bearer_auth(token))
            .await?
            .json::<Vec<League>>()
            .await?;
        Ok(leagues
            .into_iter()
            .filter(|l| l.archived_at.is_none())
            .map(|l| l.id)
            .collect())
    }
    async fn matches(&self, token: &str, league: i64) -> Result<Vec<(Match, bool)>> {
        Ok(self
            .match_cards(token, league)
            .await?
            .into_iter()
            .map(|c| (c.game, c.has_pick))
            .collect())
    }
    async fn match_cards(&self, token: &str, league: i64) -> Result<Vec<MatchCard>> {
        let view = send(
            self.client
                .get(self.url(&format!("leagues/{league}/matches")))
                .bearer_auth(token),
        )
        .await?
        .json::<View>()
        .await?;
        Ok(view
            .stages
            .into_iter()
            .flat_map(|s| s.groups)
            .flat_map(|g| g.matches)
            .filter(|m| m.lock.can_predict)
            .filter_map(|m| {
                Some(MatchCard {
                    game: Match {
                        id: m.id,
                        event_id: view.event.id,
                        team_a: m.team_a?,
                        team_b: m.team_b?,
                        format: m.format,
                        scheduled_start: m.scheduled_start,
                    },
                    has_pick: m.my_prediction.is_some(),
                    lineups: m.lineups.map(|l| MatchLineups {
                        team_a: l.team_a.into_iter().map(|p| p.id).collect(),
                        team_b: l.team_b.into_iter().map(|p| p.id).collect(),
                    }),
                    mvp_left_lineup: m.my_mvp_left_lineup,
                })
            })
            .collect())
    }
    async fn results(&self, token: &str, league: i64) -> Result<Vec<MatchOutcome>> {
        let view = send(
            self.client
                .get(self.url(&format!("leagues/{league}/matches")))
                .bearer_auth(token),
        )
        .await?
        .json::<serde_json::Value>()
        .await?;
        Ok(parse_results(&view))
    }
    async fn publish_monitoring(&self, report: &serde_json::Value) -> Result<()> {
        send(
            self.client
                .put(self.url("ops/monitoring"))
                .bearer_auth(self.secret.expose())
                .json(report),
        )
        .await?;
        Ok(())
    }
    async fn standing(&self, token: &str, league: i64) -> Result<Option<Standing>> {
        let get = |path: String| {
            let req = self.client.get(self.url(&path)).bearer_auth(token);
            async move { Ok::<_, Box<dyn std::error::Error + Send + Sync>>(send(req).await?.json::<serde_json::Value>().await?) }
        };
        let me = get("me".into()).await?;
        let board = get(format!("leagues/{league}/leaderboard")).await?;
        let view = get(format!("leagues/{league}/matches")).await?;
        Ok(parse_standing(&me, &board, &view))
    }
    async fn submit(&self, token: &str, league: i64, game: i64, pick: &Prediction) -> Result<()> {
        send(
            self.client
                .put(self.url(&format!("leagues/{league}/matches/{game}/prediction")))
                .bearer_auth(token)
                .json(pick),
        )
        .await?;
        Ok(())
    }
    async fn pickem_stages(&self, token: &str, league: i64) -> Result<Vec<StagePickem>> {
        let view = send(
            self.client
                .get(self.url(&format!("leagues/{league}/matches")))
                .bearer_auth(token),
        )
        .await?
        .json::<RawMatchesView>()
        .await?;

        let mut out = Vec::new();
        for stage in view.stages {
            if !matches!(stage.kind.as_str(), "swiss" | "playoffs") {
                continue;
            }
            let res = self
                .client
                .get(self.url(&format!(
                    "leagues/{league}/stages/{}/pickem",
                    stage.ordinal
                )))
                .bearer_auth(token)
                .send()
                .await
                .map_err(reqwest::Error::without_url)?;
            if res.status() == reqwest::StatusCode::NOT_FOUND {
                continue;
            }
            let mut pv = checked(res)?
                .json::<serde_json::Value>()
                .await
                .map_err(reqwest::Error::without_url)?;

            let locks_at: Option<Instant> = serde_json::from_value(pv["lock"]["locks_at"].clone())?;
            let locked = pv["lock"]["locked"].as_bool().unwrap_or(false);
            let can_edit = pv["lock"]["can_edit"].as_bool().unwrap_or(false);
            let my_updated_at: Option<Instant> = if pv["my_pickem"].is_null() {
                None
            } else {
                serde_json::from_value(pv["my_pickem"]["updated_at"].clone())?
            };
            let teams: Vec<Team> = serde_json::from_value(pv["teams"].clone())?;

            let mut leaf_slots = std::collections::HashSet::new();
            if let Some(slots) = pv["bracket"]["slots"].as_array() {
                for s in slots {
                    if s["leaf"].as_bool() == Some(true)
                        && let (Some(r), Some(slot)) =
                            (s["rounds_before_final"].as_u64(), s["slot"].as_u64())
                    {
                        leaf_slots.insert((r as u8, slot as u8));
                    }
                }
            }

            let mut opening_matches = Vec::new();
            let parse_card = |m: &serde_json::Value| -> Option<Match> {
                let card: Card = serde_json::from_value(m.clone()).ok()?;
                Some(Match {
                    event_id: view.event.id,
                    id: card.id,
                    team_a: card.team_a?,
                    team_b: card.team_b?,
                    format: card.format,
                    scheduled_start: card.scheduled_start,
                })
            };

            if stage.kind == "swiss" {
                let r1_groups: Vec<&serde_json::Value> = stage
                    .groups
                    .iter()
                    .filter(|g| {
                        g["kind"].as_str() == Some("record")
                            && g["wins"].as_u64() == Some(0)
                            && g["losses"].as_u64() == Some(0)
                    })
                    .collect();
                let source_groups: Vec<&serde_json::Value> = if r1_groups.is_empty() {
                    stage.groups.iter().collect()
                } else {
                    r1_groups
                };
                for g in source_groups {
                    if let Some(ms) = g["matches"].as_array() {
                        opening_matches.extend(ms.iter().filter_map(parse_card));
                    }
                }
            } else {
                for g in &stage.groups {
                    if g["kind"].as_str() == Some("playoff_round")
                        && let Some(r) = g["rounds_before_final"].as_u64()
                        && let Some(ms) = g["matches"].as_array()
                    {
                        for m in ms {
                            if let Some(s) = m["bracket_slot"].as_u64()
                                && leaf_slots.contains(&(r as u8, s as u8))
                                && let Some(parsed) = parse_card(m)
                            {
                                opening_matches.push(parsed);
                            }
                        }
                    }
                }
            }

            if let Some(obj) = pv.as_object_mut() {
                obj.insert("groups".into(), serde_json::Value::Array(stage.groups));
            }

            out.push(StagePickem {
                event_id: view.event.id,
                ordinal: stage.ordinal,
                locks_at,
                locked,
                can_edit,
                my_updated_at,
                teams,
                opening_matches,
                stage: pv,
            });
        }
        Ok(out)
    }
    async fn submit_pickem(
        &self,
        token: &str,
        league: i64,
        stage: u8,
        payload: &serde_json::Value,
    ) -> Result<bool> {
        let res = self
            .client
            .put(self.url(&format!("leagues/{league}/stages/{stage}/pickem")))
            .bearer_auth(token)
            .json(payload)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        if res.status() == reqwest::StatusCode::CONFLICT {
            let body = res
                .json::<serde_json::Value>()
                .await
                .map_err(reqwest::Error::without_url)?;
            if matches!(
                body["error"]["code"].as_str(),
                Some("pickem_locked" | "league_archived")
            ) {
                return Ok(false);
            }
            return Err("pickem conflict".into());
        }
        checked(res)?;
        Ok(true)
    }
}

/// The bot's standing from `GET /me`, the Leaderboard and the Match view.
/// `None` when the bot is not on the Leaderboard.
/// The Matches of a League's Matches view that have a result: `finished` with
/// its winner (a Void has none) and `cancelled` (always a Void).
pub(crate) fn parse_results(view: &serde_json::Value) -> Vec<MatchOutcome> {
    view["stages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|s| s["groups"].as_array().into_iter().flatten())
        .flat_map(|g| g["matches"].as_array().into_iter().flatten())
        .filter_map(|m| {
            let winner = match m["status"].as_str()? {
                "finished" => m["winner"].as_i64(),
                "cancelled" => None,
                _ => return None,
            };
            Some(MatchOutcome {
                match_id: m["id"].as_i64()?,
                winner,
            })
        })
        .collect()
}

pub(crate) fn parse_standing(
    me: &serde_json::Value,
    board: &serde_json::Value,
    view: &serde_json::Value,
) -> Option<Standing> {
    let id = me["id"].as_i64()?;
    let mut own = None;
    let mut opponents = Vec::new();
    for row in board["rows"].as_array()? {
        let points = row["points"].as_i64()?;
        if row["user_id"].as_i64()? == id {
            own = Some(points);
        } else {
            opponents.push(points);
        }
    }
    let unpublished = view["stages"]
        .as_array()?
        .iter()
        .flat_map(|s| s["groups"].as_array().into_iter().flatten())
        .flat_map(|g| g["matches"].as_array().into_iter().flatten())
        .filter(|m| matches!(m["status"].as_str(), Some("upcoming" | "live")))
        .count();
    Some(Standing {
        own: own?,
        opponents,
        unpublished,
    })
}

#[cfg(test)]
mod standing_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn standing_from_the_three_responses() {
        let me = json!({"id": 7});
        let board = json!({"rows": [
            {"place": 1, "user_id": 3, "points": 5},
            {"place": 2, "user_id": 7, "points": 4},
            {"place": 3, "user_id": 9, "points": 1},
        ]});
        let view = json!({"stages": [{"groups": [{"matches": [
            {"status": "finished"}, {"status": "upcoming"}, {"status": "live"}, {"status": "cancelled"}
        ]}]}]});
        assert_eq!(
            parse_standing(&me, &board, &view),
            Some(Standing { own: 4, opponents: vec![5, 1], unpublished: 2 })
        );
        assert_eq!(parse_standing(&json!({"id": 1}), &board, &view), None);
    }
}
