use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    A,
    B,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapResult {
    pub position: u8,
    pub map_name: String,
    pub mapstats_id: Option<i64>,
    pub team_a_score: Option<u32>,
    pub team_b_score: Option<u32>,
    pub winner: Option<Side>,
    pub half_scores: Option<String>,
    pub played: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VetoAction {
    Removed,
    Picked,
    LeftOver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VetoStep {
    pub step: u8,
    pub team: Option<String>,
    pub action: VetoAction,
    pub map_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerMatchStats {
    pub player_id: i64,
    pub nickname: String,
    pub kills: u32,
    pub deaths: u32,
    pub ek_kills: Option<u32>,
    pub ek_deaths: Option<u32>,
    pub swing_pct: Option<f64>,
    pub adr: Option<f64>,
    pub eadr: Option<f64>,
    pub kast_pct: Option<f64>,
    pub ekast_pct: Option<f64>,
    pub rating: f64,
    pub rating_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamPlayerStats {
    pub team_id: Option<i64>,
    pub team_name: String,
    pub players: Vec<PlayerMatchStats>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapPlayerStats {
    pub mapstats_id: i64,
    pub map_name: Option<String>,
    pub teams: Vec<TeamPlayerStats>,
}

/// Complete archive record parsed from a single HLTV `/matches/<id>/<slug>` page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HltvMatchRecord {
    pub match_id: i64,
    pub url: String,
    pub fetched_at: DateTime<Utc>,
    pub event_id: Option<i64>,
    pub event_name: Option<String>,
    pub started_at: DateTime<Utc>,
    pub format: String,
    pub is_lan: Option<bool>,
    pub team_a: TeamRef,
    pub team_b: TeamRef,
    pub maps: Vec<MapResult>,
    pub veto: Vec<VetoStep>,
    pub overall_stats: Vec<TeamPlayerStats>,
    pub per_map_stats: Vec<MapPlayerStats>,
}

// Pure HTML parser for HLTV `/matches/<id>/<slug>` pages (ticket #36).
// No network I/O. Returns an explicit error on Cloudflare challenges or changed markup.

use scraper::{ElementRef, Html, Selector};

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("Cloudflare challenge or bot mitigation page")]
    CloudflareChallenge,
    #[error("unrecognised HLTV match markup: {0}")]
    InvalidMarkup(String),
}

/// Detects Cloudflare challenge / block pages (the shared stop rule, ticket #68).
use crate::is_cloudflare_challenge;

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("valid static CSS selector")
}

fn text_trimmed(el: ElementRef<'_>) -> String {
    el.text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn id_after_prefix(href: &str, prefix: &str) -> Option<i64> {
    let rest = href.split(prefix).nth(1)?;
    let digits = rest.split('/').next()?;
    digits.parse::<i64>().ok()
}

fn parse_team_box(doc: &Html, selector: &str) -> Result<TeamRef, ParseError> {
    let link = doc
        .select(&sel(selector))
        .next()
        .ok_or_else(|| ParseError::InvalidMarkup(format!("missing team link ({selector})")))?;
    let href = link
        .value()
        .attr("href")
        .ok_or_else(|| ParseError::InvalidMarkup("team link without href".into()))?;
    let id = id_after_prefix(href, "/team/")
        .ok_or_else(|| ParseError::InvalidMarkup(format!("bad team href {href:?}")))?;
    let name = link
        .select(&sel(".teamName"))
        .next()
        .map(text_trimmed)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ParseError::InvalidMarkup("missing .teamName".into()))?;
    Ok(TeamRef { id, name })
}

fn parse_format_and_lan(doc: &Html) -> (String, Option<bool>) {
    for pre in doc.select(&sel(".veto-box .preformatted-text")) {
        let t = text_trimmed(pre);
        let lower = t.to_ascii_lowercase();
        let format = if lower.contains("best of 5") {
            "bo5"
        } else if lower.contains("best of 3") {
            "bo3"
        } else if lower.contains("best of 1") {
            "bo1"
        } else {
            continue;
        };
        let is_lan = if lower.contains("(lan)") {
            Some(true)
        } else if lower.contains("(online)") {
            Some(false)
        } else {
            None
        };
        return (format.to_string(), is_lan);
    }
    ("unknown".to_string(), None)
}

fn parse_veto_line(line: &str) -> Option<VetoStep> {
    let line = line.trim();
    let (num_str, rest) = line.split_once(". ")?;
    let step: u8 = num_str.trim().parse().ok()?;
    let rest = rest.trim();
    if let Some(map_name) = rest.strip_suffix(" was left over") {
        return Some(VetoStep {
            step,
            team: None,
            action: VetoAction::LeftOver,
            map_name: map_name.trim().to_string(),
        });
    }
    if let Some((team, map_name)) = rest.rsplit_once(" removed ") {
        return Some(VetoStep {
            step,
            team: Some(team.trim().to_string()),
            action: VetoAction::Removed,
            map_name: map_name.trim().to_string(),
        });
    }
    if let Some((team, map_name)) = rest.rsplit_once(" picked ") {
        return Some(VetoStep {
            step,
            team: Some(team.trim().to_string()),
            action: VetoAction::Picked,
            map_name: map_name.trim().to_string(),
        });
    }
    None
}

fn parse_vetos(doc: &Html) -> Vec<VetoStep> {
    let mut steps = Vec::new();
    for vbox in doc.select(&sel(".veto-box")) {
        if vbox.select(&sel(".preformatted-text")).next().is_some() {
            continue;
        }
        for line_el in vbox.select(&sel(".padding > div")) {
            let text = text_trimmed(line_el);
            if let Some(step) = parse_veto_line(&text) {
                steps.push(step);
            }
        }
        if !steps.is_empty() {
            break;
        }
    }
    steps
}

fn parse_maps(doc: &Html) -> Vec<MapResult> {
    let mut maps = Vec::new();
    for (idx, holder) in doc.select(&sel(".mapholder")).enumerate() {
        let Some(name_el) = holder.select(&sel(".mapname")).next() else {
            continue;
        };
        let map_name = text_trimmed(name_el);
        if map_name.is_empty() || map_name.eq_ignore_ascii_case("TBA") {
            continue;
        }
        let played = holder.select(&sel(".played")).next().is_some();
        let left_score = holder
            .select(&sel(".results-left .results-team-score"))
            .next()
            .and_then(|e| text_trimmed(e).parse::<u32>().ok());
        let right_score = holder
            .select(&sel(".results-right .results-team-score"))
            .next()
            .and_then(|e| text_trimmed(e).parse::<u32>().ok());
        let winner = match (left_score, right_score) {
            (Some(a), Some(b)) if a > b => Some(Side::A),
            (Some(a), Some(b)) if b > a => Some(Side::B),
            _ => None,
        };
        let half_scores = holder
            .select(&sel(".results-center-half-score"))
            .next()
            .map(|e| {
                e.text()
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|s| !s.is_empty());
        let mapstats_id = holder
            .select(&sel("a.results-stats"))
            .next()
            .and_then(|a| a.value().attr("href"))
            .and_then(|href| id_after_prefix(href, "mapstatsid/"));
        maps.push(MapResult {
            position: (idx + 1) as u8,
            map_name,
            mapstats_id,
            team_a_score: left_score,
            team_b_score: right_score,
            winner,
            half_scores,
            played,
        });
    }
    maps
}

fn parse_kd(raw: &str) -> Option<(u32, u32)> {
    let (k, d) = raw.trim().split_once('-')?;
    Some((k.trim().parse().ok()?, d.trim().parse().ok()?))
}

fn parse_pct(raw: &str) -> Option<f64> {
    raw.trim()
        .trim_end_matches('%')
        .trim_start_matches('+')
        .parse::<f64>()
        .ok()
}

fn parse_stats_table(table: ElementRef<'_>) -> Result<TeamPlayerStats, ParseError> {
    let header_row = table
        .select(&sel("tr.header-row"))
        .next()
        .ok_or_else(|| ParseError::InvalidMarkup("totalstats table missing header-row".into()))?;
    let team_link = header_row.select(&sel("a.teamName")).next();
    let team_id = team_link
        .and_then(|a| a.value().attr("href"))
        .and_then(|h| id_after_prefix(h, "/team/"));
    let team_name = team_link
        .map(text_trimmed)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let rating_version = header_row
        .select(&sel(".ratingDesc"))
        .next()
        .map(text_trimmed)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "2.1".to_string());

    let mut players = Vec::new();
    for row in table.select(&sel("tr")) {
        if row.value().classes().any(|c| c == "header-row") {
            continue;
        }
        let Some(player_link) = row.select(&sel("td.players a[href^=\"/player/\"]")).next() else {
            continue;
        };
        let href = player_link.value().attr("href").unwrap_or("");
        let Some(player_id) = id_after_prefix(href, "/player/") else {
            continue;
        };
        let nickname = player_link
            .select(&sel(".player-nick"))
            .next()
            .map(text_trimmed)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| text_trimmed(player_link));

        let kd_text = row
            .select(&sel("td.kd.traditional-data"))
            .next()
            .or_else(|| row.select(&sel("td.kd")).next())
            .map(text_trimmed)
            .unwrap_or_default();
        let (kills, deaths) = parse_kd(&kd_text).ok_or_else(|| {
            ParseError::InvalidMarkup(format!("invalid K-D {kd_text:?} for {nickname}"))
        })?;
        let ekd = row
            .select(&sel("td.kd.eco-adjusted-data"))
            .next()
            .and_then(|e| parse_kd(&text_trimmed(e)));
        let swing_pct = row
            .select(&sel("td.roundSwing"))
            .next()
            .and_then(|e| parse_pct(&text_trimmed(e)));
        let adr = row
            .select(&sel("td.adr.traditional-data"))
            .next()
            .or_else(|| row.select(&sel("td.adr")).next())
            .and_then(|e| text_trimmed(e).parse::<f64>().ok());
        let eadr = row
            .select(&sel("td.adr.eco-adjusted-data"))
            .next()
            .and_then(|e| text_trimmed(e).parse::<f64>().ok());
        let kast_pct = row
            .select(&sel("td.kast.traditional-data"))
            .next()
            .or_else(|| row.select(&sel("td.kast")).next())
            .and_then(|e| parse_pct(&text_trimmed(e)));
        let ekast_pct = row
            .select(&sel("td.kast.eco-adjusted-data"))
            .next()
            .and_then(|e| parse_pct(&text_trimmed(e)));
        let rating = row
            .select(&sel("td.rating"))
            .next()
            .and_then(|e| text_trimmed(e).parse::<f64>().ok())
            .ok_or_else(|| ParseError::InvalidMarkup(format!("missing rating for {nickname}")))?;

        players.push(PlayerMatchStats {
            player_id,
            nickname,
            kills,
            deaths,
            ek_kills: ekd.map(|(k, _)| k),
            ek_deaths: ekd.map(|(_, d)| d),
            swing_pct,
            adr,
            eadr,
            kast_pct,
            ekast_pct,
            rating,
            rating_version: rating_version.clone(),
        });
    }

    if players.is_empty() {
        return Err(ParseError::InvalidMarkup(format!(
            "totalstats table for {team_name} had zero players"
        )));
    }

    Ok(TeamPlayerStats {
        team_id,
        team_name,
        players,
    })
}

/// A player in the announced lineup, identified by HLTV's player id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineupPlayer {
    pub player_id: i64,
    pub nickname: String,
}

/// A lineup associated with a Match team.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lineup {
    pub team_id: i64,
    pub players: Vec<LineupPlayer>,
}

/// A series Rating and the number of map statistics tables containing that player.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPlayerTotal {
    pub team_id: i64,
    pub player_id: i64,
    pub nickname: String,
    pub rating: f64,
    pub rating_version: String,
    pub maps_played: usize,
}

/// Parsed Match data. `series_totals` is absent until the overall statistics appear.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchPage {
    pub record: HltvMatchRecord,
    pub lineups: Vec<Lineup>,
    pub series_totals: Option<Vec<SeriesPlayerTotal>>,
}

fn lineup_player_id(player: ElementRef<'_>) -> Option<i64> {
    if let Some(id) = player.value().attr("data-player-id") {
        id.parse().ok().filter(|&id| id > 0)
    } else {
        id_after_prefix(player.value().attr("href")?, "/player/")
    }
}

fn parse_lineup_players(lineup: ElementRef<'_>) -> Result<Vec<LineupPlayer>, ParseError> {
    let (player_selector, name_selector) = if lineup
        .select(&sel(".players .player-compare"))
        .next()
        .is_some()
    {
        (
            ".player-compare",
            ".players td.player:not(.player-image) .player-compare",
        )
    } else {
        (
            "a[href^='/player/']",
            ".players td.player a[href^='/player/']",
        )
    };
    let player_selector = sel(player_selector);
    let name_selector = sel(name_selector);
    let nickname_selector = sel(".text-ellipsis");
    let mut players = Vec::new();
    // Use the photo row for ordering and the matching cell in the nickname row for text.
    for cell in lineup.select(&sel(".players td.player-image")) {
        let player_id = cell
            .select(&player_selector)
            .next()
            .and_then(lineup_player_id)
            .ok_or_else(|| {
                ParseError::InvalidMarkup("missing or invalid lineup player id".into())
            })?;
        let nickname = lineup
            .select(&name_selector)
            .filter(|&player| lineup_player_id(player) == Some(player_id))
            .find_map(|player| player.select(&nickname_selector).next())
            .map(text_trimmed)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| ParseError::InvalidMarkup("missing lineup nickname".into()))?;
        if players
            .iter()
            .any(|p: &LineupPlayer| p.player_id == player_id)
        {
            return Err(ParseError::InvalidMarkup("duplicate lineup player".into()));
        }
        players.push(LineupPlayer {
            player_id,
            nickname,
        });
    }
    Ok(players)
}

/// Parse a Match page including announced lineups and, when available, series totals.
pub fn parse_match_details(
    match_id: i64,
    url: &str,
    fetched_at: DateTime<Utc>,
    html: &str,
) -> Result<MatchPage, ParseError> {
    let record = parse_match_page_inner(match_id, url, fetched_at, html, false)?;
    let doc = Html::parse_document(html);
    let boxes: Vec<_> = doc.select(&sel(".lineups .lineup")).collect();
    if boxes.len() != 2
        && (!boxes.is_empty()
            || doc
                .select(&sel(".lineup, #lineups .players, .lineups .players"))
                .next()
                .is_some())
    {
        return Err(ParseError::InvalidMarkup(
            "expected two lineup boxes".into(),
        ));
    }
    let mut lineups = Vec::new();
    for b in boxes {
        let team_id = b
            .select(&sel(".box-headline a[href^='/team/']"))
            .next()
            .and_then(|a| a.value().attr("href"))
            .and_then(|h| id_after_prefix(h, "/team/"))
            .ok_or_else(|| ParseError::InvalidMarkup("missing lineup team".into()))?;
        let players = parse_lineup_players(b)?;
        if players.len() != 5 || ![record.team_a.id, record.team_b.id].contains(&team_id) {
            return Err(ParseError::InvalidMarkup("invalid lineup".into()));
        }
        lineups.push(Lineup { team_id, players });
    }
    if let [first, second] = lineups.as_slice()
        && first.team_id == second.team_id
    {
        return Err(ParseError::InvalidMarkup("duplicate lineup team".into()));
    }
    if !record.overall_stats.is_empty() {
        let tables: Vec<_> = doc.select(&sel("#all-content table.totalstats")).collect();
        if tables.len() != 2
            || tables.iter().any(|t| {
                t.select(&sel(".ratingDesc"))
                    .next()
                    .map(text_trimmed)
                    .filter(|v| !v.is_empty())
                    .is_none()
            })
        {
            return Err(ParseError::InvalidMarkup(
                "missing series Rating version or team".into(),
            ));
        }
    }
    let series_totals = if record.overall_stats.is_empty() {
        None
    } else {
        if record.per_map_stats.len() != record.maps.iter().filter(|m| m.played).count() {
            return Err(ParseError::InvalidMarkup(
                "missing per-map statistics".into(),
            ));
        }
        let expected = [record.team_a.id, record.team_b.id];
        let valid_teams = |teams: &[TeamPlayerStats]| {
            teams.len() == 2
                && expected
                    .iter()
                    .all(|id| teams.iter().filter(|t| t.team_id == Some(*id)).count() == 1)
        };
        if !valid_teams(&record.overall_stats)
            || record
                .per_map_stats
                .iter()
                .any(|map| !valid_teams(&map.teams))
        {
            return Err(ParseError::InvalidMarkup("invalid statistics teams".into()));
        }
        let mut totals = Vec::new();
        for team in &record.overall_stats {
            let team_id = team
                .team_id
                .ok_or_else(|| ParseError::InvalidMarkup("missing statistics team id".into()))?;
            for player in &team.players {
                let maps_played = record
                    .per_map_stats
                    .iter()
                    .filter(|map| {
                        map.teams.iter().any(|t| {
                            t.team_id == Some(team_id)
                                && t.players.iter().any(|p| p.player_id == player.player_id)
                        })
                    })
                    .count();
                if maps_played == 0 {
                    return Err(ParseError::InvalidMarkup(
                        "series player has no map statistics".into(),
                    ));
                }
                totals.push(SeriesPlayerTotal {
                    team_id,
                    player_id: player.player_id,
                    nickname: player.nickname.clone(),
                    rating: player.rating,
                    rating_version: player.rating_version.clone(),
                    maps_played,
                });
            }
        }
        Some(totals)
    };
    Ok(MatchPage {
        record,
        lineups,
        series_totals,
    })
}

/// Parses an HLTV `/matches/<id>/<slug>` HTML document into a structured archive record.
pub fn parse_match_page(
    match_id: i64,
    url: &str,
    fetched_at: DateTime<Utc>,
    html: &str,
) -> Result<HltvMatchRecord, ParseError> {
    parse_match_page_inner(match_id, url, fetched_at, html, true)
}

fn parse_match_page_inner(
    match_id: i64,
    url: &str,
    fetched_at: DateTime<Utc>,
    html: &str,
    require_stats: bool,
) -> Result<HltvMatchRecord, ParseError> {
    if is_cloudflare_challenge(200, None, html) {
        return Err(ParseError::CloudflareChallenge);
    }
    let doc = Html::parse_document(html);

    let team_a = parse_team_box(&doc, ".teamsBox .team1-gradient a[href^=\"/team/\"]")?;
    let team_b = parse_team_box(&doc, ".teamsBox .team2-gradient a[href^=\"/team/\"]")?;

    let unix_ms: i64 = doc
        .select(&sel(".timeAndEvent .time[data-unix]"))
        .next()
        .and_then(|e| e.value().attr("data-unix"))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            ParseError::InvalidMarkup("missing .timeAndEvent .time[data-unix]".into())
        })?;
    let started_at = DateTime::from_timestamp_millis(unix_ms)
        .ok_or_else(|| ParseError::InvalidMarkup(format!("invalid unix ms timestamp {unix_ms}")))?;

    let event_link = doc
        .select(&sel(".timeAndEvent .event a[href^=\"/events/\"]"))
        .next();
    let event_id = event_link
        .and_then(|a| a.value().attr("href"))
        .and_then(|h| id_after_prefix(h, "/events/"));
    let event_name = event_link.map(text_trimmed).filter(|s| !s.is_empty());

    let (format, is_lan) = parse_format_and_lan(&doc);
    let maps = parse_maps(&doc);
    if require_stats && maps.is_empty() {
        return Err(ParseError::InvalidMarkup(
            "no maps found in .mapholder".into(),
        ));
    }
    let veto = parse_vetos(&doc);

    let mut overall_stats = Vec::new();
    let mut per_map_stats = Vec::new();

    for content in doc.select(&sel("div.stats-content[id$=\"-content\"]")) {
        let Some(id_attr) = content.value().attr("id") else {
            continue;
        };
        let mut teams = Vec::new();
        for table in content.select(&sel("table.totalstats")) {
            teams.push(parse_stats_table(table)?);
        }
        if teams.is_empty() {
            continue;
        }
        if id_attr == "all-content" {
            overall_stats = teams;
        } else if let Some(ms_str) = id_attr.strip_suffix("-content")
            && let Ok(mapstats_id) = ms_str.parse::<i64>()
        {
            let map_name = maps
                .iter()
                .find(|m| m.mapstats_id == Some(mapstats_id))
                .map(|m| m.map_name.clone());
            per_map_stats.push(MapPlayerStats {
                mapstats_id,
                map_name,
                teams,
            });
        }
    }

    if require_stats && overall_stats.is_empty() {
        return Err(ParseError::InvalidMarkup(
            "missing overall player stats (#all-content)".into(),
        ));
    }

    Ok(HltvMatchRecord {
        match_id,
        url: url.to_string(),
        fetched_at,
        event_id,
        event_name,
        started_at,
        format,
        is_lan,
        team_a,
        team_b,
        maps,
        veto,
        overall_stats,
        per_map_stats,
    })
}
