//! Persistence of Predictions and the per-League Match lock state
//! (`match_locks`: Lock, Reveal and Hard Lock timestamps; kept once any
//! Prediction exists, or cleared if an empty scheduled Lock is postponed).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::sqlite::SqliteArguments;
use sqlx::{Executor, FromRow, Sqlite, SqliteConnection};

use crate::domain::lock_reveal::{Stamps, Transition};
use crate::domain::rationale::Rationale;
use crate::domain::scoring::Pick;
use crate::domain::{LeagueId, MatchId, MatchScore, TeamId, UserId};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Prediction {
    pub match_id: MatchId,
    pub user_id: UserId,
    pub team_id: TeamId,
    /// #79: the Exact Score, in the Match's team order as stored (read it
    /// through `domain::exact_score::oriented`); `null` without one.
    pub score: Option<MatchScore>,
    /// #82: the MVP Pick, an HLTV player id; `null` without one. It may name a
    /// player who has since left the announced lineup.
    pub mvp_player_id: Option<i64>,
    pub updated_at: DateTime<Utc>,
    /// #23: never serialized with the Prediction itself. It leaves the server
    /// only through `api::matches::predictions_view`, once revealed.
    #[serde(skip)]
    pub rationale: Option<Rationale>,
}

/// A `predictions` row as stored: the Rationale is JSON text.
#[derive(FromRow)]
struct Row {
    match_id: MatchId,
    user_id: UserId,
    team_id: TeamId,
    score_a: Option<u8>,
    score_b: Option<u8>,
    mvp_player_id: Option<i64>,
    updated_at: DateTime<Utc>,
    rationale_json: Option<String>,
}

impl From<Row> for Prediction {
    fn from(row: Row) -> Prediction {
        Prediction {
            match_id: row.match_id,
            user_id: row.user_id,
            team_id: row.team_id,
            score: match (row.score_a, row.score_b) {
                (Some(team_a), Some(team_b)) => Some(MatchScore { team_a, team_b }),
                _ => None,
            },
            mvp_player_id: row.mvp_player_id,
            updated_at: row.updated_at,
            // Only the upserts write it, from a validated Rationale; text
            // that does not read back is treated as none.
            rationale: row
                .rationale_json
                .and_then(|json| serde_json::from_str(&json).ok()),
        }
    }
}

impl Prediction {
    /// The Prediction as scoring sees it.
    pub fn pick(&self) -> Pick {
        Pick {
            team: self.team_id,
            score: self.score,
            mvp_player_id: self.mvp_player_id,
        }
    }
}

/// What one Prediction write sets: the winner pick and every optional part.
/// The Prediction is replaced as a whole, so a part left `None` is cleared.
///
/// Adding a part: a field here, its columns in [`COLUMNS`],
/// [`INSERT`], [`ON_CONFLICT`] and the `SET` of [`update_parts`], and its
/// binds in [`bind_write`].
#[derive(Debug, Clone, Copy)]
pub struct PredictionWrite<'a> {
    pub team: TeamId,
    /// Validated by `domain::exact_score::validate`.
    pub score: Option<MatchScore>,
    /// #82: validated by `domain::mvp_pick::validate`.
    pub mvp_player_id: Option<i64>,
    /// Validated by `Rationale::parse`.
    pub rationale: Option<&'a Rationale>,
}

/// The columns of a Prediction as every query here reads it back.
const COLUMNS: &str =
    "match_id, user_id, team_id, score_a, score_b, mvp_player_id, updated_at, rationale_json";

/// The insert of both upserts, bound by [`bind_write`] as `?1`..`?9`; each
/// appends its own Lock condition. [`update_parts`] uses the same binds.
const INSERT: &str = "INSERT INTO predictions \
    (league_id, match_id, user_id, team_id, updated_at, rationale_json, score_a, score_b, \
     mvp_player_id) \
    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 WHERE NOT EXISTS ( \
      SELECT 1 FROM match_locks WHERE league_id = ?1 AND match_id = ?2 AND ";

/// Every part is replaced: one written as `None` is cleared.
const ON_CONFLICT: &str = "ON CONFLICT (league_id, match_id, user_id) DO UPDATE SET \
    team_id = excluded.team_id, updated_at = excluded.updated_at, \
    rationale_json = excluded.rationale_json, \
    score_a = excluded.score_a, score_b = excluded.score_b, \
    mvp_player_id = excluded.mvp_player_id";

type RowQuery<'q> = sqlx::query::QueryAs<'q, Sqlite, Row, SqliteArguments>;

fn bind_write<'q>(
    query: RowQuery<'q>,
    league: LeagueId,
    game: MatchId,
    user: UserId,
    write: &PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> RowQuery<'q> {
    query
        .bind(league)
        .bind(game)
        .bind(user)
        .bind(write.team)
        .bind(now)
        .bind(
            write
                .rationale
                .map(|r| serde_json::to_string(r).expect("a Rationale serializes")),
        )
        .bind(write.score.map(|s| s.team_a))
        .bind(write.score.map(|s| s.team_b))
        .bind(write.mvp_player_id)
}

/// Every Prediction in the League. Only the server sees all of them: what a
/// Member may see is decided by the Reveal state.
pub async fn for_league<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
) -> Result<Vec<Prediction>, sqlx::Error> {
    let sql = format!(
        "SELECT {COLUMNS} FROM predictions \
         WHERE league_id = ? ORDER BY match_id, updated_at, user_id"
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(league)
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().map(Prediction::from).collect())
}

/// Creates or changes `user`'s Prediction with all its parts (replaced as a
/// whole, see [`PredictionWrite`]), unless the Match has a stored Lock in the
/// League: then nothing is written and `None` is returned.
///
/// The check is part of the write (one statement), so a Lock or Reveal stored
/// by anyone after the caller evaluated the League still wins (ADR-0003). The
/// caller evaluates the League at `now` first, so a Lock due by the data it
/// has is stored before this runs.
pub async fn upsert<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
    game: MatchId,
    user: UserId,
    write: &PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> Result<Option<Prediction>, sqlx::Error> {
    let sql = format!(
        "{INSERT} locked_at IS NOT NULL) \
         AND NOT EXISTS (SELECT 1 FROM prediction_edit_windows \
           WHERE league_id = ?1 AND match_id = ?2 AND (user_id != ?3 OR ends_at <= ?5)) \
         {ON_CONFLICT} RETURNING {COLUMNS}"
    );
    let row = bind_write(
        sqlx::query_as(sqlx::AssertSqlSafe(sql)),
        league,
        game,
        user,
        write,
        now,
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(Prediction::from))
}

/// Creates or changes a Bot User's Prediction with all its parts (replaced as
/// a whole, like [`upsert`]), unless the Match has a stored Hard Lock in the
/// League: then nothing is written and `None` is returned.
///
/// The Bot User's counterpart of [`upsert`] (ADR-0003's amendment): the
/// humans' Lock (an early Reveal) and their final edit window do not hold it
/// back, only the Hard Lock does. The check is part of the write, and the
/// caller evaluates the League at `now` first, exactly as for [`upsert`].
pub async fn upsert_for_bot<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
    game: MatchId,
    user: UserId,
    write: &PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> Result<Option<Prediction>, sqlx::Error> {
    let sql = format!("{INSERT} hard_locked_at IS NOT NULL) {ON_CONFLICT} RETURNING {COLUMNS}");
    let row = bind_write(
        sqlx::query_as(sqlx::AssertSqlSafe(sql)),
        league,
        game,
        user,
        write,
        now,
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(Prediction::from))
}

/// Changes the optional parts (and the Rationale) of a human Member's stored
/// Prediction after the humans' Lock, keeping its winner pick (ADR-0006).
/// Nothing is written, and `None` is returned, unless the Member has a
/// stored Prediction whose winner is `write.team` and the Match has no stored
/// Hard Lock in the League.
///
/// It only updates the existing row: it never creates a Prediction, never
/// changes the winner pick, and touches no Lock or Reveal stamp and no final
/// edit window. As for [`upsert`], the conditions are part of the write (one
/// statement), and the caller evaluates the League at `now` first.
pub async fn update_parts<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
    game: MatchId,
    user: UserId,
    write: &PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> Result<Option<Prediction>, sqlx::Error> {
    let sql = format!(
        "UPDATE predictions SET updated_at = ?5, rationale_json = ?6, \
           score_a = ?7, score_b = ?8, mvp_player_id = ?9 \
         WHERE league_id = ?1 AND match_id = ?2 AND user_id = ?3 AND team_id = ?4 \
           AND NOT EXISTS (SELECT 1 FROM match_locks \
             WHERE league_id = ?1 AND match_id = ?2 AND hard_locked_at IS NOT NULL) \
         RETURNING {COLUMNS}"
    );
    let row = bind_write(
        sqlx::query_as(sqlx::AssertSqlSafe(sql)),
        league,
        game,
        user,
        write,
        now,
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(Prediction::from))
}

/// The stored Lock/Reveal stamps of every Match in the League that has any.
pub async fn stamps<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
) -> Result<HashMap<MatchId, Stamps>, sqlx::Error> {
    type Stamp = Option<DateTime<Utc>>;
    let rows: Vec<(MatchId, Stamp, Stamp, Stamp)> = sqlx::query_as(
        "SELECT match_id, locked_at, revealed_at, hard_locked_at FROM match_locks \
         WHERE league_id = ?",
    )
    .bind(league)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, locked_at, revealed_at, hard_locked_at)| {
            (
                id,
                Stamps {
                    locked_at,
                    revealed_at,
                    hard_locked_at,
                },
            )
        })
        .collect())
}

/// Persists the transitions of one evaluation. A stamp already stored is
/// never overwritten; [`Transition::Unlocked`] removes the Lock row and
/// [`Transition::HardUnlocked`] clears `hard_locked_at` when a postponed Match
/// reopens for Members who missed predicting.
pub async fn record(
    db: &mut SqliteConnection,
    league: LeagueId,
    game: MatchId,
    transitions: &[Transition],
) -> Result<(), sqlx::Error> {
    for transition in transitions {
        let (locked_at, revealed_at, hard_locked_at) = match *transition {
            Transition::Unlocked => {
                sqlx::query("DELETE FROM match_locks WHERE league_id = ? AND match_id = ?")
                    .bind(league)
                    .bind(game)
                    .execute(&mut *db)
                    .await?;
                continue;
            }
            Transition::HardUnlocked => {
                sqlx::query(
                    "UPDATE match_locks SET hard_locked_at = NULL \
                     WHERE league_id = ? AND match_id = ?",
                )
                .bind(league)
                .bind(game)
                .execute(&mut *db)
                .await?;
                continue;
            }
            Transition::Locked(at) => (Some(at), None, None),
            Transition::Revealed(at) => (None, Some(at), None),
            Transition::HardLocked(at) => (None, None, Some(at)),
        };
        sqlx::query(
            "INSERT INTO match_locks (league_id, match_id, locked_at, revealed_at, hard_locked_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (league_id, match_id) DO UPDATE SET \
               locked_at = COALESCE(match_locks.locked_at, excluded.locked_at), \
               revealed_at = COALESCE(match_locks.revealed_at, excluded.revealed_at), \
               hard_locked_at = COALESCE(match_locks.hard_locked_at, excluded.hard_locked_at)",
        )
        .bind(league)
        .bind(game)
        .bind(locked_at)
        .bind(revealed_at)
        .bind(hard_locked_at)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}
