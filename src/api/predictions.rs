//! Predictions API: upsert a Member's Prediction.
//!
//! `PUT /api/leagues/{id}/matches/{match_id}/prediction` with
//! `{"team_id": n, "score"?: {team_a, team_b} | null,
//! "mvp_player_id"?: n | null, "rationale"?: Rationale | null}`
//! → 200 `{match_id, user_id, team_id, score, mvp_player_id, updated_at}`.
//! Errors: 404 `not_found` (not a Member, or no such Match in the League's
//! effective view), 409 `match_locked`, 422 `rationale_invalid`,
//! `score_invalid`, `team_not_in_match`, `score_not_available`,
//! `player_not_in_match` and `lineups_not_available` (an MVP Pick outside the
//! announced lineups, or before there are any).
//!
//! The Prediction is replaced as a whole: every optional part (#77: the
//! Exact Score of #79, the MVP Pick of #82) left out or `null` is cleared.
//! Validation order: membership, archive, the body's own shape (Rationale,
//! score), then the Lock, then the parts against the Match
//! ([`validate_parts`]).
//!
//! The Rationale (#23, `domain::rationale`) is replaced with the Prediction: a
//! write without one leaves the Prediction without one. It is not in the
//! response: it leaves the server only with the revealed Prediction
//! (`api::matches::predictions_view`).
//!
//! The Prediction is always the caller's own (`CurrentUser`, a session or a
//! Bot User's Bearer token); nothing in the path or body names a User. A
//! human's winner pick is Locked by an early Reveal, a Bot User only by the
//! Hard Lock. After the humans' Lock and before the Hard Lock a human may
//! still change the optional parts of a stored Prediction by sending its
//! winner pick unchanged (ADR-0006, [`predict_parts_after_lock`]).
//!
//! Lock is re-checked on the server at submission, from the same evaluation
//! the Matches view uses, so a stale page cannot bypass it.

use axum::extract::{Path, State};
use axum::routing::put;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sqlx::SqliteConnection;

use crate::api::leagues::require_writable;
use crate::auth::session::CurrentUser;
use crate::db;
use crate::domain::effective_match::SourcedMatch;
use crate::api::matches::MatchLineups;
use crate::domain::exact_score;
use crate::domain::mvp_pick::{self, MvpError};
use crate::domain::rationale::Rationale;
use crate::domain::{LeagueId, MatchId, MatchScore, TeamId, UserId};
use crate::error::{ApiError, ApiResult};
use crate::league_matches;
use crate::state::AppState;
use crate::store::leagues::{self, League};
use crate::store::match_details;
use crate::store::predictions::{self, Prediction, PredictionWrite};

pub fn router() -> Router<AppState> {
    Router::new().route("/leagues/{id}/matches/{match_id}/prediction", put(upsert))
}

#[derive(Deserialize)]
struct Body {
    team_id: TeamId,
    /// Read as any JSON value and validated by [`Rationale::parse`], so that
    /// every malformed Rationale answers 422 `rationale_invalid`.
    #[serde(default)]
    rationale: serde_json::Value,
    /// #79: the Exact Score. Read as any JSON value so that every malformed
    /// one answers 422 `score_invalid`.
    #[serde(default)]
    score: serde_json::Value,
    /// #82: the MVP Pick. Read as any JSON value so that anything but a whole
    /// number or `null` answers 422 `player_not_in_match`.
    #[serde(default)]
    mvp_player_id: serde_json::Value,
}

/// `null` or absent: no MVP Pick. A whole number is a player id; anything
/// else names no player of the Match.
fn parse_mvp(value: serde_json::Value) -> Result<Option<i64>, ApiError> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_i64()
        .map(Some)
        .ok_or_else(|| ApiError::unprocessable(MvpError::PlayerNotInMatch.code()))
}

/// The shape of an Exact Score in the body: `{team_a, team_b}`, nothing else.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScoreBody {
    team_a: u8,
    team_b: u8,
}

/// `null` or absent: no Exact Score. Anything but `{team_a, team_b}` with
/// small whole numbers is 422 `score_invalid`.
fn parse_score(value: serde_json::Value) -> Result<Option<MatchScore>, ApiError> {
    if value.is_null() {
        return Ok(None);
    }
    // serde would also read a struct from an array (`[2, 1]`).
    if !value.is_object() {
        return Err(ApiError::unprocessable("score_invalid"));
    }
    let body: ScoreBody =
        serde_json::from_value(value).map_err(|_| ApiError::unprocessable("score_invalid"))?;
    Ok(Some(MatchScore {
        team_a: body.team_a,
        team_b: body.team_b,
    }))
}

async fn upsert(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((id, match_id)): Path<(LeagueId, MatchId)>,
    Json(body): Json<Body>,
) -> ApiResult<Json<Prediction>> {
    // Check, write and the Reveal evaluation are one write transaction
    // (ADR-0003): no Lock or Reveal can be stored between them, and `now` is
    // read once the transaction holds the write lock.
    let mut tx = db::begin_write(&state.db).await?;
    let (league, _) = leagues::member_of(&mut *tx, id, user.id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    require_writable(&league)?;
    let rationale = Rationale::parse(body.rationale)
        .map_err(|_| ApiError::unprocessable("rationale_invalid"))?;
    let write = PredictionWrite {
        team: body.team_id,
        score: parse_score(body.score)?,
        mvp_player_id: parse_mvp(body.mvp_player_id)?,
        rationale: rationale.as_ref(),
    };
    let now = state.clock.now();
    let result = if user.is_bot {
        predict_as_bot(&mut tx, &league, user.id, match_id, write, now).await
    } else {
        predict(&mut tx, &league, user.id, match_id, write, now).await
    };
    db::finish(tx, result).await.map(Json)
}

/// Checks every part of `write` against the Match: the team plays it (both
/// teams known), and each optional part is allowed for it. A new part of a
/// Prediction adds its check here, after the winner's. `lineups` are the
/// Match's announced lineups for its current teams, if known; `kept_mvp` is
/// the MVP Pick already stored, which a write may send again unchanged even
/// after its player left the lineup (the Member keeps it, see
/// `domain::mvp_pick`), so changing the winner never fails over it.
fn validate_parts(
    game: &SourcedMatch,
    lineups: Option<&MatchLineups>,
    kept_mvp: Option<i64>,
    write: &PredictionWrite,
) -> ApiResult<()> {
    let game = &game.data;
    if game.team_a.is_none() || game.team_b.is_none() || !game.teams().contains(&Some(write.team)) {
        return Err(ApiError::unprocessable("team_not_in_match"));
    }
    if let Some(score) = write.score {
        exact_score::validate(game, write.team, score)
            .map_err(|e| ApiError::unprocessable(e.code()))?;
    }
    if let Some(player) = write.mvp_player_id.filter(|&p| Some(p) != kept_mvp) {
        let ids = lineups.map(MatchLineups::player_ids);
        mvp_pick::validate(ids.as_deref(), player).map_err(|e| ApiError::unprocessable(e.code()))?;
    }
    Ok(())
}

/// The announced lineups of `game`'s current teams, read only when `write`
/// has an MVP Pick to check against them.
async fn lineups_of(
    db: &mut SqliteConnection,
    game: &SourcedMatch,
    write: &PredictionWrite<'_>,
) -> ApiResult<Option<MatchLineups>> {
    if write.mvp_player_id.is_none() {
        return Ok(None);
    }
    let stored = match_details::lineups_for_match(db, game.data.id).await?;
    Ok(MatchLineups::of(&game.data, Some(&stored)))
}

/// A Bot User's Prediction (ADR-0003's amendment): open until the Match's
/// Hard Lock, whatever the humans' early Reveal and final edit window say.
/// It never opens that window, and it changes nothing about when the humans
/// Reveal.
async fn predict_as_bot(
    db: &mut SqliteConnection,
    league: &League,
    user: UserId,
    match_id: MatchId,
    write: PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> ApiResult<Prediction> {
    let matches = league_matches::evaluate_in(db, league, now).await?;
    let game = matches
        .view
        .match_by_id(match_id)
        .ok_or(ApiError::not_found())?;
    let outcome = matches.outcome(match_id).ok_or(ApiError::not_found())?;
    // A Bot User that joined after the Hard Lock is caught by it too.
    if outcome.is_hard_locked() {
        return Err(ApiError::conflict("match_locked"));
    }
    let lineups = lineups_of(db, game, &write).await?;
    let kept = matches
        .prediction_of(match_id, user)
        .and_then(|p| p.mvp_player_id);
    validate_parts(game, lineups.as_ref(), kept, &write)?;
    predictions::upsert_for_bot(&mut *db, league.id, match_id, user, &write, now)
        .await?
        .ok_or(ApiError::conflict("match_locked"))
}

/// A human Member's write after the humans' Lock (an early Reveal or the end
/// of the final edit window) and before the Hard Lock (ADR-0006): it may set,
/// change or clear the optional parts (Exact Score, MVP Pick) of the
/// Member's stored Prediction, provided `write.team` is that Prediction's
/// winner pick. A changed winner, no stored Prediction (or one that does not
/// count: a team no longer playing, a Member not Eligible) and the Hard Lock
/// are 409 `match_locked`. The Rationale is replaced with the write, as
/// always. Nothing here opens an edit window or touches a Lock or Reveal
/// stamp: the Match stays Locked for the winner pick.
async fn predict_parts_after_lock(
    db: &mut SqliteConnection,
    league: &League,
    user: UserId,
    matches: &league_matches::LeagueMatches,
    game: &SourcedMatch,
    write: PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> ApiResult<Prediction> {
    let match_id = game.data.id;
    let outcome = matches.outcome(match_id).ok_or(ApiError::not_found())?;
    let stored = matches
        .prediction_of(match_id, user)
        .filter(|_| outcome.eligible.contains(&user));
    let Some(stored) = stored else {
        return Err(ApiError::conflict("match_locked"));
    };
    if outcome.is_hard_locked() || stored.team_id != write.team {
        return Err(ApiError::conflict("match_locked"));
    }
    let lineups = lineups_of(db, game, &write).await?;
    validate_parts(game, lineups.as_ref(), stored.mvp_player_id, &write)?;
    predictions::update_parts(&mut *db, league.id, match_id, user, &write, now)
        .await?
        .ok_or(ApiError::conflict("match_locked"))
}

async fn predict(
    db: &mut SqliteConnection,
    league: &League,
    user: UserId,
    match_id: MatchId,
    write: PredictionWrite<'_>,
    now: DateTime<Utc>,
) -> ApiResult<Prediction> {
    let matches = league_matches::evaluate_in(db, league, now).await?;
    let game = matches
        .view
        .match_by_id(match_id)
        .ok_or(ApiError::not_found())?;
    let outcome = matches.outcome(match_id).ok_or(ApiError::not_found())?;
    if outcome.is_locked() {
        return predict_parts_after_lock(db, league, user, &matches, game, write, now).await;
    }
    let window = matches.edit_windows.get(&match_id);
    if window.is_some_and(|(owner, _)| *owner != user) {
        return Err(ApiError::conflict("match_locked"));
    }
    let lineups = lineups_of(db, game, &write).await?;
    let kept = matches
        .prediction_of(match_id, user)
        .and_then(|p| p.mvp_player_id);
    validate_parts(game, lineups.as_ref(), kept, &write)?;
    let prediction = predictions::upsert(&mut *db, league.id, match_id, user, &write, now)
        .await?
        .ok_or(ApiError::conflict("match_locked"))?;
    // The last human Eligible Member to predict gets the final edit window.
    // Bot Users are not waited for (`awaited` holds the humans only).
    if window.is_none()
        && matches.prediction_of(match_id, user).is_none()
        && outcome.awaited.contains(&user)
        && outcome
            .awaited
            .iter()
            .all(|&member| member == user || matches.prediction_of(match_id, member).is_some())
    {
        sqlx::query(
            "INSERT INTO prediction_edit_windows (league_id, match_id, user_id, ends_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(league.id)
        .bind(match_id)
        .bind(user)
        .bind(now + crate::domain::lock_reveal::FINAL_EDIT_WINDOW)
        .execute(&mut *db)
        .await?;
    }
    league_matches::evaluate_in(db, league, now).await?;
    Ok(prediction)
}
