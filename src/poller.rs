//! Poller: refreshes Events and Matches from the `MatchSource`, then
//! evaluates every active League (Lock/Reveal, and later scoring,
//! notifications and archive).
//!
//! [`tick`] is one pass driven by `state.clock.now()`: it polls whatever is
//! due and returns. Production calls it every [`TICK_EVERY`]
//! (`runtime::spawn_background_tasks`); tests advance the `FakeClock` and call
//! it themselves.
//!
//! Cadence:
//! - the Event list every [`EVENT_LIST_EVERY`];
//! - the Matches of each Event with at least one non-archived League every
//!   [`MATCHES_EVERY`], or every [`MATCHES_EVERY_WHEN_HOT`] while one of its
//!   Matches is live or starts within [`HOT_WINDOW`].
//!
//! A failed fetch counts as a poll for the cadence (the next try waits its
//! turn; the `FallbackSource` circuit breaker handles back-off).

use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};

use crate::db;
use crate::domain::league::final_decided;
use crate::domain::scoring::Verdict;
use crate::domain::{DataSourceKind, EventId, EventSnapshot, Match, MatchStatus};
use crate::league_matches::{self, LeagueMatches};
use crate::notifications;
use crate::state::AppState;
use crate::store::events;
use crate::store::leagues::{self, League};

pub mod match_details;

pub const EVENT_LIST_EVERY: Duration = Duration::hours(6);
pub const MATCHES_EVERY: Duration = Duration::minutes(5);
pub const MATCHES_EVERY_WHEN_HOT: Duration = Duration::minutes(1);
/// A Match that starts within this window makes its Event "hot".
pub const HOT_WINDOW: Duration = Duration::minutes(45);
/// An upcoming Match whose Scheduled Start passed longer ago than this no
/// longer keeps its Event hot (stale data, not an imminent start).
const OVERDUE_LIMIT: Duration = Duration::hours(6);
/// How often production runs [`tick`].
pub const TICK_EVERY: StdDuration = StdDuration::from_secs(20);

const EVENT_LIST_KEY: &str = "event_list";

fn event_key(id: EventId) -> String {
    format!("event:{id}")
}

/// One poller pass at `state.clock.now()`. Errors are logged, never raised:
/// the next tick tries again.
pub async fn tick(state: &AppState) {
    let now = state.clock.now();
    if let Err(e) = run(state, now).await {
        tracing::error!("poller pass failed: {e}");
    }
}

async fn run(state: &AppState, now: DateTime<Utc>) -> Result<(), sqlx::Error> {
    // Store every Lock that is due by the data we already have, before new
    // data can move a Scheduled Start: a Lock that happened is never undone.
    for league in leagues::active(&state.db).await? {
        league_matches::evaluate(&state.db, &league, now).await?;
    }

    poll_event_list(state, now).await?;
    for event in events::with_active_leagues(&state.db).await? {
        poll_event(state, event, now).await?;
    }

    if let Err(error) = match_details::step(state).await {
        tracing::warn!("polling Match details failed: {error}");
    }
    for league in leagues::active(&state.db).await? {
        let matches = league_matches::evaluate(&state.db, &league, now).await?;
        after_poll(state, &league, &matches, now).await?;
    }
    Ok(())
}

/// What happens for each active League after a poll, once its Lock/Reveal
/// state is up to date. Each later ticket adds one call here:
/// #7 scoring, #16 notifications, #17 archive.
async fn after_poll(
    state: &AppState,
    league: &League,
    matches: &LeagueMatches,
    now: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    notifications::after_poll(state, league, matches, now).await?;
    archive_if_final_decided(state, league, matches, now).await?;
    Ok(())
}

/// Archives the League once the final has a winner and any MVP Picks on
/// finished Matches have settled. This keeps the Event eligible for HLTV
/// collection while the final Leaderboard can still gain Points.
pub async fn archive_if_final_decided(
    state: &AppState,
    league: &League,
    matches: &LeagueMatches,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    if league.archived_at.is_some() || !final_decided(&matches.view) {
        return Ok(false);
    }
    let awaiting_stats = matches.predictions.iter().any(|pick| {
        pick.mvp_player_id.is_some()
            && pick.match_id.0 > 0
            && matches.view.match_by_id(pick.match_id).is_some_and(|game| {
                game.data.status == MatchStatus::Finished
                    && matches.judge(game, pick.user_id).mvp == Verdict::Pending
            })
    });
    if awaiting_stats {
        return Ok(false);
    }
    leagues::archive(&state.db, league.id, now).await
}

async fn poll_event_list(state: &AppState, now: DateTime<Utc>) -> Result<(), sqlx::Error> {
    let last = events::last_polled(&state.db, EVENT_LIST_KEY).await?;
    if last.is_some_and(|at| now - at < EVENT_LIST_EVERY) {
        return Ok(());
    }
    let _ = refresh_event_list(state, now).await?;
    Ok(())
}

/// Asks the source for the Event list and stores it (the copy
/// `GET /api/events` serves); counts as a list poll for the cadence. A
/// failure is logged and keeps the stored copy; the source's error is
/// returned in the inner `Result`.
pub async fn refresh_event_list(
    state: &AppState,
    now: DateTime<Utc>,
) -> Result<Result<Vec<crate::domain::Event>, crate::ports::SourceError>, sqlx::Error> {
    events::record_poll(&state.db, EVENT_LIST_KEY, now).await?;
    match state.source.list_events().await {
        Ok(listed) => {
            events::save_list(&state.db, &listed).await?;
            Ok(Ok(listed))
        }
        Err(e) => {
            tracing::warn!("polling the Event list failed: {e}");
            Ok(Err(e))
        }
    }
}

async fn poll_event(state: &AppState, id: EventId, now: DateTime<Utc>) -> Result<(), sqlx::Error> {
    let key = event_key(id);
    let mut stored: Vec<Match> = events::base_view(&mut *state.db.acquire().await?, id)
        .await?
        .map(|view| view.matches.into_iter().map(|m| m.data).collect())
        .unwrap_or_default();
    // The cadence also follows each active League's Overrides: a Scheduled
    // Start Override that brings a Match within the hot window makes the
    // Event hot like a source's Scheduled Start does. Hand-added Matches are
    // not the Data Sources' business, so they do not count.
    for league in leagues::active(&state.db).await? {
        if league.event_id == id {
            let (view, overrides) = league_matches::effective_view_and_overrides(
                &mut *state.db.acquire().await?,
                &league,
            )
            .await?;
            stored.extend(
                view.matches
                    .into_iter()
                    .filter(|m| !overrides.is_added(m.data.id))
                    .map(|m| m.data),
            );
        }
    }
    let last = events::last_polled(&state.db, &key).await?;
    if last.is_some_and(|at| now - at < match_poll_interval(&stored, now)) {
        return Ok(());
    }
    events::record_poll(&state.db, &key, now).await?;
    match state.source.fetch_event(id).await {
        Ok(snapshot) => save_snapshot(state, &snapshot).await?,
        Err(e) => tracing::warn!("polling Event {id} failed: {e}"),
    }
    Ok(())
}

/// Stores a fetched snapshot. The fetch may have taken a while (an HLTV page
/// load can take a minute), so in the same write transaction, at the clock's
/// current time, every League on the Event is first evaluated against the
/// data stored so far: a Lock that fell due during the fetch is stamped
/// before a postponement in the snapshot could move it (ADR-0003).
async fn save_snapshot(state: &AppState, snapshot: &EventSnapshot) -> Result<(), sqlx::Error> {
    let mut tx = db::begin_write(&state.db).await?;
    let now = state.clock.now();
    for league in leagues::active(&mut *tx).await? {
        if league.event_id == snapshot.event.id {
            league_matches::evaluate_in(&mut tx, &league, now).await?;
        }
    }
    events::save_snapshot(&mut tx, snapshot, now).await?;
    if snapshot.source == DataSourceKind::Hltv {
        crate::store::external_ids::adopt_listed_matches(
            &mut tx,
            snapshot,
            Duration::hours(state.config.match_window_hours),
        )
        .await?;
    }
    tx.commit().await
}

/// How long to wait between polls of an Event with these Matches.
pub fn match_poll_interval(matches: &[Match], now: DateTime<Utc>) -> Duration {
    let hot = matches.iter().any(|m| match m.status {
        MatchStatus::Live => true,
        MatchStatus::Upcoming => m
            .scheduled_start
            .is_some_and(|start| start <= now + HOT_WINDOW && start >= now - OVERDUE_LIMIT),
        MatchStatus::Finished | MatchStatus::Cancelled => false,
    });
    if hot {
        MATCHES_EVERY_WHEN_HOT
    } else {
        MATCHES_EVERY
    }
}
