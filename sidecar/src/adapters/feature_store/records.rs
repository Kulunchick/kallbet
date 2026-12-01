//! From parsed sources to stored rows, as the research builds them
//! (`kbml/hltv_data.py::build`, `kbml/table.py`).
use super::hltv_pages::lineup_ids;
use super::store::{
    FinishedMatch, Side, StoredPage, StoredRecord, UpcomingMatch, WeekEntry, micros,
};
use crate::adapters::backtest::match_cutoff;
use crate::adapters::hltv_research::archive::{HltvMatchRecord, Side as MapSide};
use crate::forecaster_features::store::{PlayedMap, RankingEntry, Timestamp};
use crate::team_names::team_key;
use crate::{Format, Instant};
use chrono::NaiveDate;
use serde_json::{Value, json};

/// The end of a UTC day (`YYYY-MM-DD`), in microseconds: when a dated ranking is known.
pub fn end_of_day(date: &str) -> Option<Timestamp> {
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Some(micros(
        day.and_hms_micro_opt(23, 59, 59, 999_999)?.and_utc(),
    ))
}

fn instant(v: &Value) -> Option<Instant> {
    v.as_str()?.parse().ok()
}

/// The research Event title of a PandaScore Match: "<league> <serie full
/// name>" (as the replay archive's `ReplayStage::event`).
fn event_title(row: &Value) -> Option<String> {
    let title = format!(
        "{} {}",
        row["league"]["name"].as_str().unwrap_or(""),
        row["serie"]["full_name"].as_str().unwrap_or("")
    );
    Some(title.trim().to_owned()).filter(|t| !t.is_empty())
}

/// A PandaScore Match object (`/csgo/matches/*`, `/tournaments/<id>/matches`)
/// as a stored result, when it is a scored finish: status `finished`, no
/// forfeit, a winner among its two opponents, a Bo1/3/5 format, scheduled
/// and actual starts (the replay archive's rule).
pub fn finished_match(row: &Value) -> Option<FinishedMatch> {
    let format = match row["number_of_games"].as_i64()? {
        1 => Format::Bo1,
        3 => Format::Bo3,
        5 => Format::Bo5,
        _ => return None,
    };
    let teams: Vec<(i64, &str)> = row["opponents"]
        .as_array()?
        .iter()
        .filter_map(|o| {
            Some((
                o["opponent"]["id"].as_i64()?,
                o["opponent"]["name"].as_str()?,
            ))
        })
        .collect();
    let [(ia, na), (ib, nb)] = teams[..] else {
        return None;
    };
    let winner = row["winner_id"].as_i64()?;
    let scheduled = instant(&row["scheduled_at"])?;
    let actual = instant(&row["begin_at"])?;
    if row["status"].as_str() != Some("finished")
        || row["forfeit"].as_bool() != Some(false)
        || (winner != ia && winner != ib)
    {
        return None;
    }
    let score = |tid: i64| {
        row["results"]
            .as_array()?
            .iter()
            .find(|r| r["team_id"].as_i64() == Some(tid))?["score"]
            .as_i64()
    };
    let scores = score(ia).zip(score(ib)).map(|(a, b)| [a as i32, b as i32]);
    let finished = instant(&row["end_at"]).filter(|end| *end > actual);
    Some(FinishedMatch {
        match_id: row["id"].as_i64()?,
        tournament_id: row["tournament_id"].as_i64(),
        serie_id: row["serie_id"].as_i64(),
        event: event_title(row),
        tier: row["tournament"]["tier"]
            .as_str()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty()),
        teams: [Side::named(Some(ia), na), Side::named(Some(ib), nb)],
        format: Some(format),
        scheduled_at: Some(micros(scheduled)),
        begin_at: Some(micros(actual)),
        cutoff: micros(match_cutoff(scheduled, actual)),
        a_won: winner == ia,
        scores,
        finished_at: finished.map(micros),
    })
}

/// A PandaScore Match object of the upcoming list (`/csgo/matches/upcoming`)
/// with both opponents known and a Scheduled Start (else its start).
pub fn upcoming_match(row: &Value) -> Option<UpcomingMatch> {
    let teams: Vec<(i64, &str)> = row["opponents"]
        .as_array()?
        .iter()
        .filter_map(|o| {
            Some((
                o["opponent"]["id"].as_i64()?,
                o["opponent"]["name"].as_str()?,
            ))
        })
        .collect();
    let [(ia, na), (ib, nb)] = teams[..] else {
        return None;
    };
    let start = instant(&row["scheduled_at"]).or_else(|| instant(&row["begin_at"]))?;
    Some(UpcomingMatch {
        match_id: row["id"].as_i64()?,
        tournament_id: row["tournament_id"].as_i64(),
        serie_id: row["serie_id"].as_i64(),
        tier: row["tournament"]["tier"]
            .as_str()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty()),
        teams: [Side::named(Some(ia), na), Side::named(Some(ib), nb)],
        format: match row["number_of_games"].as_i64() {
            Some(1) => Some(Format::Bo1),
            Some(3) => Some(Format::Bo3),
            Some(5) => Some(Format::Bo5),
            _ => None,
        },
        scheduled_at: micros(start),
    })
}

/// A scored Match of the replay archive as a stored result.
pub fn finished_match_from_replay(
    stage: &crate::adapters::backtest::archive::ReplayStage,
    m: &crate::adapters::backtest::archive::ReplayMatch,
) -> FinishedMatch {
    let g = &m.game;
    FinishedMatch {
        match_id: g.id,
        tournament_id: Some(stage.id),
        serie_id: Some(stage.event_id),
        event: Some(stage.event.clone()).filter(|e| !e.is_empty()),
        tier: stage.tier.clone(),
        teams: [
            Side::named(Some(g.team_a.id), &g.team_a.name),
            Side::named(Some(g.team_b.id), &g.team_b.name),
        ],
        format: Some(g.format),
        scheduled_at: g.scheduled_start.map(micros),
        begin_at: Some(micros(m.actual_start)),
        cutoff: micros(m.cutoff()),
        a_won: m.winner == g.team_a.id,
        scores: m.maps_score.map(|(a, b)| [a as i32, b as i32]),
        finished_at: m.known_finish().map(micros),
    }
}

/// A parsed match page as a stored record. `page`: `hltv_pages::parse_page`
/// of the raw page (`None`: it did not parse, so no halves, sides or lineups).
pub fn stored_record(rec: &HltvMatchRecord, page: Option<&Value>) -> StoredRecord {
    let pre = page.map(|p| &p["pre"]).filter(|p| !p.is_null());
    let post = page.map(|p| &p["post"]);
    let (lineups, igl) = pre.map_or((Value::Null, Value::Null), lineup_ids);
    let details = json!({
        "started_at": micros(rec.started_at),
        "overall": rec.overall_stats,
        "per_map": rec.per_map_stats,
        "veto": rec.veto,
        "halves": post.map_or(json!([]), |p| p["halves"].clone()),
        "sides": post.map_or(json!({}), |p| p["sides"].clone()),
        "lineups": lineups,
        "igl": igl,
    });
    let maps = rec
        .maps
        .iter()
        .filter(|m| m.played)
        .filter_map(|m| {
            Some(PlayedMap {
                name: m.map_name.clone(),
                a_won: m.winner? == MapSide::A,
                scores: m
                    .team_a_score
                    .zip(m.team_b_score)
                    .map(|(a, b)| [a as i32, b as i32]),
            })
        })
        .collect();
    StoredRecord {
        hltv_match_id: rec.match_id,
        match_id: None,
        teams: [
            Side::named(Some(rec.team_a.id), &rec.team_a.name),
            Side::named(Some(rec.team_b.id), &rec.team_b.name),
        ],
        event_id: rec.event_id,
        event_name: rec.event_name.clone(),
        format: Some(rec.format.clone()),
        started_at: micros(rec.started_at),
        lan: rec.is_lan,
        details,
        maps,
        finished_at: None,
    }
}

/// The page's pre section with two teams, else `None`.
fn two_team_pre(page: Option<&Value>) -> Option<&Value> {
    page.map(|p| &p["pre"])
        .filter(|p| p["teams"].as_array().is_some_and(|t| t.len() == 2))
}

/// HLTV world-rank badges of a linked record's page `(team key, known from,
/// rank, team id)`, keyed by the linked Match's team keys `linked` after
/// orienting the page to them, as the research does; none when the page
/// cannot be oriented.
pub fn badges(
    rec: &StoredRecord,
    page: Option<&Value>,
    linked: &[String; 2],
) -> Vec<(String, Timestamp, u32, Option<i64>)> {
    let Some(pre) = two_team_pre(page) else {
        return vec![];
    };
    let [ka, kb] = [&rec.teams[0].key, &rec.teams[1].key];
    let swap = if *ka == linked[0] {
        false
    } else if *kb == linked[0] || *ka == linked[1] {
        true
    } else {
        return vec![];
    };
    (0..2)
        .filter_map(|side| {
            let badge = &pre["ranks"][side];
            Some((
                linked[if swap { 1 - side } else { side }].clone(),
                end_of_day(badge["date"].as_str()?)?,
                u32::try_from(badge["rank"].as_i64()?).ok()?,
                pre["teams"][side]["id"].as_i64(),
            ))
        })
        .collect()
}

/// The pre-match view of a page, observable at `finished_at`.
pub fn stored_page(
    rec: &StoredRecord,
    page: Option<&Value>,
    finished_at: Timestamp,
    projected: bool,
) -> Option<StoredPage> {
    let pre = two_team_pre(page).cloned();
    if pre.is_none() && rec.lan.is_none() {
        return None;
    }
    let ids = |side: usize| pre.as_ref().and_then(|p| p["teams"][side]["id"].as_i64());
    Some(StoredPage {
        hltv_match_id: rec.hltv_match_id,
        finished_at,
        match_id: rec.match_id,
        team_keys: [rec.teams[0].key.clone(), rec.teams[1].key.clone()],
        team_ids: [ids(0), ids(1)],
        started_at: Some(rec.started_at),
        lan: rec.lan,
        details: pre,
        projected,
    })
}

/// A ranking page's rows as stored entries.
pub fn week_entries(page: &super::hltv_pages::RankingPage) -> Vec<WeekEntry> {
    page.teams
        .iter()
        .map(|t| WeekEntry {
            entry: RankingEntry {
                id: t.team_id,
                key: team_key(&t.name),
                rank: t.rank,
                points: t.points,
            },
            name: t.name.clone(),
        })
        .collect()
}
