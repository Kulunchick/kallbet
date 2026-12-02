use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};

use crate::domain::lock_reveal::LOCK_BEFORE_START;
use crate::domain::mvp_pick::STATS_WINDOW;
use crate::ports::SourceError;
use crate::state::AppState;
use crate::store::match_details::{self, LineupCandidate};

const LINEUP_WINDOW: Duration = Duration::hours(24);
const PRE_LOCK_WINDOW: Duration = Duration::hours(1);
const LINEUP_RETRY: Duration = Duration::hours(4);
const STATS_DELAY: Duration = Duration::minutes(30);
const STATS_RETRY: Duration = Duration::hours(1);
const FINISHED_START_AGE: Duration = Duration::hours(36);
const PAGES_PER_PASS: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LineupPoll {
    BeforeLock,
    AfterLock,
    First,
    Retry,
}

/// One pass for Match details. The guard owns the stop and its recovery.
pub async fn step(state: &AppState) -> Result<(), sqlx::Error> {
    let now = state.clock.now();
    let candidates = match_details::lineup_candidates(
        &state.db,
        now - LINEUP_WINDOW,
        now + LINEUP_WINDOW,
        now - STATS_WINDOW,
        now - FINISHED_START_AGE,
    )
    .await?;
    let stats = match_details::stats_candidates(
        &state.db,
        now,
        now - STATS_DELAY,
        now - FINISHED_START_AGE,
        now - STATS_WINDOW,
        now - STATS_RETRY,
    )
    .await?;
    let mut due: Vec<_> = candidates
        .into_iter()
        .filter_map(|game| lineup_due(&game, now).map(|poll| (poll, game)))
        .collect();
    due.sort_by_key(|(poll, _)| *poll);
    let mut ids = Vec::new();
    let lineups: HashMap<_, _> = due
        .into_iter()
        .map(|(poll, game)| {
            ids.push(game.id);
            (game.id, (game, poll))
        })
        .collect();
    let stats: HashMap<_, _> = stats
        .into_iter()
        .map(|candidate| {
            if !lineups.contains_key(&candidate.id) {
                ids.push(candidate.id);
            }
            (candidate.id, candidate)
        })
        .collect();
    for id in ids.into_iter().take(PAGES_PER_PASS) {
        let details = match state.source.fetch_match_details(id).await {
            Ok(details) => details,
            Err(SourceError::Stopped(_) | SourceError::NotConfigured) => break,
            Err(error) => {
                tracing::warn!(match_id = %id, "polling Match details failed: {error}");
                Default::default()
            }
        };
        if let Some((candidate, poll)) = lineups.get(&id) {
            match_details::record_lineup_poll(
                &state.db,
                candidate,
                now,
                *poll == LineupPoll::AfterLock,
                *poll == LineupPoll::BeforeLock,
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

fn lineup_due(game: &LineupCandidate, now: DateTime<Utc>) -> Option<LineupPoll> {
    let lock = game.scheduled_start - LOCK_BEFORE_START;
    let locked = lock <= now
        || game.actual_start.is_some_and(|at| at <= now)
        || matches!(game.status.as_str(), "live" | "finished" | "cancelled");
    if locked && !game.lineups_polled_after_lock {
        Some(LineupPoll::AfterLock)
    } else if !locked && now >= lock - PRE_LOCK_WINDOW && !game.lineups_polled_before_lock {
        Some(LineupPoll::BeforeLock)
    } else if game.lineups_polled_at.is_none() {
        Some(LineupPoll::First)
    } else if game.lineups_retry
        && game
            .lineups_polled_at
            .is_some_and(|at| now - at >= LINEUP_RETRY)
    {
        Some(LineupPoll::Retry)
    } else {
        None
    }
}
