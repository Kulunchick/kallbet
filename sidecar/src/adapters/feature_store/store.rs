//! `SqliteFeatureStore`: the `FeatureStore` port over the sidecar's SQLite
//! file (migration `6900_feature_store.sql`), plus the idempotent upserts the
//! collectors and the backfill write through.
//!
//! Point in time: `feature_rows` returns only rows whose `finished_at` is
//! strictly before the request's cutoff (the engine checks again on its own).
use crate::forecaster_features::store::{
    FeatureRequest, FeatureRows, FeatureStore, HltvRecord, Observation, PageFacts, PlayedMap,
    RankingEntry, ResultRow, Timestamp, VrsEstimate,
};
use crate::team_names::team_key;
use crate::{Format, HARD_LOCK_LEAD};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool, sqlite::SqliteConnectOptions};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::Mutex;

const HOUR: i64 = 3_600_000_000;
/// HLTV records link to the PandaScore Match of the same pair nearest in start, within 6 h.
pub const LINK_WINDOW: i64 = 6 * HOUR;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("feature store database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("feature store migration: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("feature store JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("feature store: {0}")]
    Invalid(String),
}

pub fn micros(at: crate::Instant) -> Timestamp {
    at.timestamp_micros()
}

pub fn format_name(format: Format) -> &'static str {
    match format {
        Format::Bo1 => "bo1",
        Format::Bo3 => "bo3",
        Format::Bo5 => "bo5",
    }
}

/// One side of a finished Match.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub id: Option<i64>,
    pub name: String,
    pub key: String,
}
impl Side {
    pub fn named(id: Option<i64>, name: &str) -> Self {
        Self {
            id,
            name: name.to_owned(),
            key: team_key(name),
        }
    }
}

/// A finished, scored PandaScore Match.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishedMatch {
    pub match_id: i64,
    pub tournament_id: Option<i64>,
    pub serie_id: Option<i64>,
    pub tier: Option<String>,
    pub teams: [Side; 2],
    pub format: Option<Format>,
    pub scheduled_at: Option<Timestamp>,
    pub begin_at: Option<Timestamp>,
    pub cutoff: Timestamp,
    pub a_won: bool,
    pub scores: Option<[i32; 2]>,
    /// The reported finish, if after the start: `None` is never read.
    pub finished_at: Option<Timestamp>,
}

/// A parsed HLTV match record, ready to store.
#[derive(Debug, Clone)]
pub struct StoredRecord {
    pub hltv_match_id: i64,
    /// The linked PandaScore Match, when known (else linked by `link`).
    pub match_id: Option<i64>,
    pub teams: [Side; 2],
    pub event_id: Option<i64>,
    pub event_name: Option<String>,
    pub format: Option<String>,
    pub started_at: Timestamp,
    pub lan: Option<bool>,
    pub details: Value,
    pub maps: Vec<PlayedMap>,
    pub finished_at: Option<Timestamp>,
}

/// The pre-match view of a match page, in page team order.
#[derive(Debug, Clone)]
pub struct StoredPage {
    pub hltv_match_id: i64,
    pub finished_at: Timestamp,
    pub match_id: Option<i64>,
    pub team_keys: [String; 2],
    pub team_ids: [Option<i64>; 2],
    pub started_at: Option<Timestamp>,
    pub lan: Option<bool>,
    pub details: Option<Value>,
    pub projected: bool,
}

/// One team on a stored weekly ranking (name kept for the operator).
#[derive(Debug, Clone)]
pub struct WeekEntry {
    pub entry: RankingEntry,
    pub name: String,
}

/// What an upsert wrote: new rows, and rows that were already there (a rerun
/// of the same input reports only the latter).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Upsert {
    pub inserted: u64,
    pub updated: u64,
}
impl Upsert {
    pub fn add_all(&mut self, other: Upsert) {
        self.inserted += other.inserted;
        self.updated += other.updated;
    }
    fn add(&mut self, new: bool) {
        if new {
            self.inserted += 1;
        } else {
            self.updated += 1;
        }
    }
}

#[derive(Default)]
struct History {
    results: Vec<ResultRow>,
    hltv: Vec<HltvRecord>,
    weeks: Vec<Observation<Vec<RankingEntry>>>,
    badges: Vec<Observation<(String, u32)>>,
    /// Valve snapshots (known from, keyed points in page order).
    vrs: Vec<(Timestamp, HashMap<String, i32>)>,
    /// HLTV match id -> the cutoff of its linked Match (the page-row guard).
    cutoff_of_hltv: HashMap<i64, Timestamp>,
}

pub struct SqliteFeatureStore {
    db: SqlitePool,
    cache: Mutex<Option<(i64, i64, Arc<History>)>>,
}

impl SqliteFeatureStore {
    /// Opens (creating if missing) and migrates the sidecar's SQLite file.
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let db = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await?;
        sqlx::migrate!("./migrations").run(&db).await?;
        Ok(Self::new(db))
    }

    /// Over an already migrated pool.
    pub fn new(db: SqlitePool) -> Self {
        Self {
            db,
            cache: Mutex::new(None),
        }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.db
    }

    async fn bump(&self, tx: &mut sqlx::SqliteConnection) -> Result<(), StoreError> {
        sqlx::query("UPDATE fs_revision SET revision = revision + 1 WHERE id = 1")
            .execute(&mut *tx)
            .await?;
        Ok(())
    }

    async fn exists(
        tx: &mut sqlx::SqliteConnection,
        sql: &'static str,
        binds: &[i64],
    ) -> Result<bool, StoreError> {
        let mut q = sqlx::query_scalar::<_, i64>(sql);
        for b in binds {
            q = q.bind(*b);
        }
        Ok(q.fetch_optional(&mut *tx).await?.is_some())
    }

    pub async fn upsert_matches(
        &self,
        rows: &[FinishedMatch],
        fetched_at: Timestamp,
    ) -> Result<Upsert, StoreError> {
        let mut out = Upsert::default();
        let mut tx = self.db.begin().await?;
        for m in rows {
            let new = !Self::exists(
                &mut tx,
                "SELECT 1 FROM fs_matches WHERE match_id = ?",
                &[m.match_id],
            )
            .await?;
            sqlx::query(
                "INSERT INTO fs_matches(match_id, tournament_id, serie_id, tier, team_a_id, team_a, team_a_key,
                    team_b_id, team_b, team_b_key, format, scheduled_at, begin_at, cutoff, a_won, score_a, score_b,
                    finished_at, fetched_at)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(match_id) DO UPDATE SET tournament_id=excluded.tournament_id,
                    serie_id=excluded.serie_id, tier=excluded.tier, team_a_id=excluded.team_a_id,
                    team_a=excluded.team_a, team_a_key=excluded.team_a_key, team_b_id=excluded.team_b_id,
                    team_b=excluded.team_b, team_b_key=excluded.team_b_key, format=excluded.format,
                    scheduled_at=excluded.scheduled_at, begin_at=excluded.begin_at, cutoff=excluded.cutoff,
                    a_won=excluded.a_won, score_a=excluded.score_a, score_b=excluded.score_b,
                    finished_at=excluded.finished_at, fetched_at=excluded.fetched_at",
            )
            .bind(m.match_id)
            .bind(m.tournament_id)
            .bind(m.serie_id)
            .bind(&m.tier)
            .bind(m.teams[0].id)
            .bind(&m.teams[0].name)
            .bind(&m.teams[0].key)
            .bind(m.teams[1].id)
            .bind(&m.teams[1].name)
            .bind(&m.teams[1].key)
            .bind(m.format.map(format_name))
            .bind(m.scheduled_at)
            .bind(m.begin_at)
            .bind(m.cutoff)
            .bind(m.a_won)
            .bind(m.scores.map(|s| s[0]))
            .bind(m.scores.map(|s| s[1]))
            .bind(m.finished_at)
            .bind(fetched_at)
            .execute(&mut *tx)
            .await?;
            out.add(new);
        }
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// Stores a record and its played maps. A record linking to a Match that
    /// another record already holds stays unlinked (the first one wins).
    /// Stores records, each with the time it was fetched.
    pub async fn upsert_records(
        &self,
        records: &[(StoredRecord, Timestamp)],
    ) -> Result<Upsert, StoreError> {
        let mut out = Upsert::default();
        let mut tx = self.db.begin().await?;
        for (r, fetched_at) in records {
            out.add(Self::upsert_record(&mut tx, r, *fetched_at).await?);
        }
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn upsert_record(
        tx: &mut sqlx::SqliteConnection,
        r: &StoredRecord,
        fetched_at: Timestamp,
    ) -> Result<bool, StoreError> {
        let new = !Self::exists(
            &mut *tx,
            "SELECT 1 FROM fs_hltv_records WHERE hltv_match_id = ?",
            &[r.hltv_match_id],
        )
        .await?;
        let mut match_id = r.match_id;
        if let Some(id) = match_id
            && Self::exists(
                &mut *tx,
                "SELECT 1 FROM fs_hltv_records WHERE match_id = ? AND hltv_match_id <> ?",
                &[id, r.hltv_match_id],
            )
            .await?
        {
            match_id = None;
        }
        sqlx::query(
            "INSERT INTO fs_hltv_records(hltv_match_id, match_id, team_a, team_a_key, team_a_id, team_b,
                team_b_key, team_b_id, event_id, event_name, format, started_at, lan, details, finished_at, fetched_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(hltv_match_id) DO UPDATE SET
                match_id=coalesce(excluded.match_id, fs_hltv_records.match_id),
                team_a=excluded.team_a, team_a_key=excluded.team_a_key, team_a_id=excluded.team_a_id,
                team_b=excluded.team_b, team_b_key=excluded.team_b_key, team_b_id=excluded.team_b_id,
                event_id=excluded.event_id, event_name=excluded.event_name, format=excluded.format,
                started_at=excluded.started_at, lan=excluded.lan, details=excluded.details,
                finished_at=coalesce(excluded.finished_at, fs_hltv_records.finished_at),
                fetched_at=excluded.fetched_at",
        )
        .bind(r.hltv_match_id)
        .bind(match_id)
        .bind(&r.teams[0].name)
        .bind(&r.teams[0].key)
        .bind(r.teams[0].id)
        .bind(&r.teams[1].name)
        .bind(&r.teams[1].key)
        .bind(r.teams[1].id)
        .bind(r.event_id)
        .bind(&r.event_name)
        .bind(&r.format)
        .bind(r.started_at)
        .bind(r.lan)
        .bind(serde_json::to_string(&r.details)?)
        .bind(r.finished_at)
        .bind(fetched_at)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM fs_hltv_maps WHERE hltv_match_id = ?")
            .bind(r.hltv_match_id)
            .execute(&mut *tx)
            .await?;
        for (position, map) in r.maps.iter().enumerate() {
            sqlx::query(
                "INSERT INTO fs_hltv_maps(hltv_match_id, position, map_name, a_won, score_a, score_b,
                    finished_at, fetched_at)
                 VALUES(?,?,?,?,?,?,(SELECT finished_at FROM fs_hltv_records WHERE hltv_match_id = ?),?)",
            )
            .bind(r.hltv_match_id)
            .bind(position as i64)
            .bind(&map.name)
            .bind(map.a_won)
            .bind(map.scores.map(|s| s[0]))
            .bind(map.scores.map(|s| s[1]))
            .bind(r.hltv_match_id)
            .bind(fetched_at)
            .execute(&mut *tx)
            .await?;
        }
        Ok(new)
    }

    pub async fn upsert_pages(
        &self,
        pages: &[StoredPage],
        fetched_at: Timestamp,
    ) -> Result<Upsert, StoreError> {
        let mut out = Upsert::default();
        let mut tx = self.db.begin().await?;
        for p in pages {
            out.add(Self::upsert_page(&mut tx, p, fetched_at).await?);
        }
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(out)
    }

    async fn upsert_page(
        tx: &mut sqlx::SqliteConnection,
        p: &StoredPage,
        fetched_at: Timestamp,
    ) -> Result<bool, StoreError> {
        let new = sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM fs_hltv_pages WHERE hltv_match_id = ? AND finished_at = ?",
        )
        .bind(p.hltv_match_id)
        .bind(p.finished_at)
        .fetch_optional(&mut *tx)
        .await?
        .is_none();
        sqlx::query(
            "INSERT INTO fs_hltv_pages(hltv_match_id, finished_at, match_id, team_a_key, team_b_key,
                team_a_id, team_b_id, started_at, lan, details, projected, fetched_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(hltv_match_id, finished_at) DO UPDATE SET
                match_id=coalesce(excluded.match_id, fs_hltv_pages.match_id),
                team_a_key=excluded.team_a_key, team_b_key=excluded.team_b_key,
                team_a_id=excluded.team_a_id, team_b_id=excluded.team_b_id,
                started_at=excluded.started_at, lan=excluded.lan, details=excluded.details,
                projected=excluded.projected, fetched_at=excluded.fetched_at",
        )
        .bind(p.hltv_match_id)
        .bind(p.finished_at)
        .bind(p.match_id)
        .bind(&p.team_keys[0])
        .bind(&p.team_keys[1])
        .bind(p.team_ids[0])
        .bind(p.team_ids[1])
        .bind(p.started_at)
        .bind(p.lan)
        .bind(p.details.as_ref().map(serde_json::to_string).transpose()?)
        .bind(p.projected)
        .bind(fetched_at)
        .execute(&mut *tx)
        .await?;
        Ok(new)
    }

    /// Rank badges `(team key, known from, rank, HLTV team id)`.
    pub async fn upsert_badges(
        &self,
        badges: &[(String, Timestamp, u32, Option<i64>)],
        fetched_at: Timestamp,
    ) -> Result<Upsert, StoreError> {
        let mut out = Upsert::default();
        let mut tx = self.db.begin().await?;
        for (key, at, rank, team_id) in badges {
            let done = sqlx::query(
                "INSERT INTO fs_hltv_rank_badges(team_key, finished_at, rank, hltv_team_id, fetched_at)
                 VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING",
            )
            .bind(key)
            .bind(at)
            .bind(i64::from(*rank))
            .bind(team_id)
            .bind(fetched_at)
            .execute(&mut *tx)
            .await?;
            out.add(done.rows_affected() == 1);
        }
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// A weekly ranking (`week` = `YYYY-MM-DD`), replacing a stored copy.
    pub async fn upsert_ranking_week(
        &self,
        week: &str,
        finished_at: Timestamp,
        entries: &[WeekEntry],
        fetched_at: Timestamp,
    ) -> Result<bool, StoreError> {
        let mut tx = self.db.begin().await?;
        let new =
            sqlx::query_scalar::<_, i64>("SELECT 1 FROM fs_hltv_ranking_weeks WHERE week = ?")
                .bind(week)
                .fetch_optional(&mut *tx)
                .await?
                .is_none();
        sqlx::query(
            "INSERT INTO fs_hltv_ranking_weeks(week, finished_at, fetched_at) VALUES(?,?,?)
             ON CONFLICT(week) DO UPDATE SET finished_at=excluded.finished_at, fetched_at=excluded.fetched_at",
        )
        .bind(week)
        .bind(finished_at)
        .bind(fetched_at)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM fs_hltv_ranking_entries WHERE week = ?")
            .bind(week)
            .execute(&mut *tx)
            .await?;
        for (position, e) in entries.iter().enumerate() {
            sqlx::query(
                "INSERT INTO fs_hltv_ranking_entries(week, position, rank, team_id, team_name, team_key, points)
                 VALUES(?,?,?,?,?,?,?)",
            )
            .bind(week)
            .bind(position as i64)
            .bind(i64::from(e.entry.rank))
            .bind(e.entry.id)
            .bind(&e.name)
            .bind(&e.entry.key)
            .bind(i64::from(e.entry.points))
            .execute(&mut *tx)
            .await?;
        }
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(new)
    }

    /// Records dated market or Valve inputs as they were read.
    pub async fn record_observations(
        &self,
        rows: &[NewObservation],
        fetched_at: Timestamp,
    ) -> Result<Upsert, StoreError> {
        let mut out = Upsert::default();
        let mut tx = self.db.begin().await?;
        for o in rows {
            let new = sqlx::query_scalar::<_, i64>(
                "SELECT 1 FROM fs_observations WHERE kind = ? AND match_id = ? AND team_a_key = ?
                   AND team_b_key = ? AND format = ? AND finished_at = ?",
            )
            .bind(o.kind.name())
            .bind(o.match_id.unwrap_or(0))
            .bind(&o.teams[0])
            .bind(&o.teams[1])
            .bind(format_name(o.format))
            .bind(o.observed_at)
            .fetch_optional(&mut *tx)
            .await?
            .is_none();
            sqlx::query(
                "INSERT INTO fs_observations(kind, match_id, team_a_key, team_b_key, format, finished_at, value,
                    source, fetched_at)
                 VALUES(?,?,?,?,?,?,?,?,?)
                 ON CONFLICT DO UPDATE SET value=excluded.value, source=excluded.source,
                    fetched_at=excluded.fetched_at",
            )
            .bind(o.kind.name())
            .bind(o.match_id.unwrap_or(0))
            .bind(&o.teams[0])
            .bind(&o.teams[1])
            .bind(format_name(o.format))
            .bind(o.observed_at)
            .bind(serde_json::to_string(&o.value)?)
            .bind(&o.source)
            .bind(fetched_at)
            .execute(&mut *tx)
            .await?;
            out.add(new);
        }
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// Links unlinked records to the finished Match of the same team pair
    /// whose actual start is nearest (within 6 h), lowest HLTV id first, and
    /// copies each linked Match's known finish onto its record, maps and pages.
    /// Returns how many records were newly linked.
    pub async fn link(&self) -> Result<u64, StoreError> {
        let mut tx = self.db.begin().await?;
        let unlinked: Vec<(i64, String, String, i64)> = sqlx::query_as(
            "SELECT hltv_match_id, team_a_key, team_b_key, started_at FROM fs_hltv_records
             WHERE match_id IS NULL ORDER BY hltv_match_id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut linked = 0;
        for (hid, a, b, started) in unlinked {
            let best: Option<i64> = sqlx::query_scalar(
                "SELECT match_id FROM fs_matches
                 WHERE ((team_a_key = ?1 AND team_b_key = ?2) OR (team_a_key = ?2 AND team_b_key = ?1))
                   AND begin_at IS NOT NULL AND abs(begin_at - ?3) <= ?4
                 ORDER BY abs(begin_at - ?3), cutoff, match_id LIMIT 1",
            )
            .bind(&a)
            .bind(&b)
            .bind(started)
            .bind(LINK_WINDOW)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(mid) = best else { continue };
            let taken =
                sqlx::query_scalar::<_, i64>("SELECT 1 FROM fs_hltv_records WHERE match_id = ?")
                    .bind(mid)
                    .fetch_optional(&mut *tx)
                    .await?
                    .is_some();
            if !taken {
                sqlx::query("UPDATE fs_hltv_records SET match_id = ? WHERE hltv_match_id = ?")
                    .bind(mid)
                    .bind(hid)
                    .execute(&mut *tx)
                    .await?;
                linked += 1;
            }
        }
        sqlx::query(
            "UPDATE fs_hltv_records SET finished_at =
                (SELECT m.finished_at FROM fs_matches m WHERE m.match_id = fs_hltv_records.match_id)
             WHERE match_id IS NOT NULL AND finished_at IS NULL",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE fs_hltv_maps SET finished_at =
                (SELECT r.finished_at FROM fs_hltv_records r WHERE r.hltv_match_id = fs_hltv_maps.hltv_match_id)
             WHERE finished_at IS NULL",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE fs_hltv_pages SET match_id =
                (SELECT r.match_id FROM fs_hltv_records r WHERE r.hltv_match_id = fs_hltv_pages.hltv_match_id)
             WHERE match_id IS NULL",
        )
        .execute(&mut *tx)
        .await?;
        self.bump(&mut tx).await?;
        tx.commit().await?;
        Ok(linked)
    }

    /// The team keys of the Match a record is linked to.
    pub async fn linked_keys(&self, hltv_match_id: i64) -> Result<Option<[String; 2]>, StoreError> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT m.team_a_key, m.team_b_key FROM fs_hltv_records r
             JOIN fs_matches m ON m.match_id = r.match_id WHERE r.hltv_match_id = ?",
        )
        .bind(hltv_match_id)
        .fetch_optional(&self.db)
        .await?;
        Ok(row.map(|(a, b)| [a, b]))
    }

    /// Row counts per table, for the operator and the backfill report.
    pub async fn counts(&self) -> Result<Vec<(&'static str, i64)>, StoreError> {
        let mut out = vec![];
        for (table, sql) in [
            ("fs_matches", "SELECT count(*) FROM fs_matches"),
            ("fs_hltv_records", "SELECT count(*) FROM fs_hltv_records"),
            ("fs_hltv_maps", "SELECT count(*) FROM fs_hltv_maps"),
            ("fs_hltv_pages", "SELECT count(*) FROM fs_hltv_pages"),
            (
                "fs_hltv_rank_badges",
                "SELECT count(*) FROM fs_hltv_rank_badges",
            ),
            (
                "fs_hltv_ranking_weeks",
                "SELECT count(*) FROM fs_hltv_ranking_weeks",
            ),
            (
                "fs_hltv_ranking_entries",
                "SELECT count(*) FROM fs_hltv_ranking_entries",
            ),
            ("fs_observations", "SELECT count(*) FROM fs_observations"),
            ("fs_hltv_targets", "SELECT count(*) FROM fs_hltv_targets"),
            ("vrs_snapshots", "SELECT count(*) FROM vrs_snapshots"),
        ] {
            let n: i64 = sqlx::query_scalar(sql).fetch_one(&self.db).await?;
            out.push((table, n));
        }
        Ok(out)
    }

    async fn history(&self) -> Result<Arc<History>, StoreError> {
        let revision: i64 = sqlx::query_scalar("SELECT revision FROM fs_revision WHERE id = 1")
            .fetch_one(&self.db)
            .await?;
        let snapshots: i64 = sqlx::query_scalar("SELECT count(*) FROM vrs_snapshots")
            .fetch_one(&self.db)
            .await?;
        let mut cache = self.cache.lock().await;
        if let Some((r, s, h)) = cache.as_ref()
            && *r == revision
            && *s == snapshots
        {
            return Ok(h.clone());
        }
        let history = Arc::new(self.load_history().await?);
        *cache = Some((revision, snapshots, history.clone()));
        Ok(history)
    }

    async fn load_history(&self) -> Result<History, StoreError> {
        let mut h = History::default();
        for row in sqlx::query(
            "SELECT m.match_id, m.finished_at, m.cutoff, m.team_a_key, m.team_b_key, m.a_won, m.score_a,
                    m.score_b, r.lan
             FROM fs_matches m LEFT JOIN fs_hltv_records r ON r.match_id = m.match_id
             WHERE m.finished_at IS NOT NULL ORDER BY m.finished_at, m.match_id",
        )
        .fetch_all(&self.db)
        .await?
        {
            h.results.push(ResultRow {
                match_id: row.get(0),
                finished_at: row.get(1),
                cutoff: row.get(2),
                teams: [row.get(3), row.get(4)],
                a_won: row.get(5),
                scores: pair(row.get(6), row.get(7)),
                lan: row.get(8),
            });
        }
        let mut maps: HashMap<i64, Vec<PlayedMap>> = HashMap::new();
        for row in sqlx::query(
            "SELECT hltv_match_id, map_name, a_won, score_a, score_b FROM fs_hltv_maps
             ORDER BY hltv_match_id, position",
        )
        .fetch_all(&self.db)
        .await?
        {
            maps.entry(row.get(0)).or_default().push(PlayedMap {
                name: row.get(1),
                a_won: row.get(2),
                scores: pair(row.get(3), row.get(4)),
            });
        }
        for row in sqlx::query(
            "SELECT r.hltv_match_id, r.match_id, r.finished_at, r.team_a_key, r.team_b_key, r.details, m.cutoff
             FROM fs_hltv_records r JOIN fs_matches m ON m.match_id = r.match_id
             ORDER BY r.hltv_match_id",
        )
        .fetch_all(&self.db)
        .await?
        {
            let hid: i64 = row.get(0);
            h.cutoff_of_hltv.insert(hid, row.get(6));
            let Some(finished_at) = row.get::<Option<i64>, _>(2) else {
                continue;
            };
            let details: Value = serde_json::from_str(row.get::<&str, _>(5))?;
            h.hltv.push(HltvRecord {
                match_id: row.get(1),
                finished_at,
                teams: [row.get(3), row.get(4)],
                maps: maps.remove(&hid).unwrap_or_default(),
                details: engine_details(&details),
            });
        }
        let mut weeks: Vec<(String, i64)> = sqlx::query_as(
            "SELECT week, finished_at FROM fs_hltv_ranking_weeks ORDER BY finished_at, week",
        )
        .fetch_all(&self.db)
        .await?;
        let mut entries: HashMap<String, Vec<RankingEntry>> = HashMap::new();
        for row in sqlx::query(
            "SELECT week, team_id, team_key, rank, points FROM fs_hltv_ranking_entries ORDER BY week, position",
        )
        .fetch_all(&self.db)
        .await?
        {
            entries.entry(row.get(0)).or_default().push(RankingEntry {
                id: row.get(1),
                key: row.get(2),
                rank: row.get::<i64, _>(3) as u32,
                points: row.get::<i64, _>(4) as u32,
            });
        }
        for (week, at) in weeks.drain(..) {
            h.weeks.push(Observation {
                observed_at: at,
                value: entries.remove(&week).unwrap_or_default(),
            });
        }
        for (key, at, rank) in sqlx::query_as::<_, (String, i64, i64)>(
            "SELECT team_key, finished_at, rank FROM fs_hltv_rank_badges ORDER BY finished_at, team_key, rank",
        )
        .fetch_all(&self.db)
        .await?
        {
            h.badges.push(Observation {
                observed_at: at,
                value: (key, rank as u32),
            });
        }
        for markdown in
            sqlx::query_scalar::<_, String>("SELECT markdown FROM vrs_snapshots ORDER BY id")
                .fetch_all(&self.db)
                .await?
        {
            let Ok((observed, rows)) = crate::vrs::snapshot_rows(&markdown) else {
                continue;
            };
            let mut points = HashMap::new();
            for (name, value) in rows {
                points.entry(team_key(&name)).or_insert(value);
            }
            h.vrs.push((micros(observed), points));
        }
        h.vrs.sort_by_key(|(at, _)| *at);
        Ok(h)
    }

    async fn observations(
        &self,
        kind: ObservationKind,
        request: &FeatureRequest,
    ) -> Result<Vec<(Timestamp, Value, bool)>, StoreError> {
        let [a, b] = &request.teams;
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT finished_at, value, team_a_key FROM fs_observations
             WHERE kind = ? AND match_id = ? AND format = ? AND finished_at < ?
               AND ((team_a_key = ? AND team_b_key = ?) OR (team_a_key = ? AND team_b_key = ?))
             ORDER BY finished_at",
        )
        .bind(kind.name())
        .bind(request.match_id.unwrap_or(0))
        .bind(format_name(request.format))
        .bind(request.cutoff)
        .bind(a)
        .bind(b)
        .bind(b)
        .bind(a)
        .fetch_all(&self.db)
        .await?;
        // A row stored for the other team order is turned to the request's.
        rows.into_iter()
            .map(|(at, v, first)| Ok((at, serde_json::from_str(&v)?, first != *a)))
            .collect()
    }

    async fn pages(
        &self,
        request: &FeatureRequest,
        history: &History,
    ) -> Result<Vec<Observation<PageFacts>>, StoreError> {
        let Some(match_id) = request.match_id else {
            return Ok(vec![]);
        };
        let [a, b] = &request.teams;
        let start = request.cutoff + HARD_LOCK_LEAD.num_microseconds().unwrap_or(0);
        let rows = sqlx::query(
            "SELECT hltv_match_id, finished_at, team_a_key, team_b_key, lan, details FROM fs_hltv_pages
             WHERE finished_at < ?1 AND (match_id = ?2 OR (match_id IS NULL AND started_at IS NOT NULL
               AND abs(started_at - ?3) <= ?4
               AND ((team_a_key = ?5 AND team_b_key = ?6) OR (team_a_key = ?6 AND team_b_key = ?5))))
             ORDER BY finished_at, hltv_match_id",
        )
        .bind(request.cutoff)
        .bind(match_id)
        .bind(start)
        .bind(LINK_WINDOW)
        .bind(a)
        .bind(b)
        .fetch_all(&self.db)
        .await?;
        let mut out = vec![];
        for row in rows {
            let hid: i64 = row.get(0);
            let (ka, kb): (String, String) = (row.get(2), row.get(3));
            // As the research: a page whose teams match neither request side
            // keeps its venue but no page facts.
            let swap = if ka == *a {
                Some(false)
            } else if kb == *a || ka == *b {
                Some(true)
            } else {
                None
            };
            let details: Option<String> = row.get(5);
            let mut details = details
                .filter(|_| swap.is_some())
                .map(|d| serde_json::from_str::<Value>(&d))
                .transpose()?;
            let lan: Option<bool> = row.get(4);
            if details.is_none() && lan.is_none() {
                continue;
            }
            let swap = swap == Some(true);
            if let Some(d) = details.as_mut() {
                if swap {
                    *d = super::hltv_pages::swap_pre(d);
                }
                guard(d, hid, request.cutoff, &history.cutoff_of_hltv);
                let ids: Vec<Value> = d["teams"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| t["id"].clone())
                    .collect();
                d["page_team_ids"] = Value::Array(ids);
            }
            let team_ids = details
                .as_ref()
                .and_then(|d| d["page_team_ids"].as_array())
                .filter(|ids| ids.len() == 2)
                .map_or([0, 0], |ids| [0, 1].map(|i| ids[i].as_i64().unwrap_or(0)));
            out.push(Observation {
                observed_at: row.get(1),
                value: PageFacts {
                    match_id,
                    team_ids,
                    lan,
                    details: details.unwrap_or(Value::Null),
                },
            });
        }
        Ok(out)
    }
}

/// A dated request-level input, for `record_observations`. `match_id`
/// `None`: a hypothetical pairing. `value`: the market's series probability
/// for team A, or a `VrsEstimate`.
#[derive(Debug, Clone)]
pub struct NewObservation {
    pub kind: ObservationKind,
    pub match_id: Option<i64>,
    pub teams: [String; 2],
    pub format: Format,
    pub observed_at: Timestamp,
    pub value: Value,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationKind {
    Market,
    Vrs,
}
impl ObservationKind {
    fn name(self) -> &'static str {
        match self {
            Self::Market => "market",
            Self::Vrs => "vrs",
        }
    }
}

fn pair(a: Option<i64>, b: Option<i64>) -> Option<[i32; 2]> {
    Some([a? as i32, b? as i32])
}

/// The research guards on a page's own lists: a past-matches row that is
/// this Match or a linked Match whose cutoff is not earlier, and a
/// head-to-head row dated at or after the cutoff, are dropped.
fn guard(pre: &mut Value, hid: i64, cutoff: Timestamp, cutoffs: &HashMap<i64, Timestamp>) {
    if let Some(past) = pre["past"].as_object_mut() {
        for sides in past.values_mut() {
            for rows in sides.as_array_mut().into_iter().flatten() {
                if let Some(rows) = rows.as_array_mut() {
                    rows.retain(|r| {
                        let mid = r["mid"].as_i64();
                        mid != Some(hid)
                            && mid
                                .and_then(|m| cutoffs.get(&m))
                                .is_none_or(|&c| c < cutoff)
                    });
                }
            }
        }
    }
    if let Some(rows) = pre["h2h"]["rows"].as_array_mut() {
        rows.retain(|r| {
            r["unix_ms"].as_i64().is_some_and(|ms| ms * 1000 < cutoff)
                && r["mid"].as_i64() != Some(hid)
        });
    }
}

/// What the feature engine reads of a stored record (the database keeps the
/// full parsed statistics).
pub fn engine_details(d: &Value) -> Value {
    let players = |v: &Value, keys: &[&str]| -> Value {
        v.as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                Value::Object(
                    keys.iter()
                        .map(|k| ((*k).to_owned(), p[*k].clone()))
                        .collect(),
                )
            })
            .collect()
    };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    json!({
        "started_at": d["started_at"],
        "overall": list(&d["overall"]).iter().map(|t| json!({
            "team_name": t["team_name"],
            "players": players(&t["players"], &["player_id", "rating", "swing_pct", "eadr"]),
        })).collect::<Vec<_>>(),
        "per_map": list(&d["per_map"]).iter().map(|m| json!({
            "map_name": m["map_name"],
            "teams": list(&m["teams"]).iter().map(|t| json!({
                "players": players(&t["players"], &["player_id", "rating"]),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "veto": players(&d["veto"], &["team", "action", "map_name"]),
        "halves": d["halves"].as_array().cloned().unwrap_or_default(),
        "sides": d["sides"].as_object().map(|s| s.iter().map(|(id, v)| (id.clone(), json!({
            "ct": {"rating": v["ct"]["rating"]}, "t": {"rating": v["t"]["rating"]},
        }))).collect::<serde_json::Map<_, _>>()).unwrap_or_default(),
        "lineups": d["lineups"],
        "igl": d["igl"],
    })
}

#[async_trait::async_trait]
impl FeatureStore for SqliteFeatureStore {
    type Error = StoreError;

    async fn feature_rows(&self, request: &FeatureRequest) -> Result<FeatureRows, StoreError> {
        let cutoff = request.cutoff;
        let history = self.history().await?;
        let visible = |at: Timestamp| at < cutoff;
        let mut rows = FeatureRows {
            results: history
                .results
                .iter()
                .filter(|r| visible(r.finished_at))
                .cloned()
                .collect(),
            hltv: history
                .hltv
                .iter()
                .filter(|r| visible(r.finished_at))
                .cloned()
                .collect(),
            ranking_weeks: history
                .weeks
                .iter()
                .filter(|w| visible(w.observed_at))
                .cloned()
                .collect(),
            rank_badges: history
                .badges
                .iter()
                .filter(|b| visible(b.observed_at))
                .cloned()
                .collect(),
            ..FeatureRows::default()
        };
        for (at, value, flip) in self.observations(ObservationKind::Market, request).await? {
            let p = value
                .as_f64()
                .ok_or_else(|| StoreError::Invalid("market value".into()))?;
            rows.market.push(Observation {
                observed_at: at,
                value: if flip { 1.0 - p } else { p },
            });
        }
        for (at, value, flip) in self.observations(ObservationKind::Vrs, request).await? {
            let mut v: VrsEstimate = serde_json::from_value(value)?;
            if flip {
                v.series_p = 1.0 - v.series_p;
                v.points.reverse();
            }
            rows.vrs.push(Observation {
                observed_at: at,
                value: v,
            });
        }
        if let Some((at, points)) = history.vrs.iter().rev().find(|(at, _)| visible(*at)) {
            let [a, b] = request.teams.each_ref().map(|t| points.get(t).copied());
            if let (Some(a), Some(b)) = (a, b) {
                let p = crate::vrs::map_probability(a, b);
                rows.vrs.push(Observation {
                    observed_at: *at,
                    value: VrsEstimate {
                        series_p: crate::vrs::series_probability(p, request.format),
                        points: [a, b],
                    },
                });
            }
        }
        rows.pages = self.pages(request, &history).await?;
        Ok(rows)
    }
}
