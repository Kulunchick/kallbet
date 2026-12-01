//! [`SqliteGuardStore`]: the HLTV stop and daily budget in the sidecar's
//! SQLite file (`hltv_stops`, `hltv_daily_requests`).

use crate::{Audit, Instant, Result};
use async_trait::async_trait;
use hltv_client::{GuardStore, StopRecord, StoreError};
use sqlx::SqlitePool;
use std::path::Path;

#[derive(Clone)]
pub struct SqliteGuardStore {
    db: SqlitePool,
}

/// A stop as kept in `hltv_stops`, with how it was cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopRow {
    pub id: i64,
    pub stop: StopRecord,
    pub cleared_at: Option<Instant>,
    pub cleared_note: Option<String>,
}

type Row = (i64, Instant, String, i64, String, String, Option<Instant>, Option<String>);

fn row(r: Row) -> StopRow {
    StopRow {
        id: r.0,
        stop: StopRecord {
            at: r.1,
            url: r.2,
            status: r.3 as u16,
            reason: r.4,
            body_sha256: r.5,
        },
        cleared_at: r.6,
        cleared_note: r.7,
    }
}

/// `SELECT` of every `hltv_stops` column, as a literal (sqlx refuses built strings).
macro_rules! select_stops {
    ($rest:literal) => {
        concat!(
            "SELECT id, stopped_at, url, status, reason, body_sha256, cleared_at, cleared_note              FROM hltv_stops ",
            $rest
        )
    };
}

fn store_err(e: sqlx::Error) -> StoreError {
    StoreError(e.to_string())
}

impl SqliteGuardStore {
    pub fn from_audit(audit: &Audit) -> Self {
        Self {
            db: audit.db.clone(),
        }
    }

    /// Opens (and migrates) the sidecar's SQLite file at `path`.
    pub async fn open(path: &Path) -> Result<Self> {
        Ok(Self::from_audit(&Audit::open(path).await?))
    }

    /// Every stop, oldest first.
    pub async fn stops(&self) -> Result<Vec<StopRow>> {
        let rows: Vec<Row> = sqlx::query_as(select_stops!("ORDER BY id"))
            .fetch_all(&self.db)
            .await?;
        Ok(rows.into_iter().map(row).collect())
    }

    /// The operator's clear: closes every open stop and returns them.
    pub async fn clear_stop(&self, now: Instant, note: &str) -> Result<Vec<StopRow>> {
        let mut tx = self.db.begin().await?;
        let open: Vec<Row> = sqlx::query_as(select_stops!("WHERE cleared_at IS NULL ORDER BY id"))
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query("UPDATE hltv_stops SET cleared_at = ?, cleared_note = ? WHERE cleared_at IS NULL")
            .bind(now)
            .bind(note)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(open.into_iter().map(row).collect())
    }
}

#[async_trait]
impl GuardStore for SqliteGuardStore {
    async fn open_stop(&self) -> Result<Option<StopRecord>, StoreError> {
        let r: Option<Row> = sqlx::query_as(select_stops!("WHERE cleared_at IS NULL ORDER BY id LIMIT 1"))
        .fetch_optional(&self.db)
        .await
        .map_err(store_err)?;
        Ok(r.map(|r| row(r).stop))
    }

    async fn record_stop(&self, stop: &StopRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO hltv_stops(stopped_at, url, status, reason, body_sha256) VALUES(?,?,?,?,?)",
        )
        .bind(stop.at)
        .bind(&stop.url)
        .bind(i64::from(stop.status))
        .bind(&stop.reason)
        .bind(&stop.body_sha256)
        .execute(&self.db)
        .await
        .map_err(store_err)?;
        Ok(())
    }

    async fn try_charge(&self, day: &str, limit: u32) -> Result<bool, StoreError> {
        if limit == 0 {
            return Ok(false);
        }
        // One statement, so two connections (or processes) cannot both take
        // the last request of the day.
        let done = sqlx::query(
            "INSERT INTO hltv_daily_requests(day, spent) VALUES(?, 1)
             ON CONFLICT(day) DO UPDATE SET spent = spent + 1 WHERE spent < ?",
        )
        .bind(day)
        .bind(i64::from(limit))
        .execute(&self.db)
        .await
        .map_err(store_err)?;
        Ok(done.rows_affected() == 1)
    }

    async fn spent(&self, day: &str) -> Result<u32, StoreError> {
        let spent: Option<i64> =
            sqlx::query_scalar("SELECT spent FROM hltv_daily_requests WHERE day = ?")
                .bind(day)
                .fetch_optional(&self.db)
                .await
                .map_err(store_err)?;
        Ok(spent.unwrap_or(0) as u32)
    }
}
