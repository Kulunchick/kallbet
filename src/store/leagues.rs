//! Persistence of Leagues and memberships.
//!
//! A membership is a stretch of time: `joined_at` to `left_at` (`None` while
//! the User is a current Member). Leaving sets `left_at`; joining again adds a
//! new row. Later tickets compute Eligible Members from `all_memberships`.

use chrono::{DateTime, Utc};
use sqlx::{Executor, FromRow, Sqlite, SqlitePool};

use crate::domain::lock_reveal::MemberSpan;
use crate::domain::{EventId, LeagueId, Role, UserId};

#[derive(Debug, Clone, FromRow)]
pub struct League {
    pub id: LeagueId,
    pub event_id: EventId,
    pub name: String,
    pub creator_id: UserId,
    pub invite_token: String,
    pub archived_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// A League's Exact Score Points and MVP Pick Points (ADR-0007): what a
/// correct Exact Score and a correct MVP Pick are worth, whatever the Stage's
/// Points. 1 and 1 until set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow, serde::Serialize, serde::Deserialize)]
pub struct BonusPoints {
    pub exact_score_points: u32,
    pub mvp_points: u32,
}

impl Default for BonusPoints {
    fn default() -> Self {
        BonusPoints {
            exact_score_points: 1,
            mvp_points: 1,
        }
    }
}

impl BonusPoints {
    /// The largest value either setting may take.
    pub const MAX: u32 = 10;
}

/// The League's [`BonusPoints`], or the defaults when none were set.
pub async fn bonus_points<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
) -> Result<BonusPoints, sqlx::Error> {
    let row: Option<BonusPoints> = sqlx::query_as(
        "SELECT exact_score_points, mvp_points FROM league_bonus_points WHERE league_id = ?",
    )
    .bind(league)
    .fetch_optional(db)
    .await?;
    Ok(row.unwrap_or_default())
}

/// Stores the League's [`BonusPoints`] (each within `0..=BonusPoints::MAX`).
pub async fn set_bonus_points<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
    points: BonusPoints,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO league_bonus_points (league_id, exact_score_points, mvp_points)          VALUES (?, ?, ?)          ON CONFLICT (league_id) DO UPDATE SET            exact_score_points = excluded.exact_score_points, mvp_points = excluded.mvp_points",
    )
    .bind(league)
    .bind(points.exact_score_points)
    .bind(points.mvp_points)
    .execute(db)
    .await?;
    Ok(())
}

const LEAGUE_COLUMNS: &str =
    "id, event_id, name, creator_id, invite_token, archived_at, created_at";

#[derive(Debug, Clone, FromRow)]
struct MembershipRow {
    league_id: LeagueId,
    user_id: UserId,
    role: String,
    joined_at: DateTime<Utc>,
    left_at: Option<DateTime<Utc>>,
}

/// One stretch of a User's membership in a League.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub league_id: LeagueId,
    pub user_id: UserId,
    pub role: Role,
    pub joined_at: DateTime<Utc>,
    pub left_at: Option<DateTime<Utc>>,
}

impl From<MembershipRow> for Membership {
    fn from(row: MembershipRow) -> Membership {
        Membership {
            league_id: row.league_id,
            user_id: row.user_id,
            role: Role::from_code(&row.role).unwrap_or(Role::Member),
            joined_at: row.joined_at,
            left_at: row.left_at,
        }
    }
}

/// A current Member, with what the Member list shows.
#[derive(Debug, Clone)]
pub struct MemberProfile {
    pub user_id: UserId,
    pub nickname: String,
    pub avatar_url: Option<String>,
    /// A Bot User.
    pub is_bot: bool,
    pub role: Role,
    pub joined_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct MemberProfileRow {
    user_id: UserId,
    nickname: String,
    avatar_url: Option<String>,
    is_bot: bool,
    role: String,
    joined_at: DateTime<Utc>,
}

/// Creates a League and makes `creator` its admin Member, atomically. The id
/// is one above the highest ever used (`league_id_high_water`), so a deleted
/// League's id is never given out again.
pub async fn create(
    db: &SqlitePool,
    event_id: EventId,
    name: &str,
    creator: UserId,
    invite_token: &str,
    now: DateTime<Utc>,
) -> Result<League, sqlx::Error> {
    let mut tx = db.begin().await?;
    let league: League = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO leagues (id, event_id, name, creator_id, invite_token, created_at) \
         VALUES ((SELECT last + 1 FROM league_id_high_water), ?, ?, ?, ?, ?) \
         RETURNING {LEAGUE_COLUMNS}"
    )))
    .bind(event_id)
    .bind(name)
    .bind(creator)
    .bind(invite_token)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO memberships (league_id, user_id, role, joined_at) VALUES (?, ?, 'admin', ?)",
    )
    .bind(league.id)
    .bind(creator)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(league)
}

pub async fn find(db: &SqlitePool, id: LeagueId) -> Result<Option<League>, sqlx::Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {LEAGUE_COLUMNS} FROM leagues WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn find_by_invite_token(
    db: &SqlitePool,
    token: &str,
) -> Result<Option<League>, sqlx::Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {LEAGUE_COLUMNS} FROM leagues WHERE invite_token = ?"
    )))
    .bind(token)
    .fetch_optional(db)
    .await
}

/// Leagues that are not archived, oldest first: the ones the poller
/// evaluates after each pass.
pub async fn active<'e>(
    db: impl Executor<'e, Database = Sqlite>,
) -> Result<Vec<League>, sqlx::Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {LEAGUE_COLUMNS} FROM leagues WHERE archived_at IS NULL ORDER BY id"
    )))
    .fetch_all(db)
    .await
}

/// Leagues `user` currently belongs to, newest first, with their role.
pub async fn leagues_of(db: &SqlitePool, user: UserId) -> Result<Vec<(League, Role)>, sqlx::Error> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        league: League,
        role: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT l.id, l.event_id, l.name, l.creator_id, l.invite_token, l.archived_at, \
                l.created_at, m.role \
         FROM leagues l JOIN memberships m ON m.league_id = l.id \
         WHERE m.user_id = ? AND m.left_at IS NULL \
         ORDER BY l.created_at DESC, l.id DESC",
    )
    .bind(user)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.league, Role::from_code(&r.role).unwrap_or(Role::Member)))
        .collect())
}

/// The current membership of `user` in `league`; `None` when not a Member
/// (never joined, left, or was removed).
pub async fn membership(
    db: &SqlitePool,
    league: LeagueId,
    user: UserId,
) -> Result<Option<Membership>, sqlx::Error> {
    let row: Option<MembershipRow> = sqlx::query_as(
        "SELECT league_id, user_id, role, joined_at, left_at FROM memberships \
         WHERE league_id = ? AND user_id = ? AND left_at IS NULL",
    )
    .bind(league)
    .bind(user)
    .fetch_optional(db)
    .await?;
    Ok(row.map(Membership::from))
}

/// The League and `user`'s current membership in it, read in one query (so
/// both come from the same League row); `None` when either is missing.
pub async fn member_of<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
    user: UserId,
) -> Result<Option<(League, Membership)>, sqlx::Error> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        league: League,
        user_id: UserId,
        role: String,
        joined_at: DateTime<Utc>,
        left_at: Option<DateTime<Utc>>,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT l.id, l.event_id, l.name, l.creator_id, l.invite_token, l.archived_at, \
           l.created_at, m.user_id, m.role, m.joined_at, m.left_at \
         FROM leagues l JOIN memberships m ON m.league_id = l.id \
         WHERE l.id = ? AND m.user_id = ? AND m.left_at IS NULL",
    )
    .bind(league)
    .bind(user)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| {
        let membership = Membership::from(MembershipRow {
            league_id: r.league.id,
            user_id: r.user_id,
            role: r.role,
            joined_at: r.joined_at,
            left_at: r.left_at,
        });
        (r.league, membership)
    }))
}

/// Every stretch of membership ever in `league`, including ended ones. The
/// input of the Eligible Member rule.
pub async fn all_memberships<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
) -> Result<Vec<Membership>, sqlx::Error> {
    let rows: Vec<MembershipRow> = sqlx::query_as(
        "SELECT league_id, user_id, role, joined_at, left_at FROM memberships \
         WHERE league_id = ? ORDER BY joined_at, id",
    )
    .bind(league)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(Membership::from).collect())
}

/// [`all_memberships`] as the Lock/Reveal policy takes them: every stretch,
/// each marked with whether its User is a Bot User.
pub async fn member_spans<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
) -> Result<Vec<MemberSpan>, sqlx::Error> {
    type Row = (UserId, DateTime<Utc>, Option<DateTime<Utc>>, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.user_id, m.joined_at, m.left_at, u.is_bot \
         FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.league_id = ? ORDER BY m.joined_at, m.id",
    )
    .bind(league)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(user_id, joined_at, left_at, is_bot)| MemberSpan {
            user_id,
            joined_at,
            left_at,
            is_bot,
        })
        .collect())
}

/// Current Members, in the order they joined.
pub async fn members<'e>(
    db: impl Executor<'e, Database = Sqlite>,
    league: LeagueId,
) -> Result<Vec<MemberProfile>, sqlx::Error> {
    let rows: Vec<MemberProfileRow> = sqlx::query_as(
        "SELECT u.id AS user_id, u.nickname, u.avatar_url, u.is_bot, m.role, m.joined_at \
         FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.league_id = ? AND m.left_at IS NULL \
         ORDER BY m.joined_at, m.id",
    )
    .bind(league)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| MemberProfile {
            user_id: r.user_id,
            nickname: r.nickname,
            avatar_url: r.avatar_url,
            is_bot: r.is_bot,
            role: Role::from_code(&r.role).unwrap_or(Role::Member),
            joined_at: r.joined_at,
        })
        .collect())
}

/// Adds a plain Member. Does nothing when `user` is already a current Member.
pub async fn add_member(
    db: &SqlitePool,
    league: LeagueId,
    user: UserId,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO memberships (league_id, user_id, role, joined_at) VALUES (?, ?, 'member', ?) \
         ON CONFLICT DO NOTHING",
    )
    .bind(league)
    .bind(user)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Ends the current membership, recording the leave time. Returns whether
/// there was one.
pub async fn end_membership(
    db: &SqlitePool,
    league: LeagueId,
    user: UserId,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE memberships SET left_at = ? WHERE league_id = ? AND user_id = ? AND left_at IS NULL",
    )
    .bind(now)
    .bind(league)
    .bind(user)
    .execute(db)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Archives the League at `now`. The timestamp is set once and never
/// cleared: archiving an archived League keeps the first time. Returns
/// whether this call archived it.
pub async fn archive(
    db: &SqlitePool,
    league: LeagueId,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let done =
        sqlx::query("UPDATE leagues SET archived_at = ? WHERE id = ? AND archived_at IS NULL")
            .bind(now)
            .bind(league)
            .execute(db)
            .await?;
    Ok(done.rows_affected() > 0)
}

/// Replaces the Invite Link secret; the old one stops working.
pub async fn set_invite_token(
    db: &SqlitePool,
    league: LeagueId,
    token: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE leagues SET invite_token = ? WHERE id = ?")
        .bind(token)
        .bind(league)
        .execute(db)
        .await?;
    Ok(())
}

/// Sets the role of `user`'s current membership, on behalf of `by`, who must
/// still be a current admin Member at the moment of the write (checked in
/// the same statement). Returns whether it was written.
pub async fn set_role(
    db: &SqlitePool,
    league: LeagueId,
    by: UserId,
    user: UserId,
    role: Role,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE memberships SET role = ?1 \
         WHERE league_id = ?2 AND user_id = ?3 AND left_at IS NULL \
           AND EXISTS (SELECT 1 FROM memberships a WHERE a.league_id = ?2 AND a.user_id = ?4 \
                       AND a.left_at IS NULL AND a.role = 'admin')",
    )
    .bind(role.code())
    .bind(league)
    .bind(user)
    .bind(by)
    .execute(db)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Deletes a League. Everything that hangs off it goes through
/// `ON DELETE CASCADE` foreign keys, so this is the only statement needed.
pub async fn delete(db: &SqlitePool, league: LeagueId) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM leagues WHERE id = ?")
        .bind(league)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn member_count(db: &SqlitePool, league: LeagueId) -> Result<i64, sqlx::Error> {
    let (n,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM memberships WHERE league_id = ? AND left_at IS NULL")
            .bind(league)
            .fetch_one(db)
            .await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use sqlx::sqlite::SqlitePoolOptions;

    use super::*;

    /// A League stored before migration 9900 (ADR-0007) has no
    /// `league_bonus_points` row and reads the defaults, 1 and 1.
    #[tokio::test]
    async fn a_league_from_before_the_bonus_points_migration_reads_one_and_one() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let mut before = sqlx::migrate!();
        before.migrations = Cow::Owned(
            before
                .migrations
                .iter()
                .filter(|m| m.version < 9900)
                .cloned()
                .collect(),
        );
        before.run(&db).await.unwrap();
        for statement in [
            "INSERT INTO users (id, telegram_id, nickname, created_at) \
             VALUES (1, 1, 'alice', '2026-12-01T00:00:00Z')",
            "INSERT INTO events (id, name) VALUES (8302, 'Major')",
            "INSERT INTO leagues (id, event_id, name, creator_id, invite_token, created_at) \
             VALUES (7, 8302, 'Friends', 1, 'token', '2026-12-01T00:00:00Z')",
        ] {
            sqlx::query(statement).execute(&db).await.unwrap();
        }

        sqlx::migrate!().run(&db).await.unwrap();

        assert_eq!(
            bonus_points(&db, LeagueId(7)).await.unwrap(),
            BonusPoints {
                exact_score_points: 1,
                mvp_points: 1,
            }
        );
    }
}
