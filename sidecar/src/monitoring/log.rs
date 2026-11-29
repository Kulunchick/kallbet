//! The forecast log (`forecast_log`): every live forecaster prediction, scored
//! when its Match finishes. Both writes are idempotent.

use super::metrics::{self, Row, Scores, Versus};
use crate::{Audit, Instant, Result};
use serde::Serialize;
use std::collections::BTreeMap;

/// One forecast to record.
#[derive(Clone, Debug, PartialEq)]
pub struct Forecast {
    pub bot: String,
    pub match_id: i64,
    pub event_id: i64,
    pub team_a_id: i64,
    pub team_b_id: i64,
    pub variant: String,
    pub model_version: String,
    /// P(team A wins) the bot decided from.
    pub p: f64,
    pub pick_team_id: Option<i64>,
    /// `missing_inputs`, `no_model_file`, `feature_order`, `invalid_model`.
    pub fallback_reason: Option<String>,
    pub fallback_detail: Option<String>,
    pub anchor_p: Option<f64>,
    pub forecasted_at: Instant,
}

pub use crate::MatchOutcome as MatchResult;

#[derive(sqlx::FromRow)]
struct Logged {
    variant: String,
    model_version: String,
    p: f64,
    fallback_reason: Option<String>,
    anchor_p: Option<f64>,
    outcome: Option<String>,
}

impl Audit {
    /// Records a forecast. A forecast of the same bot, Match and model version
    /// replaces the earlier one while it is unscored; a scored one stays.
    pub async fn record_forecast(&self, f: &Forecast) -> Result<()> {
        sqlx::query(
            "INSERT INTO forecast_log(bot, match_id, event_id, team_a_id, team_b_id, variant, model_version,
                 p, pick_team_id, fallback_reason, fallback_detail, anchor_p, forecasted_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(bot, match_id, model_version) DO UPDATE SET
                 p=excluded.p, pick_team_id=excluded.pick_team_id,
                 fallback_reason=excluded.fallback_reason, fallback_detail=excluded.fallback_detail,
                 anchor_p=excluded.anchor_p, forecasted_at=excluded.forecasted_at
             WHERE forecast_log.outcome IS NULL",
        )
        .bind(&f.bot)
        .bind(f.match_id)
        .bind(f.event_id)
        .bind(f.team_a_id)
        .bind(f.team_b_id)
        .bind(&f.variant)
        .bind(&f.model_version)
        .bind(f.p)
        .bind(f.pick_team_id)
        .bind(&f.fallback_reason)
        .bind(&f.fallback_detail)
        .bind(f.anchor_p)
        .bind(f.forecasted_at)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Match ids of `bot`'s forecasts still waiting for a result.
    pub async fn unscored_matches(&self, bot: &str) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT match_id FROM forecast_log WHERE bot = ? AND outcome IS NULL",
        )
        .bind(bot)
        .fetch_all(&self.db)
        .await?)
    }

    /// Scores every unscored forecast of `result`'s Match; returns how many it
    /// scored. A winner that is neither team is a Void. Scored rows never
    /// change, so running it again scores nothing.
    pub async fn score_forecasts(&self, result: MatchResult, now: Instant) -> Result<u64> {
        let done = sqlx::query(
            "UPDATE forecast_log SET scored_at = ?1, outcome = CASE
                 WHEN ?2 IS NULL THEN 'void'
                 WHEN ?2 = team_a_id THEN 'win_a'
                 WHEN ?2 = team_b_id THEN 'win_b'
                 ELSE 'void' END
             WHERE match_id = ?3 AND outcome IS NULL",
        )
        .bind(now)
        .bind(result.winner)
        .bind(result.match_id)
        .execute(&self.db)
        .await?;
        Ok(done.rows_affected())
    }

    /// The forecasts made at or after `since` (all of them when `None`).
    async fn logged(&self, since: Option<Instant>) -> Result<Vec<Logged>> {
        Ok(sqlx::query_as(
            "SELECT variant, model_version, p, fallback_reason, anchor_p, outcome FROM forecast_log
             WHERE (?1 IS NULL OR forecasted_at >= ?1) ORDER BY id",
        )
        .bind(since)
        .fetch_all(&self.db)
        .await?)
    }

    /// Per model version, over the forecasts made since `since`.
    pub async fn forecaster_metrics(&self, since: Option<Instant>) -> Result<Vec<VersionMetrics>> {
        Ok(aggregate(self.logged(since).await?))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fallbacks {
    pub total: usize,
    /// `total` over every forecast of the version.
    pub rate: f64,
    pub by_reason: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VersionMetrics {
    pub variant: String,
    pub model_version: String,
    /// Every forecast recorded, scored or not, fallbacks included.
    pub forecasts: usize,
    /// Forecasts of the model itself (no fallback) whose Match is scored,
    /// Voids left out.
    pub scored: usize,
    pub fallbacks: Fallbacks,
    /// The model on its `scored` Matches.
    pub model: Option<Scores>,
    /// The anchor on the Matches where it had a probability too.
    pub anchor: Option<Scores>,
    /// Model against anchor on those same Matches.
    pub versus: Option<Versus>,
}

fn aggregate(rows: Vec<Logged>) -> Vec<VersionMetrics> {
    let mut groups: BTreeMap<(String, String), Vec<Logged>> = BTreeMap::new();
    for r in rows {
        groups.entry((r.variant.clone(), r.model_version.clone())).or_default().push(r);
    }
    groups
        .into_iter()
        .map(|((variant, model_version), rows)| {
            let forecasts = rows.len();
            let mut by_reason = BTreeMap::new();
            let (mut own, mut paired_model, mut paired_anchor) = (vec![], vec![], vec![]);
            for r in &rows {
                if let Some(reason) = &r.fallback_reason {
                    *by_reason.entry(reason.clone()).or_insert(0) += 1;
                    continue;
                }
                let a_won = match r.outcome.as_deref() {
                    Some("win_a") => true,
                    Some("win_b") => false,
                    _ => continue,
                };
                let model = Row { p: r.p, a_won };
                own.push(model);
                if let Some(anchor) = r.anchor_p {
                    paired_model.push(model);
                    paired_anchor.push(Row { p: anchor, a_won });
                }
            }
            let total = by_reason.values().sum();
            let pairs: Vec<_> = paired_model.iter().copied().zip(paired_anchor.iter().copied()).collect();
            VersionMetrics {
                variant,
                model_version,
                forecasts,
                scored: own.len(),
                fallbacks: Fallbacks {
                    total,
                    rate: total as f64 / forecasts as f64,
                    by_reason,
                },
                model: metrics::scores(&own),
                anchor: metrics::scores(&paired_anchor),
                versus: metrics::versus(&pairs),
            }
        })
        .collect()
}
