//! Collector health (#75): the HLTV stop state and request budget, the last
//! run and lag of each collector, and what the feature store holds. The pure
//! part ([`collectors`], [`hltv`]) works from a [`Probe`] and the guard's rows;
//! [`SqliteProbe`] reads a probe from the sidecar's SQLite file.

use crate::adapters::hltv::StopRow;
use crate::{Instant, Result};
use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::Serialize;
use sqlx::SqlitePool;

/// A collector the report always lists, its label and how old its last run
/// may be, in seconds. Names are the feature store's
/// (`fs_collector_state.collector`), plus the two older feeds.
pub const EXPECTED: &[(&str, &str, i64)] = &[
    ("pandascore-finished", "PandaScore finished Matches", 6 * 3600),
    ("hltv", "HLTV match pages", 24 * 3600),
    ("hltv-ranking", "HLTV ranking", 8 * 86400),
    ("vrs", "Valve regional standings", 40 * 86400),
    ("market", "Market prices", 6 * 3600),
];

/// What one collector last did, as the store keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectorRun {
    pub name: String,
    pub last_run_at: Option<Instant>,
    pub stopped_at: Option<Instant>,
    pub stop_reason: Option<String>,
}

/// Row count and newest `finished_at` of one feature-store table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TableRows {
    pub table: String,
    pub rows: i64,
    pub newest_finished_at: Option<Instant>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    pub collectors: Vec<CollectorRun>,
    pub tables: Vec<TableRows>,
}

/// Where the collectors' state comes from. The SQLite file is one
/// implementation; tests script their own.
#[async_trait]
pub trait CollectorProbe: Send + Sync {
    async fn probe(&self) -> Result<Probe>;
}

/// `state` is `ok`, `stale` (last run older than the collector's expected
/// interval), `stopped` (HLTV stop), `never` (listed, no run yet) or
/// `not_configured` (nothing reports it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CollectorHealth {
    pub name: String,
    pub label: String,
    pub state: &'static str,
    pub last_success_at: Option<Instant>,
    pub lag_seconds: Option<i64>,
    pub max_lag_seconds: i64,
    pub stop_reason: Option<String>,
}

fn is_hltv(name: &str) -> bool {
    name.starts_with("hltv")
}

/// The expected collectors in order, then any other the store reports.
/// `hltv_stop`: the guard's open stop, which stops every HLTV collector.
pub fn collectors(now: Instant, probe: &Probe, hltv_stop: Option<&StopRow>) -> Vec<CollectorHealth> {
    let mut known: Vec<(String, String, i64)> = EXPECTED
        .iter()
        .map(|&(n, l, m)| (n.to_owned(), l.to_owned(), m))
        .collect();
    for run in &probe.collectors {
        if !known.iter().any(|(n, ..)| *n == run.name) {
            known.push((run.name.clone(), run.name.clone(), 24 * 3600));
        }
    }
    known
        .into_iter()
        .map(|(name, label, max_lag_seconds)| {
            let run = probe.collectors.iter().find(|r| r.name == name);
            let last = run.and_then(|r| r.last_run_at);
            let lag = last.map(|at| (now - at).num_seconds().max(0));
            let stopped =
                is_hltv(&name) && (hltv_stop.is_some() || run.is_some_and(|r| r.stopped_at.is_some()));
            let state = if stopped {
                "stopped"
            } else if run.is_none() {
                "not_configured"
            } else if last.is_none() {
                "never"
            } else if lag.is_some_and(|l| l > max_lag_seconds) {
                "stale"
            } else {
                "ok"
            };
            let stop_reason = if stopped {
                hltv_stop
                    .map(|s| s.stop.reason.clone())
                    .or_else(|| run.and_then(|r| r.stop_reason.clone()))
            } else {
                None
            };
            CollectorHealth {
                name,
                label,
                state,
                last_success_at: last,
                lag_seconds: lag,
                max_lag_seconds,
                stop_reason,
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HltvStop {
    pub stopped_at: Instant,
    pub status: u16,
    pub reason: String,
    /// The URL's path only (no query).
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DayRequests {
    pub day: String,
    pub spent: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HltvHealth {
    pub enabled: bool,
    /// `off`, `active` or `stopped`.
    pub state: &'static str,
    pub stop: Option<HltvStop>,
    /// The configured daily budget (HTTP requests per UTC day).
    pub daily_budget: u32,
    pub today: DayRequests,
    /// The last seven UTC days, newest first.
    pub recent: Vec<DayRequests>,
}

/// `days`: `(YYYY-MM-DD, spent)` rows of the guard's counter.
pub fn hltv(
    now: Instant,
    enabled: bool,
    daily_budget: u32,
    open_stop: Option<&StopRow>,
    days: &[(String, i64)],
) -> HltvHealth {
    let today_key = now.format("%Y-%m-%d").to_string();
    let spent = |day: &str| days.iter().find(|(d, _)| d == day).map_or(0, |(_, s)| *s);
    let recent = (0..7)
        .map(|i| {
            let day = (now - Duration::days(i)).format("%Y-%m-%d").to_string();
            DayRequests {
                spent: spent(&day),
                day,
            }
        })
        .collect();
    HltvHealth {
        enabled,
        state: match (enabled, open_stop) {
            (_, Some(_)) => "stopped",
            (false, None) => "off",
            (true, None) => "active",
        },
        stop: open_stop.map(|s| HltvStop {
            stopped_at: s.stop.at,
            status: s.stop.status,
            reason: s.stop.reason.clone(),
            path: crate::adapters::hltv::telegram::path_only(&s.stop.url).to_owned(),
        }),
        daily_budget,
        today: DayRequests {
            spent: spent(&today_key),
            day: today_key,
        },
        recent,
    }
}

/// The probe over the sidecar's SQLite file: `fs_collector_state` and the
/// `fs_*` tables of the feature store when they exist, `vrs_snapshots` and
/// `odds_batches` for the two older feeds.
pub struct SqliteProbe {
    db: SqlitePool,
}

impl SqliteProbe {
    pub fn new(db: SqlitePool) -> Self {
        Self { db }
    }

    async fn has_table(&self, name: &str) -> Result<bool> {
        let found: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?")
                .bind(name)
                .fetch_optional(&self.db)
                .await?;
        Ok(found.is_some())
    }
}

fn micros(at: i64) -> Option<Instant> {
    Utc.timestamp_micros(at).single()
}

fn run_of(name: &str, at: Option<Instant>) -> CollectorRun {
    CollectorRun {
        name: name.to_owned(),
        last_run_at: at,
        stopped_at: None,
        stop_reason: None,
    }
}

macro_rules! table_rows {
    ($self:ident, $out:ident, $($table:literal),+) => {$(
        if $self.has_table($table).await? {
            let (rows, newest): (i64, Option<i64>) = sqlx::query_as(
                concat!("SELECT COUNT(*), MAX(finished_at) FROM ", $table),
            )
            .fetch_one(&$self.db)
            .await?;
            $out.push(TableRows {
                table: $table.to_owned(),
                rows,
                newest_finished_at: newest.and_then(micros),
            });
        }
    )+};
}

#[async_trait]
impl CollectorProbe for SqliteProbe {
    async fn probe(&self) -> Result<Probe> {
        let mut probe = Probe::default();
        if self.has_table("fs_collector_state").await? {
            // A collector saves its state after a run that finished; the HLTV
            // stop is the guard's (`hltv_stops`), not the store's.
            let rows: Vec<(String, Option<i64>)> = sqlx::query_as(
                "SELECT collector, last_run_at FROM fs_collector_state ORDER BY collector",
            )
            .fetch_all(&self.db)
            .await?;
            for (name, last) in rows {
                probe.collectors.push(run_of(&name, last.and_then(micros)));
            }
        }
        // The HLTV page collector keeps no state row of its own: its last
        // success is the newest page or record it stored.
        if self.has_table("fs_hltv_pages").await? && !probe.collectors.iter().any(|c| c.name == "hltv") {
            let newest: Option<i64> = sqlx::query_scalar(
                "SELECT MAX(t) FROM (SELECT MAX(fetched_at) AS t FROM fs_hltv_pages
                 UNION ALL SELECT MAX(fetched_at) FROM fs_hltv_records)",
            )
            .fetch_one(&self.db)
            .await?;
            if let Some(at) = newest.and_then(micros) {
                probe.collectors.push(run_of("hltv", Some(at)));
            }
        }
        let mut tables = Vec::new();
        table_rows!(
            self,
            tables,
            "fs_matches",
            "fs_hltv_records",
            "fs_hltv_maps",
            "fs_hltv_pages",
            "fs_hltv_rank_badges",
            "fs_hltv_ranking_weeks",
            "fs_observations"
        );
        probe.tables = tables;
        let vrs: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT MAX(observed_at) FROM vrs_snapshots")
                .fetch_one(&self.db)
                .await?;
        probe.collectors.push(run_of("vrs", vrs));
        let market: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT MAX(captured_at) FROM odds_batches")
                .fetch_one(&self.db)
                .await?;
        probe.collectors.push(run_of("market", market));
        Ok(probe)
    }
}
