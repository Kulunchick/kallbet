use chrono::{DateTime, Duration, Utc};

use crate::domain::lock_reveal::LOCK_BEFORE_START;
use crate::ports::SourceError;
use crate::state::AppState;
use crate::store::match_details::{self, LineupCandidate};

const LINEUP_WINDOW: Duration = Duration::hours(24);
const LINEUP_INTERVAL: Duration = Duration::minutes(30);

/// One pass for Match details. The guard owns the stop and its recovery.
pub async fn step(state: &AppState) -> Result<(), sqlx::Error> {
    let now = state.clock.now();
    let candidates =
        match_details::lineup_candidates(&state.db, now - LINEUP_WINDOW, now + LINEUP_WINDOW)
            .await?;
    for candidate in candidates {
        let after_lock = hard_locked(&candidate, now);
        let due = if after_lock {
            !candidate.lineups_polled_after_lock.unwrap_or(false)
        } else {
            candidate
                .lineups_polled_at
                .is_none_or(|at| now - at >= LINEUP_INTERVAL)
        };
        if !due {
            continue;
        }
        let details = match state.source.fetch_match_details(candidate.id).await {
            Ok(details) => details,
            Err(SourceError::Stopped(_) | SourceError::NotConfigured) => break,
            Err(error) => {
                tracing::warn!(match_id = %candidate.id, "polling Match details failed: {error}");
                Default::default()
            }
        };
        match_details::record_lineup_poll(&state.db, &candidate, now, after_lock, &details.lineups)
            .await?;
    }
    Ok(())
}

fn hard_locked(game: &LineupCandidate, now: DateTime<Utc>) -> bool {
    game.scheduled_start - LOCK_BEFORE_START <= now
        || game.actual_start.is_some_and(|at| at <= now)
        || matches!(game.status.as_str(), "live" | "finished" | "cancelled")
}
