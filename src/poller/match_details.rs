use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};

use crate::domain::lock_reveal::LOCK_BEFORE_START;
use crate::domain::mvp_pick::STATS_WINDOW;
use crate::ports::SourceError;
use crate::state::AppState;
use crate::store::match_details::{self, LineupCandidate};

const LINEUP_WINDOW: Duration = Duration::hours(24);
const LINEUP_INTERVAL: Duration = Duration::minutes(30);
const STATS_INTERVAL: Duration = Duration::minutes(10);

/// One pass for Match details. The guard owns the stop and its recovery.
pub async fn step(state: &AppState) -> Result<(), sqlx::Error> {
    let now = state.clock.now();
    let candidates = match_details::lineup_candidates(
        &state.db,
        now - LINEUP_WINDOW,
        now + LINEUP_WINDOW,
        now - STATS_WINDOW,
    )
    .await?;
    let stats =
        match_details::stats_candidates(&state.db, now, now - STATS_WINDOW, now - STATS_INTERVAL)
            .await?;
    let mut lineups = HashMap::new();
    let mut ids = Vec::new();
    for candidate in candidates {
        let after_lock = hard_locked(&candidate, now);
        let due = if after_lock {
            !candidate.lineups_polled_after_lock.unwrap_or(false)
        } else {
            candidate
                .lineups_polled_at
                .is_none_or(|at| now - at >= LINEUP_INTERVAL)
        };
        if due {
            ids.push(candidate.id);
            lineups.insert(candidate.id, (candidate, after_lock));
        }
    }
    let stats: HashMap<_, _> = stats
        .into_iter()
        .map(|candidate| {
            if !lineups.contains_key(&candidate.id) {
                ids.push(candidate.id);
            }
            (candidate.id, candidate)
        })
        .collect();
    for id in ids {
        let details = match state.source.fetch_match_details(id).await {
            Ok(details) => details,
            Err(SourceError::Stopped(_) | SourceError::NotConfigured) => break,
            Err(error) => {
                tracing::warn!(match_id = %id, "polling Match details failed: {error}");
                Default::default()
            }
        };
        if let Some((candidate, after_lock)) = lineups.get(&id) {
            match_details::record_lineup_poll(
                &state.db,
                candidate,
                now,
                *after_lock,
                &details.lineups,
            )
            .await?;
        }
        if let Some(candidate) = stats.get(&id) {
            match_details::record_stats_poll(
                &state.db,
                candidate,
                now,
                details.player_stats.as_deref().unwrap_or_default(),
            )
            .await?;
        }
    }
    Ok(())
}

fn hard_locked(game: &LineupCandidate, now: DateTime<Utc>) -> bool {
    game.scheduled_start - LOCK_BEFORE_START <= now
        || game.actual_start.is_some_and(|at| at <= now)
        || matches!(game.status.as_str(), "live" | "finished" | "cancelled")
}
