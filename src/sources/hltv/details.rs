use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hltv_client::{
    DEFAULT_MIN_INTERVAL_SECS, GuardConfig, GuardError, GuardStore, GuardedClient, IosVersion,
    LogAlert, PathPolicy, StopRecord, StoreError, TokioPause, build_transport,
    match_page::parse_match_details,
};
use sqlx::SqlitePool;

use crate::domain::{MatchId, TeamId};
use crate::ports::{Clock, Lineup, LineupPlayer, MatchDetails, SeriesPlayerTotal, SourceError};

use super::BASE;

const SERVER_DAILY_BUDGET: u32 = 120;

pub(crate) fn production_guard(
    db: SqlitePool,
    clock: Arc<dyn Clock>,
) -> Result<GuardedClient, String> {
    let ios = IosVersion::from_seed(clock.now().timestamp() as u64);
    let transport = build_transport(BASE, ios.major).map_err(|e| e.to_string())?;
    GuardedClient::new(
        GuardConfig {
            daily_budget: SERVER_DAILY_BUDGET,
            concurrency: 1,
            min_interval: Duration::from_secs(DEFAULT_MIN_INTERVAL_SECS),
            policy: PathPolicy::MatchesOnly,
            user_agent: ios.user_agent()?,
        },
        transport,
        Arc::new(SqliteGuardStore(db)),
        Arc::new(LogAlert),
        Arc::new(GuardClock(clock)),
        Arc::new(TokioPause),
    )
}

pub(super) async fn fetch(
    client: &GuardedClient,
    db: &SqlitePool,
    id: MatchId,
    clock: &dyn Clock,
) -> Result<MatchDetails, SourceError> {
    let expected_path = format!("{BASE}/matches/{id}/");
    let canonical_url: Option<String> = sqlx::query_scalar(
        "SELECT canonical_url FROM match_detail_polls WHERE match_id = ? AND canonical_url IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(|error| SourceError::Unavailable(error.to_string()))?;
    let url = canonical_url
        .filter(|url| url.starts_with(&expected_path))
        .unwrap_or_else(|| format!("{expected_path}match"));
    let page = client.fetch(&url).await.map_err(|error| match error {
        GuardError::Stopped(stop) => SourceError::Stopped(stop.to_string()),
        other => SourceError::Unavailable(other.to_string()),
    })?;
    match page.status {
        200 => {}
        404 => return Err(SourceError::NotFound),
        status => {
            return Err(SourceError::Unavailable(format!(
                "HLTV Match {id}: HTTP {status}"
            )));
        }
    }
    if !page.final_url.starts_with(&expected_path) {
        return Err(SourceError::Parse(format!(
            "HLTV redirected Match {id} to a different page"
        )));
    }
    if page.final_url != url {
        sqlx::query(
            "INSERT INTO match_detail_polls (match_id, canonical_url)
             SELECT id, ? FROM matches WHERE id = ?
             ON CONFLICT (match_id) DO UPDATE SET canonical_url = excluded.canonical_url",
        )
        .bind(&page.final_url)
        .bind(id)
        .execute(db)
        .await
        .map_err(|error| SourceError::Unavailable(error.to_string()))?;
    }
    let details = parse_match_details(id.0, &page.final_url, clock.now(), &page.body)
        .map_err(|error| SourceError::Parse(error.to_string()))?;
    Ok(MatchDetails {
        lineups: details
            .lineups
            .into_iter()
            .map(|lineup| Lineup {
                team_id: TeamId(lineup.team_id),
                players: lineup
                    .players
                    .into_iter()
                    .map(|player| LineupPlayer {
                        id: player.player_id,
                        nickname: player.nickname,
                    })
                    .collect(),
            })
            .collect(),
        player_stats: details.series_totals.map(|stats| {
            stats
                .into_iter()
                .map(|player| SeriesPlayerTotal {
                    team_id: TeamId(player.team_id),
                    player_id: player.player_id,
                    nickname: player.nickname,
                    rating: player.rating,
                    rating_version: player.rating_version,
                    maps_played: player.maps_played,
                })
                .collect()
        }),
    })
}

struct GuardClock(Arc<dyn Clock>);

impl hltv_client::Clock for GuardClock {
    fn now(&self) -> DateTime<Utc> {
        self.0.now()
    }
}

struct SqliteGuardStore(SqlitePool);

fn store_error(error: sqlx::Error) -> StoreError {
    StoreError(error.to_string())
}

#[async_trait]
impl GuardStore for SqliteGuardStore {
    async fn open_stop(&self) -> Result<Option<StopRecord>, StoreError> {
        let row: Option<(DateTime<Utc>, String, u16, String, String)> = sqlx::query_as(
            "SELECT stopped_at, url, status, reason, body_sha256 FROM hltv_stops
             WHERE cleared_at IS NULL ORDER BY id LIMIT 1",
        )
        .fetch_optional(&self.0)
        .await
        .map_err(store_error)?;
        Ok(
            row.map(|(at, url, status, reason, body_sha256)| StopRecord {
                at,
                url,
                status,
                reason,
                body_sha256,
            }),
        )
    }

    async fn record_stop(&self, stop: &StopRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO hltv_stops (stopped_at, url, status, reason, body_sha256)
             SELECT ?, ?, ?, ?, ? WHERE NOT EXISTS
                (SELECT 1 FROM hltv_stops WHERE cleared_at IS NULL)",
        )
        .bind(stop.at)
        .bind(&stop.url)
        .bind(stop.status)
        .bind(&stop.reason)
        .bind(&stop.body_sha256)
        .execute(&self.0)
        .await
        .map_err(store_error)?;
        Ok(())
    }

    async fn try_charge(&self, day: &str, limit: u32) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "INSERT INTO hltv_daily_requests (day, spent) SELECT ?, 1 WHERE ? > 0
             ON CONFLICT (day) DO UPDATE SET spent = spent + 1 WHERE spent < ?",
        )
        .bind(day)
        .bind(limit)
        .bind(limit)
        .execute(&self.0)
        .await
        .map_err(store_error)?;
        Ok(result.rows_affected() == 1)
    }

    async fn spent(&self, day: &str) -> Result<u32, StoreError> {
        sqlx::query_scalar("SELECT spent FROM hltv_daily_requests WHERE day = ?")
            .bind(day)
            .fetch_optional(&self.0)
            .await
            .map(|spent| spent.unwrap_or(0))
            .map_err(store_error)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use hltv_client::{HltvHttp, HttpResponse, TransportError};

    use super::*;

    #[derive(Default)]
    struct Blocked(AtomicUsize);

    #[async_trait]
    impl HltvHttp for Blocked {
        async fn get(&self, url: &str, _: &str) -> Result<HttpResponse, TransportError> {
            assert_eq!(url, "https://www.hltv.org/matches/101/match");
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(HttpResponse {
                status: 429,
                cf_mitigated: None,
                location: None,
                body: String::new(),
            })
        }
    }

    #[tokio::test]
    async fn a_guard_stop_is_returned_and_persists_between_clients() {
        let mut app = crate::testing::TestApp::new().await;
        seed_matches(&app, 2).await;
        let http = Arc::new(Blocked::default());
        for _ in 0..2 {
            use crate::sources::hltv::HltvSource;
            app.state.source = Arc::new(
                HltvSource::new(Arc::new(NoEventPages), app.clock.clone())
                    .with_match_details(scripted_guard(&app, http.clone()), app.state.db.clone()),
            );
            crate::poller::match_details::step(&app.state)
                .await
                .unwrap();
        }
        assert_eq!(http.0.load(Ordering::Relaxed), 1);
        let attempts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM match_detail_polls")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(attempts, 0);
    }

    struct NoEventPages;

    #[async_trait]
    impl crate::sources::hltv::PageLoader for NoEventPages {
        async fn load(&self, _: &str) -> Result<String, SourceError> {
            panic!("Match details must not use Chrome")
        }
    }

    const MATCH_HEADER: &str = r#"
        <div class="teamsBox">
            <div class="team1-gradient"><a href="/team/1/a"><span class="teamName">Team A</span></a></div>
            <div class="team2-gradient"><a href="/team/2/b"><span class="teamName">Team B</span></a></div>
        </div>
        <div class="timeAndEvent"><div class="time" data-unix="1796184000000"></div></div>
    "#;

    #[derive(Default)]
    struct ScriptedHttp {
        requests: std::sync::Mutex<Vec<String>>,
        changed_slug: std::sync::atomic::AtomicBool,
        ratings_published: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl HltvHttp for ScriptedHttp {
        async fn get(&self, url: &str, _: &str) -> Result<HttpResponse, TransportError> {
            self.requests.lock().unwrap().push(url.into());
            let (prefix, slug) = url.rsplit_once('/').unwrap();
            let target = if self.changed_slug.load(Ordering::Relaxed) {
                "new-slug"
            } else {
                "canonical-slug"
            };
            if slug != target {
                return Ok(HttpResponse {
                    status: 302,
                    location: Some(format!("{prefix}/{target}")),
                    cf_mitigated: None,
                    body: String::new(),
                });
            }

            Ok(HttpResponse {
                status: 200,
                location: None,
                cf_mitigated: None,
                body: match_html(self.ratings_published.load(Ordering::Relaxed)),
            })
        }
    }

    fn match_html(ratings_published: bool) -> String {
        use std::fmt::Write;
        let mut html = format!("{MATCH_HEADER}<div class='lineups'>");
        for team in [1, 2] {
            write!(html, "<div class='lineup'><div class='box-headline'><a href='/team/{team}/team'>Team</a></div><table class='players'>").unwrap();
            for player in 10 * team..10 * team + 5 {
                write!(html, "<tr><td class='player-image'><a href='/player/{player}/player'>Player</a></td><td class='player'><a href='/player/{player}/player'><span class='text-ellipsis'>Player {player}</span></a></td></tr>").unwrap();
            }
            html.push_str("</table></div>");
        }
        html.push_str("</div>");
        if ratings_published {
            html.push_str("<div class='mapholder'><div class='mapname'>Mirage</div><div class='played'></div></div>");
            for scope in ["all", "1"] {
                write!(html, "<div class='stats-content' id='{scope}-content'>").unwrap();
                for team in [1, 2] {
                    let player = team * 10;
                    write!(html, "<table class='totalstats'><tr class='header-row'><td><a class='teamName' href='/team/{team}/team'>Team</a><span class='ratingDesc'>3.0</span></td></tr><tr><td class='players'><a href='/player/{player}/player'>Player {player}</a></td><td class='kd'>15-10</td><td class='rating'>1.25</td></tr></table>").unwrap();
                }
                html.push_str("</div>");
            }
        }
        html
    }

    struct NoPause;

    #[async_trait]
    impl hltv_client::Pause for NoPause {
        async fn sleep(&self, _: Duration) {}
    }

    fn scripted_guard(
        app: &crate::testing::TestApp,
        http: Arc<dyn HltvHttp>,
    ) -> Arc<GuardedClient> {
        Arc::new(
            GuardedClient::new(
                GuardConfig {
                    daily_budget: SERVER_DAILY_BUDGET,
                    concurrency: 1,
                    min_interval: Duration::from_secs(DEFAULT_MIN_INTERVAL_SECS),
                    policy: PathPolicy::MatchesOnly,
                    user_agent: "test client".into(),
                },
                http,
                Arc::new(SqliteGuardStore(app.state.db.clone())),
                Arc::new(LogAlert),
                Arc::new(GuardClock(app.clock.clone())),
                Arc::new(NoPause),
            )
            .unwrap(),
        )
    }

    async fn seed_matches(app: &crate::testing::TestApp, count: i64) {
        use crate::domain::StageKind;
        use crate::testing::EventSnapshotBuilder;
        let now = app.clock.now();
        let mut builder =
            EventSnapshotBuilder::new(77, "Test Event").stage(StageKind::Swiss, "Stage 1");
        for id in 101..101 + count {
            builder = builder.swiss_match(
                id,
                (1, 0, 0),
                "Team A",
                "Team B",
                now + chrono::Duration::hours(20),
            );
        }
        let snapshot = builder.build(now);
        app.source.put_event(snapshot.clone());
        let response = app
            .user("alice")
            .await
            .post(
                "/api/leagues",
                &serde_json::json!({"event_id": 77, "name": "Friends"}),
            )
            .await;
        assert_eq!(
            response.status,
            axum::http::StatusCode::CREATED,
            "{}",
            response.text()
        );
        let mut db = app.state.db.acquire().await.unwrap();
        crate::store::events::save_snapshot(&mut db, &snapshot, now)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn canonical_url_is_reused_across_clients_and_updated_after_a_redirect() {
        let app = crate::testing::TestApp::new().await;
        seed_matches(&app, 1).await;
        let transport = Arc::new(ScriptedHttp::default());
        for (i, expected) in [2, 3, 5, 6].into_iter().enumerate() {
            transport.changed_slug.store(i >= 2, Ordering::Relaxed);
            let client = scripted_guard(&app, transport.clone());
            fetch(&client, &app.state.db, MatchId(101), app.clock.as_ref())
                .await
                .unwrap();
            assert_eq!(transport.requests.lock().unwrap().len(), expected);
        }
        let requests = transport.requests.lock().unwrap();
        assert_eq!(
            requests
                .iter()
                .map(|url| url.rsplit('/').next().unwrap())
                .collect::<Vec<_>>(),
            [
                "match",
                "canonical-slug",
                "canonical-slug",
                "canonical-slug",
                "new-slug",
                "new-slug"
            ],
        );
    }

    #[tokio::test]
    async fn the_server_budget_charges_redirects_against_120_requests() {
        let app = crate::testing::TestApp::new().await;
        let day = app.clock.now().date_naive().to_string();
        let store = SqliteGuardStore(app.state.db.clone());
        for _ in 0..119 {
            assert!(store.try_charge(&day, 120).await.unwrap());
        }
        let transport = Arc::new(ScriptedHttp::default());
        let guard = scripted_guard(&app, transport.clone());
        let result = guard.fetch(&format!("{BASE}/matches/101/match")).await;
        assert!(matches!(
            result,
            Err(GuardError::BudgetExhausted {
                spent: 120,
                budget: 120,
                ..
            })
        ));
        assert_eq!(store.spent(&day).await.unwrap(), 120);
        assert_eq!(transport.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn eight_match_day_charges_48_requests_including_redirects() {
        use crate::sources::hltv::HltvSource;
        use crate::testing::TestApp;
        use chrono::Duration;

        let mut app = TestApp::new().await;
        let day = app
            .clock
            .now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        app.clock.set(day);
        seed_matches(&app, 8).await;
        let transport = Arc::new(ScriptedHttp::default());
        let hltv = HltvSource::new(Arc::new(NoEventPages), app.clock.clone()).with_match_details(
            scripted_guard(&app, transport.clone()),
            app.state.db.clone(),
        );
        app.state.source = Arc::new(hltv);

        let finished_at = day + Duration::hours(22);
        for minute in 0..24 * 60 {
            let now = day + Duration::minutes(minute);
            app.clock.set(now);
            if now == finished_at {
                sqlx::query("UPDATE matches SET status = 'finished', finished_at = ?")
                    .bind(now)
                    .execute(&app.state.db)
                    .await
                    .unwrap();
            }
            if now == finished_at + Duration::minutes(90) {
                transport.ratings_published.store(true, Ordering::Relaxed);
            }
            crate::poller::match_details::step(&app.state)
                .await
                .unwrap();
        }

        let requests = transport.requests.lock().unwrap().len();
        assert_eq!(requests, 48);
        let charged: i64 = sqlx::query_scalar("SELECT spent FROM hltv_daily_requests")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        assert_eq!(charged, requests as i64);
        let rated: i64 =
            sqlx::query_scalar("SELECT COUNT(DISTINCT match_id) FROM match_player_stats")
                .fetch_one(&app.state.db)
                .await
                .unwrap();
        assert_eq!(rated, 8);
    }
}
