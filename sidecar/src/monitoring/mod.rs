//! Ticket #75 (spec #67, item 9): monitoring of the live forecaster and the
//! collectors, for the operator.
//!
//! - [`log`]: every live forecaster prediction is recorded (`forecast_log`)
//!   and scored when its Match finishes, idempotently.
//! - [`metrics`]: accuracy, log-loss, Brier, ECE with a 10-bin reliability
//!   table, and a bootstrap 90% interval of the difference against the anchor
//!   (from 30 paired Matches).
//! - [`health`]: HLTV stop state and budget, last success and lag per
//!   collector, feature-store row counts.
//! - [`build_report`] puts them in one [`Report`] (rolling 30 days and
//!   all-time). The sidecar pushes it to KallBet (`PUT /api/ops/monitoring`),
//!   which shows it to the operator, and sends a short daily summary through
//!   the stop alert's Telegram bot when that is configured.
//!
//! The report holds no per-user data: only models, Matches' aggregates and
//! collector state.

pub mod health;
pub mod log;
pub mod metrics;

use crate::adapters::hltv::{SqliteGuardStore, TelegramAlert};
use crate::{Audit, Instant, Result};
use chrono::Duration;
use health::{CollectorHealth, CollectorProbe, HltvHealth, TableRows};
use log::VersionMetrics;
use serde::Serialize;
use std::sync::Arc;

/// How the live forecasts are windowed: the last 30 days and everything.
pub const ROLLING_DAYS: i64 = 30;
/// The report is pushed at most this often.
pub const PUSH_EVERY: Duration = Duration::minutes(10);
/// The daily Telegram summary goes out once per UTC day, from this hour.
pub const SUMMARY_HOUR: u32 = 6;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ForecasterReport {
    pub rolling_30d: Vec<VersionMetrics>,
    pub all_time: Vec<VersionMetrics>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HealthReport {
    pub hltv: HltvHealth,
    pub collectors: Vec<CollectorHealth>,
    pub feature_store: Vec<TableRows>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub generated_at: Instant,
    pub forecaster: ForecasterReport,
    pub health: HealthReport,
}

/// What the report needs to know of this sidecar's configuration.
#[derive(Clone, Copy, Debug)]
pub struct HltvBudget {
    pub enabled: bool,
    pub daily_budget: u32,
}

/// Builds the report as of `now`.
pub async fn build_report(
    audit: &Audit,
    probe: &dyn CollectorProbe,
    budget: HltvBudget,
    now: Instant,
) -> Result<Report> {
    let guard = SqliteGuardStore::from_audit(audit);
    let stop = guard.stops().await?.into_iter().rev().find(|s| s.cleared_at.is_none());
    let days: Vec<(String, i64)> =
        sqlx::query_as("SELECT day, spent FROM hltv_daily_requests ORDER BY day DESC LIMIT 14")
            .fetch_all(&audit.db)
            .await?;
    let probed = probe.probe().await?;
    Ok(Report {
        generated_at: now,
        forecaster: ForecasterReport {
            rolling_30d: audit
                .forecaster_metrics(Some(now - Duration::days(ROLLING_DAYS)))
                .await?,
            all_time: audit.forecaster_metrics(None).await?,
        },
        health: HealthReport {
            hltv: health::hltv(now, budget.enabled, budget.daily_budget, stop.as_ref(), &days),
            collectors: health::collectors(now, &probed, stop.as_ref()),
            feature_store: probed.tables,
        },
    })
}

fn pct(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

/// The daily Telegram summary: plain text, English, no names of members.
pub fn summary_text(report: &Report) -> String {
    let mut out = format!(
        "KallBet forecaster report, {} UTC\n",
        report.generated_at.format("%Y-%m-%d %H:%M")
    );
    let h = &report.health.hltv;
    out.push_str(&match &h.stop {
        Some(s) => format!(
            "HLTV: STOPPED at {} UTC (HTTP {}, {}) on {}\n",
            s.stopped_at.format("%Y-%m-%d %H:%M"),
            s.status,
            s.reason,
            s.path
        ),
        None => format!(
            "HLTV: {}, {}/{} requests today\n",
            h.state, h.today.spent, h.daily_budget
        ),
    });
    let bad: Vec<String> = report
        .health
        .collectors
        .iter()
        .filter(|c| matches!(c.state, "stale" | "stopped" | "never"))
        .map(|c| format!("{} ({})", c.label, c.state))
        .collect();
    out.push_str(&if bad.is_empty() {
        "Collectors: all reporting collectors are current\n".to_owned()
    } else {
        format!("Collectors needing attention: {}\n", bad.join(", "))
    });
    if report.forecaster.rolling_30d.is_empty() {
        out.push_str("Forecaster, 30 days: no forecasts\n");
    }
    for v in &report.forecaster.rolling_30d {
        out.push_str(&format!(
            "{} {}, 30 days: {} forecasts, {} scored, fallback {}",
            v.variant,
            v.model_version,
            v.forecasts,
            v.scored,
            pct(v.fallbacks.rate)
        ));
        if let (Some(m), Some(vs)) = (&v.model, &v.versus) {
            out.push_str(&format!(
                ", accuracy {} (vs anchor {:+.1} pp), log-loss {:.3} ({:+.3}), n={}",
                pct(m.accuracy),
                vs.accuracy_diff * 100.0,
                m.log_loss,
                vs.log_loss_diff,
                vs.paired
            ));
        }
        out.push('\n');
    }
    out
}

/// What a tick's monitoring step needs: where the collector state comes from,
/// the HLTV budget, and the Telegram bot (when configured).
pub struct Monitor {
    pub probe: Arc<dyn CollectorProbe>,
    pub budget: HltvBudget,
    pub telegram: Option<TelegramAlert>,
}

impl Audit {
    async fn state(&self, key: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT value FROM monitor_state WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.db)
            .await?)
    }

    async fn set_state(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO monitor_state(key, value) VALUES(?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.db)
        .await?;
        Ok(())
    }
}

/// What a monitoring step did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stepped {
    pub pushed: bool,
    pub summary_sent: bool,
}

impl Monitor {
    /// One monitoring step: push the report when the last push is older than
    /// [`PUSH_EVERY`], and send the daily summary once per UTC day from
    /// [`SUMMARY_HOUR`]. `publish` delivers the report JSON to KallBet.
    /// A failed push or send is retried by the next step.
    pub async fn step<F, Fut>(&self, audit: &Audit, now: Instant, publish: F) -> Result<Stepped>
    where
        F: FnOnce(serde_json::Value) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        use chrono::Timelike;
        let push_due = match audit.state("last_push").await? {
            Some(at) => at
                .parse::<Instant>()
                .map_or(true, |at| now - at >= PUSH_EVERY),
            None => true,
        };
        let today = now.format("%Y-%m-%d").to_string();
        let summary_due = self.telegram.is_some()
            && now.hour() >= SUMMARY_HOUR
            && audit.state("last_summary_day").await?.as_deref() != Some(today.as_str());
        let mut stepped = Stepped::default();
        if !push_due && !summary_due {
            return Ok(stepped);
        }
        let report = build_report(audit, self.probe.as_ref(), self.budget, now).await?;
        let pushed = if push_due {
            publish(serde_json::to_value(&report)?).await
        } else {
            Ok(())
        };
        if push_due && pushed.is_ok() {
            audit.set_state("last_push", &now.to_rfc3339()).await?;
            stepped.pushed = true;
        }
        if summary_due && let Some(telegram) = &self.telegram {
            // `send` logs a failure; the day stays unsent and the next step tries again.
            if telegram.send(&summary_text(&report)).await {
                audit.set_state("last_summary_day", &today).await?;
                stepped.summary_sent = true;
            }
        }
        pushed?;
        Ok(stepped)
    }
}
