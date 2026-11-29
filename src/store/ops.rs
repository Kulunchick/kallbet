//! The operator's monitoring report (`ops_monitoring`, ticket #75): the latest
//! one the sidecar pushed.

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;

/// Keeps `report` (JSON text) as the latest, replacing the previous one.
pub async fn save_monitoring(
    db: &SqlitePool,
    report: &str,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ops_monitoring(id, report, received_at) VALUES(1, ?, ?)
         ON CONFLICT(id) DO UPDATE SET report = excluded.report, received_at = excluded.received_at",
    )
    .bind(report)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// The latest report (JSON text) and when it arrived.
pub async fn monitoring(db: &SqlitePool) -> Result<Option<(String, DateTime<Utc>)>, sqlx::Error> {
    sqlx::query_as("SELECT report, received_at FROM ops_monitoring WHERE id = 1")
        .fetch_optional(db)
        .await
}
