use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use sqlx::{FromRow, SqlitePool};

use crate::domain::mvp_pick::PlayerStats;
use crate::domain::{EventId, MatchId, TeamId};
use crate::ports::{Lineup, LineupPlayer, SeriesPlayerTotal};

#[derive(FromRow)]
pub(crate) struct LineupCandidate {
    pub id: MatchId,
    pub team_a: TeamId,
    pub team_b: TeamId,
    pub scheduled_start: DateTime<Utc>,
    pub actual_start: Option<DateTime<Utc>>,
    pub status: String,
    pub lineups_polled_at: Option<DateTime<Utc>>,
    pub lineups_polled_after_lock: bool,
    pub lineups_polled_before_lock: bool,
    pub lineups_retry: bool,
}

pub(crate) async fn lineup_candidates(
    db: &SqlitePool,
    earliest: DateTime<Utc>,
    horizon: DateTime<Utc>,
    stats_cutoff: DateTime<Utc>,
    earliest_start: DateTime<Utc>,
) -> Result<Vec<LineupCandidate>, sqlx::Error> {
    sqlx::query_as(
        "SELECT m.id, m.team_a, m.team_b, m.scheduled_start, m.actual_start, m.status,
                p.lineups_polled_at,
                COALESCE(p.lineups_polled_after_lock, 0) AS lineups_polled_after_lock,
                COALESCE(p.lineups_polled_before_lock, 0) AS lineups_polled_before_lock,
                (COALESCE(p.lineups_retry, 0) OR 10 != (
                    SELECT COUNT(*) FROM match_lineups l
                    WHERE l.match_id = m.id AND l.team_id IN (m.team_a, m.team_b)
                )) AS lineups_retry
         FROM matches m LEFT JOIN match_detail_polls p ON p.match_id = m.id
         WHERE m.id > 0 AND m.team_a IS NOT NULL AND m.team_b IS NOT NULL
           AND m.scheduled_start BETWEEN ? AND ?
           AND (m.status != 'finished' OR (m.finished_at > ?
                AND COALESCE(m.actual_start, m.scheduled_start) >= ?))
           AND EXISTS (SELECT 1 FROM leagues l WHERE l.event_id = m.event_id AND l.archived_at IS NULL)
         ORDER BY m.scheduled_start, m.id",
    )
    .bind(earliest)
    .bind(horizon)
    .bind(stats_cutoff)
    .bind(earliest_start)
    .fetch_all(db)
    .await
}

#[derive(FromRow)]
pub(crate) struct StatsCandidate {
    pub id: MatchId,
    finished_at: DateTime<Utc>,
}

pub(crate) async fn stats_candidates(
    db: &SqlitePool,
    now: DateTime<Utc>,
    first_at: DateTime<Utc>,
    earliest_start: DateTime<Utc>,
    cutoff: DateTime<Utc>,
    retry_at: DateTime<Utc>,
) -> Result<Vec<StatsCandidate>, sqlx::Error> {
    sqlx::query_as(
        "SELECT m.id, m.finished_at
         FROM matches m LEFT JOIN match_detail_polls p ON p.match_id = m.id
         WHERE m.id > 0 AND m.status = 'finished'
           AND m.finished_at > ? AND m.finished_at <= ?
           AND COALESCE(m.actual_start, m.scheduled_start) BETWEEN ? AND ?
           AND (p.stats_polled_at IS NULL OR p.stats_polled_at <= ?)
           AND NOT EXISTS (SELECT 1 FROM match_player_stats s WHERE s.match_id = m.id)
           AND EXISTS (SELECT 1 FROM leagues l WHERE l.event_id = m.event_id AND l.archived_at IS NULL)
         ORDER BY m.finished_at, m.id",
    )
    .bind(cutoff)
    .bind(first_at)
    .bind(earliest_start)
    .bind(now)
    .bind(retry_at)
    .fetch_all(db)
    .await
}

pub(crate) async fn record_stats_poll(
    db: &SqlitePool,
    candidate: &StatsCandidate,
    now: DateTime<Utc>,
    totals: &[SeriesPlayerTotal],
) -> Result<(), sqlx::Error> {
    let mut tx = crate::db::begin_write(db).await?;
    let updated = sqlx::query(
        "INSERT INTO match_detail_polls (match_id, stats_polled_at)
         SELECT id, ? FROM matches WHERE id = ? AND status = 'finished' AND finished_at = ?
           AND NOT EXISTS (SELECT 1 FROM match_player_stats WHERE match_id = matches.id)
         ON CONFLICT (match_id) DO UPDATE SET stats_polled_at = excluded.stats_polled_at
         WHERE match_detail_polls.stats_polled_at IS NULL
            OR match_detail_polls.stats_polled_at < excluded.stats_polled_at",
    )
    .bind(now)
    .bind(candidate.id)
    .bind(candidate.finished_at)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 1 {
        for player in totals {
            save_player(&mut tx, player.player_id, &player.nickname).await?;
            sqlx::query(
                "INSERT INTO match_player_stats (match_id, player_id, rating, rating_version, maps_played)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(candidate.id)
            .bind(player.player_id)
            .bind(player.rating)
            .bind(&player.rating_version)
            .bind(player.maps_played as i64)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

async fn save_player(
    db: &mut sqlx::SqliteConnection,
    id: i64,
    nickname: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO players (id, nickname) VALUES (?, ?)
         ON CONFLICT (id) DO UPDATE SET nickname = excluded.nickname",
    )
    .bind(id)
    .bind(nickname)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn stats_for_event(
    db: &mut sqlx::SqliteConnection,
    event: EventId,
) -> Result<HashMap<MatchId, Vec<PlayerStats>>, sqlx::Error> {
    let rows: Vec<(MatchId, i64, String, f64, i64)> = sqlx::query_as(
        "SELECT s.match_id, p.id, p.nickname, s.rating, s.maps_played
         FROM matches m JOIN match_player_stats s ON m.id = s.match_id
         JOIN players p ON p.id = s.player_id
         WHERE m.event_id = ? AND m.status = 'finished' ORDER BY p.id",
    )
    .bind(event)
    .fetch_all(db)
    .await?;
    let mut stats: HashMap<MatchId, Vec<PlayerStats>> = HashMap::new();
    for (id, player_id, nickname, rating, maps_played) in rows {
        stats.entry(id).or_default().push(PlayerStats {
            id: player_id,
            nickname,
            rating,
            maps_played,
        });
    }
    Ok(stats)
}

pub(crate) async fn record_lineup_poll(
    db: &SqlitePool,
    candidate: &LineupCandidate,
    now: DateTime<Utc>,
    after_lock: bool,
    before_lock: bool,
    lineups: &[Lineup],
) -> Result<(), sqlx::Error> {
    let mut tx = crate::db::begin_write(db).await?;
    let valid = valid_lineups(candidate.team_a, candidate.team_b, lineups);
    let updated = sqlx::query(
        "INSERT INTO match_detail_polls
           (match_id, lineups_polled_at, lineups_polled_after_lock,
            lineups_polled_before_lock, lineups_retry)
         SELECT id, ?, ?, ?, ? FROM matches WHERE id = ? AND team_a = ? AND team_b = ?
         ON CONFLICT (match_id) DO UPDATE SET
           lineups_polled_at = excluded.lineups_polled_at,
           lineups_polled_after_lock = COALESCE(match_detail_polls.lineups_polled_after_lock, 0)
                                       OR excluded.lineups_polled_after_lock,
           lineups_polled_before_lock = match_detail_polls.lineups_polled_before_lock
                                        OR excluded.lineups_polled_before_lock,
           lineups_retry = excluded.lineups_retry
         WHERE match_detail_polls.lineups_polled_at IS NULL
            OR match_detail_polls.lineups_polled_at < excluded.lineups_polled_at",
    )
    .bind(now)
    .bind(after_lock)
    .bind(before_lock)
    .bind(!valid)
    .bind(candidate.id)
    .bind(candidate.team_a)
    .bind(candidate.team_b)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 1 && valid {
        replace_lineups(&mut tx, candidate.id, lineups).await?;
    }
    tx.commit().await
}

fn valid_lineups(a: TeamId, b: TeamId, lineups: &[Lineup]) -> bool {
    let players: HashSet<_> = lineups
        .iter()
        .flat_map(|team| &team.players)
        .map(|p| p.id)
        .collect();
    a != b
        && lineups.len() == 2
        && players.len() == 10
        && [a, b].into_iter().all(|id| {
            lineups
                .iter()
                .any(|team| team.team_id == id && team.players.len() == 5)
        })
}

pub async fn replace_lineups(
    db: &mut sqlx::SqliteConnection,
    id: MatchId,
    lineups: &[Lineup],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM match_lineups WHERE match_id = ?")
        .bind(id)
        .execute(&mut *db)
        .await?;
    for lineup in lineups {
        for (position, player) in lineup.players.iter().enumerate() {
            save_player(db, player.id, &player.nickname).await?;
            sqlx::query(
                "INSERT INTO match_lineups (match_id, team_id, player_id, position) VALUES (?, ?, ?, ?)",
            )
            .bind(id)
            .bind(lineup.team_id)
            .bind(player.id)
            .bind(position as i64)
            .execute(&mut *db)
            .await?;
        }
    }
    Ok(())
}

pub type EventLineups = HashMap<MatchId, HashMap<TeamId, Vec<LineupPlayer>>>;

pub async fn lineups_for_event(
    db: &mut sqlx::SqliteConnection,
    event: EventId,
) -> Result<EventLineups, sqlx::Error> {
    let rows: Vec<(MatchId, TeamId, i64, String)> = sqlx::query_as(
        "SELECT l.match_id, l.team_id, p.id, p.nickname
         FROM matches m JOIN match_lineups l ON m.id = l.match_id JOIN players p ON p.id = l.player_id
         WHERE m.event_id = ? ORDER BY l.position",
    )
    .bind(event)
    .fetch_all(db)
    .await?;
    let mut lineups = EventLineups::new();
    for (id, team, player_id, nickname) in rows {
        lineups
            .entry(id)
            .or_default()
            .entry(team)
            .or_default()
            .push(LineupPlayer {
                id: player_id,
                nickname,
            });
    }
    Ok(lineups)
}

/// The stored lineups of one Match, per team, in the announced order (empty
/// when none are stored). Read through [`crate::api::matches::MatchLineups::of`]
/// to get the lineups of the Match's current teams.
pub async fn lineups_for_match(
    db: &mut sqlx::SqliteConnection,
    id: MatchId,
) -> Result<HashMap<TeamId, Vec<LineupPlayer>>, sqlx::Error> {
    let rows: Vec<(TeamId, i64, String)> = sqlx::query_as(
        "SELECT l.team_id, p.id, p.nickname
         FROM match_lineups l JOIN players p ON p.id = l.player_id
         WHERE l.match_id = ? ORDER BY l.position",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    let mut teams: HashMap<TeamId, Vec<LineupPlayer>> = HashMap::new();
    for (team, player_id, nickname) in rows {
        teams.entry(team).or_default().push(LineupPlayer {
            id: player_id,
            nickname,
        });
    }
    Ok(teams)
}

/// The nicknames of players by HLTV id, for the ids of MVP Picks. A pick may
/// name a player who left the lineup, so the card cannot take it from there.
pub async fn nicknames(
    db: &mut sqlx::SqliteConnection,
    ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let mut names = HashMap::new();
    for id in ids {
        if let Some((nickname,)) =
            sqlx::query_as::<_, (String,)>("SELECT nickname FROM players WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *db)
                .await?
        {
            names.insert(*id, nickname);
        }
    }
    Ok(names)
}
