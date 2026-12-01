//! Matches API: a League's effective Matches grouped by Stage and round
//! (Swiss record bucket, Playoffs round), with each Match's Lock state and
//! the caller's own Prediction.
//!
//! `GET /api/leagues/{id}/matches` → [`MatchesView`]. Each Match is a
//! [`MatchCard`]: its `predictions` holds the Prediction count and, after
//! Reveal, everyone's Predictions (#6); #7 adds the Points of the caller's
//! Prediction. Never put another Member's Prediction in it before Reveal.
//!
//! Optional parts of a Prediction (#77; the Exact Score of #79, the MVP Pick
//! of #82) ride on it:
//! the caller's own in `my_<part>` and `my_<part>_result`, other Members' in
//! the revealed Prediction as `<part>` and `<part>_result`, built only in
//! [`predictions_view`]. A part a Match does not offer has a `null` result.
//! Other Members' parts stay hidden until the Match's Hard Lock, even after
//! the humans' early Reveal (ADR-0006: a human may change them until then).
//!
//! A Bot User is shown another view of the same Match (ADR-0003's
//! amendment): to it the Match is open until Hard Lock, and until then it is
//! shown no revealed Prediction, even after the humans' early Reveal. It can
//! still change its own pick, so it must not see anyone else's.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::api::leagues::require_member;
use crate::auth::session::CurrentUser;
use crate::domain::effective_match::SourcedMatch;
use crate::domain::exact_score;
use crate::domain::lock_reveal::Outcome;
use crate::domain::mvp_pick;
use crate::domain::rationale::Rationale;
use crate::domain::scoring::Verdict;
use crate::domain::{
    DataSourceKind, Event, LeagueId, MatchFormat, MatchId, MatchPlacement, MatchScore, MatchStatus,
    StageKind, StageOrdinal, TeamId, User, UserId,
};
use crate::error::ApiResult;
use crate::league_matches::{self, LeagueMatches};
use crate::state::AppState;
use crate::store::predictions::Prediction;

pub fn router() -> Router<AppState> {
    Router::new().route("/leagues/{id}/matches", get(list))
}

#[derive(Serialize)]
pub struct MatchesView {
    pub event: Event,
    /// In Event order. Stages without Matches are left out.
    pub stages: Vec<StageView>,
}

#[derive(Serialize)]
pub struct StageView {
    pub ordinal: StageOrdinal,
    pub kind: StageKind,
    pub name: String,
    /// Swiss: one group per record bucket (0-0, 1-0, 0-1, 2-0, ...).
    /// Playoffs: one group per round, from the earliest to the final.
    pub groups: Vec<GroupView>,
}

/// Which part of a Stage a group of Matches is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GroupKey {
    /// A Swiss record bucket: the record both teams bring into the Match.
    Record {
        wins: u8,
        losses: u8,
    },
    /// A Playoffs round: 0 is the final, 1 the semifinals, 2 the quarterfinals.
    PlayoffRound {
        rounds_before_final: u8,
    },
    Unplaced,
}

impl GroupKey {
    fn of(placement: MatchPlacement) -> GroupKey {
        match placement {
            MatchPlacement::Swiss { wins, losses, .. } => GroupKey::Record { wins, losses },
            MatchPlacement::Playoffs {
                rounds_before_final,
                ..
            } => GroupKey::PlayoffRound {
                rounds_before_final,
            },
            MatchPlacement::Unplaced => GroupKey::Unplaced,
        }
    }

    /// Display order: Swiss rounds in order (and within a round the better
    /// record first), Playoffs rounds towards the final, unplaced last.
    fn order(self) -> GroupOrder {
        match self {
            GroupKey::Record { wins, losses } => (0, wins + losses, losses),
            GroupKey::PlayoffRound {
                rounds_before_final,
            } => (1, u8::MAX - rounds_before_final, 0),
            GroupKey::Unplaced => (2, 0, 0),
        }
    }
}

/// Sort key of a group within its Stage.
type GroupOrder = (u8, u8, u8);

#[derive(Serialize)]
pub struct GroupView {
    #[serde(flatten)]
    pub key: GroupKey,
    pub matches: Vec<MatchCard>,
}

/// A team as every API area shows it.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct TeamView {
    pub id: TeamId,
    pub name: String,
}

#[derive(Serialize)]
pub struct LockView {
    /// When the Match Locks (or Locked): the countdown target. `null`
    /// without a Scheduled Start.
    pub locks_at: Option<DateTime<Utc>>,
    /// The stored Lock timestamp; `null` while open.
    pub locked_at: Option<DateTime<Utc>>,
    pub locked: bool,
    pub edit_window: bool,
    pub can_predict: bool,
    /// When the Match Hard Locks (or did): the end of the optional parts'
    /// window (ADR-0006); `null` without a Scheduled Start.
    pub hard_locks_at: Option<DateTime<Utc>>,
    /// The viewer may set, change or clear the Exact Score and the MVP Pick
    /// of their Prediction now: while they can predict, and for a human with
    /// a winner pick also after the humans' Lock until the Hard Lock.
    pub can_edit_parts: bool,
}

impl LockView {
    /// The Lock as a human Member lives it: an early Reveal Locks, and
    /// during the final edit window only its owner can predict.
    fn of_human(matches: &LeagueMatches, game: MatchId, outcome: &Outcome, viewer: UserId) -> Self {
        let window = matches.edit_windows.get(&game);
        let can_predict = !outcome.is_locked() && window.is_none_or(|(owner, _)| *owner == viewer);
        // ADR-0006: after the humans' Lock the parts of a counted Prediction
        // stay open until the Hard Lock.
        let late_parts = outcome.is_locked()
            && !outcome.is_hard_locked()
            && outcome.eligible.contains(&viewer)
            && matches.prediction_of(game, viewer).is_some();
        LockView {
            locks_at: outcome.lock_time,
            locked_at: outcome.stamps.locked_at,
            locked: outcome.is_locked(),
            can_predict,
            edit_window: !outcome.is_locked() && window.is_some(),
            hard_locks_at: outcome.hard_lock_time,
            can_edit_parts: can_predict || late_parts,
        }
    }

    /// The Lock as a Bot User lives it: the Hard Lock, and nothing else.
    fn of_bot(outcome: &Outcome) -> Self {
        LockView {
            locks_at: outcome.hard_lock_time,
            locked_at: outcome.stamps.hard_locked_at,
            locked: outcome.is_hard_locked(),
            can_predict: !outcome.is_hard_locked(),
            edit_window: false,
            hard_locks_at: outcome.hard_lock_time,
            can_edit_parts: !outcome.is_hard_locked(),
        }
    }
}

/// The Predictions of a Match as a Member may see them (#6, ADR-0003).
#[derive(Serialize)]
pub struct PredictionsView {
    /// How many Eligible Members have predicted (N of "N of M predicted").
    pub count: usize,
    /// How many Eligible Members there are (M).
    pub eligible: usize,
    /// When the Predictions were revealed; `null` before Reveal.
    pub revealed_at: Option<DateTime<Utc>>,
    /// The Eligible Members' Predictions, `null` before Reveal. Never filled
    /// earlier: this is the only place other Members' Predictions leave the
    /// server.
    pub revealed: Option<Vec<RevealedPrediction>>,
}

#[derive(Serialize)]
pub struct RevealedPrediction {
    pub user_id: UserId,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub team_id: TeamId,
    /// The Prediction of a Bot User.
    pub is_bot: bool,
    /// A Bot User's Prediction before Hard Lock: it may still change.
    pub preliminary: bool,
    /// #23: the Prediction's Rationale, if it has one. Shown only here, with
    /// the revealed Prediction, so it is hidden exactly as the pick is; while
    /// `parts_hidden`, without `p_score` and `mvp_form`.
    pub rationale: Option<Rationale>,
    /// ADR-0006: another Member's optional parts before Hard Lock. They may
    /// still change, so `score`, `mvp_*` and their results are `null` and the
    /// Rationale has no `p_score` / `mvp_form`. Never set on the viewer's own.
    pub parts_hidden: bool,
    /// #79: the Exact Score, as the Match's sides show it; `null` without one.
    pub score: Option<MatchScore>,
    /// How the Exact Score scored (`pending` until decided); `null` on a
    /// Match that offers none (a Bo1).
    pub score_result: Option<Verdict>,
    /// #82: the MVP Pick, an HLTV player id; `null` without one.
    pub mvp_player_id: Option<i64>,
    /// The picked player's nickname (known even after he left the lineup).
    pub mvp_nickname: Option<String>,
    /// How the MVP Pick scored; `null` while `parts_hidden`.
    pub mvp_result: Option<Verdict>,
}

/// A Prediction's Exact Score as `game`'s current sides show it.
fn score_of(game: &SourcedMatch, prediction: &Prediction) -> Option<MatchScore> {
    prediction
        .score
        .map(|score| exact_score::oriented(&game.data, prediction.team_id, score))
}

/// What `viewer` may see of the Predictions of a Match. A Bot User is shown
/// the revealed ones only from Hard Lock on (`blind` until then). Another
/// Member's optional parts are shown only from Hard Lock on (`parts_hidden`,
/// ADR-0006): a human may still change them after the early Reveal.
fn predictions_view(
    matches: &LeagueMatches,
    game: &SourcedMatch,
    outcome: &Outcome,
    viewer: &User,
    nicknames: &HashMap<i64, String>,
) -> PredictionsView {
    let made: Vec<_> = matches
        .predictions
        .iter()
        .filter(|p| p.match_id == game.data.id && outcome.eligible.contains(&p.user_id))
        .collect();
    let blind = viewer.is_bot && !outcome.is_hard_locked();
    let revealed = (outcome.is_revealed() && !blind).then(|| {
        made.iter()
            .filter_map(|p| {
                let member = matches.profiles.iter().find(|m| m.user_id == p.user_id)?;
                let judgement = matches.judge(game, p.user_id);
                let parts_hidden = p.user_id != viewer.id && !outcome.is_hard_locked();
                let mvp_player_id = p.mvp_player_id.filter(|_| !parts_hidden);
                Some(RevealedPrediction {
                    user_id: p.user_id,
                    nickname: member.nickname.clone(),
                    avatar_url: member.avatar_url.clone(),
                    team_id: p.team_id,
                    is_bot: member.is_bot,
                    preliminary: member.is_bot && !outcome.is_hard_locked(),
                    rationale: p.rationale.clone().map(|mut rationale| {
                        if parts_hidden {
                            rationale.p_score = None;
                            rationale.mvp_form = None;
                        }
                        rationale
                    }),
                    parts_hidden,
                    score: score_of(game, p).filter(|_| !parts_hidden),
                    score_result: judgement.score.filter(|_| !parts_hidden),
                    mvp_player_id,
                    mvp_nickname: mvp_player_id.and_then(|id| nicknames.get(&id).cloned()),
                    mvp_result: (!parts_hidden).then_some(judgement.mvp),
                })
            })
            .collect()
    });
    PredictionsView {
        count: made.len(),
        eligible: outcome.eligible.len(),
        revealed_at: outcome.stamps.revealed_at.filter(|_| !blind),
        revealed,
    }
}

/// One Match as a Member sees it.
#[derive(Serialize)]
pub struct MatchCard {
    pub id: MatchId,
    /// `null` while the team is still to be decided.
    pub team_a: Option<TeamView>,
    pub team_b: Option<TeamView>,
    /// #81: the announced lineups of the Match's current teams; `null` until
    /// known (and always for a Match HLTV does not know: local id, by hand).
    pub lineups: Option<MatchLineups>,
    /// Every player tied for the highest series Rating on a finished Match.
    pub mvp: Option<Vec<MatchMvp>>,
    pub format: MatchFormat,
    /// A Playoffs Match's slot within its round (its group's
    /// `rounds_before_final`): the winners of slots 2n and 2n+1 meet in slot
    /// n of the next round. `null` outside the Playoffs.
    pub bracket_slot: Option<u8>,
    pub scheduled_start: Option<DateTime<Utc>>,
    pub actual_start: Option<DateTime<Utc>>,
    pub status: MatchStatus,
    pub winner: Option<TeamId>,
    pub score: Option<MatchScore>,
    pub lock: LockView,
    /// The team the caller picked, if any.
    pub my_prediction: Option<TeamId>,
    /// #79: the caller's Exact Score, as the Match's sides show it.
    pub my_score: Option<MatchScore>,
    /// #82: my MVP Pick, an HLTV player id (kept even if he left the lineup).
    pub my_mvp_player_id: Option<i64>,
    pub my_mvp_nickname: Option<String>,
    /// `true` when my MVP Pick is no longer in the announced lineup: the pick
    /// stays, the card warns, and I can re-pick while the Match is open.
    pub my_mvp_left_lineup: bool,
    /// #6: "N of M predicted" and, once revealed, everyone's Predictions.
    pub predictions: PredictionsView,
    /// #7: how my winner pick scored: `pending` until the result is in, then
    /// `correct`, `wrong`, `missing` or `void`.
    pub my_result: Verdict,
    /// #79: how my Exact Score scored, the same way; `null` on a Match that
    /// offers none (a Bo1).
    pub my_score_result: Option<Verdict>,
    /// How my MVP Pick scored.
    pub my_mvp_result: Verdict,
    /// Every correct part's Point, times the Stage's Points multiplier.
    pub my_points: u32,
    /// Data freshness: where the data came from and when it was fetched.
    /// `null` for a Match a League Admin added by hand (#13).
    pub source: Option<DataSourceKind>,
    pub updated_at: DateTime<Utc>,
    /// #13: the fields a League Override sets on this Match
    /// (`scheduled_start`, `result`, `teams`), and whether it was added by hand.
    pub overridden: Vec<crate::domain::effective_match::Field>,
    pub added_by_hand: bool,
}

#[derive(Serialize)]
pub struct MatchMvp {
    pub id: i64,
    pub nickname: String,
    /// HLTV series Rating; `null` when set by a `result` Override (#84).
    pub rating: Option<f64>,
}

#[derive(Serialize)]
pub struct MatchLineups {
    pub team_a: Vec<crate::ports::LineupPlayer>,
    pub team_b: Vec<crate::ports::LineupPlayer>,
}

impl MatchLineups {
    /// The lineups of `game`'s current teams from the stored ones of the
    /// Match; `None` unless both teams have one. A teams Override that puts
    /// other teams on the Match leaves it without lineups.
    pub fn of(
        game: &crate::domain::Match,
        stored: Option<&HashMap<TeamId, Vec<crate::ports::LineupPlayer>>>,
    ) -> Option<MatchLineups> {
        let stored = stored?;
        Some(MatchLineups {
            team_a: stored.get(&game.team_a?)?.clone(),
            team_b: stored.get(&game.team_b?)?.clone(),
        })
    }

    /// The ids of the ten players an MVP Pick may name.
    pub fn player_ids(&self) -> Vec<i64> {
        self.team_a
            .iter()
            .chain(&self.team_b)
            .map(|p| p.id)
            .collect()
    }
}

async fn list(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<LeagueId>,
) -> ApiResult<Json<MatchesView>> {
    let (league, _) = require_member(&state, &user, id).await?;
    let mut tx = crate::db::begin_write(&state.db).await?;
    let matches = league_matches::evaluate_in(&mut tx, &league, state.clock.now()).await?;
    let lineups = crate::store::match_details::lineups_for_event(&mut tx, league.event_id).await?;
    let picked: Vec<i64> = matches
        .predictions
        .iter()
        .filter_map(|p| p.mvp_player_id)
        .chain(matches.view.matches.iter().filter_map(|m| m.mvp_override))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let nicknames = crate::store::match_details::nicknames(&mut tx, &picked).await?;
    tx.commit().await?;
    Ok(Json(view_for(&matches, &user, &lineups, &nicknames)))
}

/// Builds the Matches view of `viewer`: a human Member's, or a Bot User's.
pub fn view_for(
    matches: &LeagueMatches,
    viewer: &User,
    lineups: &crate::store::match_details::EventLineups,
    nicknames: &HashMap<i64, String>,
) -> MatchesView {
    let view = &matches.view;
    let team = |id: Option<TeamId>| {
        id.map(|id| TeamView {
            id,
            name: view
                .team(id)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| id.to_string()),
        })
    };

    let mut stages = Vec::new();
    for stage in &view.stages {
        let mut groups: BTreeMap<(GroupOrder, GroupKey), Vec<MatchCard>> = BTreeMap::new();
        let mut in_stage: Vec<_> = view
            .matches
            .iter()
            .filter(|m| m.data.stage == stage.ordinal)
            .collect();
        in_stage.sort_by_key(|m| (slot_of(m.data.placement), m.data.scheduled_start, m.data.id));
        for m in in_stage {
            let game = &m.data;
            let key = GroupKey::of(game.placement);
            let added = matches.overrides.is_added(game.id);
            let outcome = matches.outcome(game.id).cloned().unwrap_or_default();
            let judgement = matches.judge(m, viewer.id);
            let mine = matches.prediction_of(game.id, viewer.id);
            let lineup = MatchLineups::of(game, lineups.get(&game.id));
            let stats = matches.player_stats(game.id);
            let mvp = if game.status == MatchStatus::Finished && !game.is_void() {
                if let Some(id) = m.mvp_override {
                    Some(vec![MatchMvp {
                        id,
                        nickname: nicknames
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| id.to_string()),
                        rating: None,
                    }])
                } else {
                    mvp_pick::top_rating(stats).map(|rating| {
                        stats
                            .iter()
                            .filter(|p| p.maps_played > 0 && p.rating == rating)
                            .map(|p| MatchMvp {
                                id: p.id,
                                nickname: p.nickname.clone(),
                                rating: Some(rating),
                            })
                            .collect()
                    })
                }
            } else {
                None
            };
            let my_mvp = mine.and_then(|p| p.mvp_player_id);
            let my_mvp_left_lineup = my_mvp.is_some_and(|player| {
                mvp_pick::left_lineup(
                    lineup.as_ref().map(MatchLineups::player_ids).as_deref(),
                    player,
                )
            });
            groups
                .entry((key.order(), key))
                .or_default()
                .push(MatchCard {
                    id: game.id,
                    team_a: team(game.team_a),
                    team_b: team(game.team_b),
                    lineups: lineup,
                    mvp,
                    format: game.format,
                    bracket_slot: match game.placement {
                        MatchPlacement::Playoffs { slot, .. } => Some(slot),
                        _ => None,
                    },
                    scheduled_start: game.scheduled_start,
                    actual_start: game.actual_start,
                    status: game.status,
                    winner: game.winner,
                    score: game.score,
                    lock: if viewer.is_bot {
                        LockView::of_bot(&outcome)
                    } else {
                        LockView::of_human(matches, game.id, &outcome, viewer.id)
                    },
                    my_prediction: mine.map(|p| p.team_id),
                    my_score: mine.and_then(|p| score_of(m, p)),
                    my_mvp_player_id: my_mvp,
                    my_mvp_nickname: my_mvp.and_then(|id| nicknames.get(&id).cloned()),
                    my_mvp_left_lineup,
                    predictions: predictions_view(matches, m, &outcome, viewer, nicknames),
                    my_result: judgement.winner,
                    my_score_result: judgement.score,
                    my_mvp_result: judgement.mvp,
                    my_points: judgement.points() * matches.points_for(game.stage),
                    source: (!added).then_some(m.source),
                    updated_at: m.updated_at,
                    overridden: matches.overrides.of(game.id).fields(),
                    added_by_hand: added,
                });
        }
        if groups.is_empty() {
            continue;
        }
        stages.push(StageView {
            ordinal: stage.ordinal,
            kind: stage.kind,
            name: stage.name.clone(),
            groups: groups
                .into_iter()
                .map(|((_, key), matches)| GroupView { key, matches })
                .collect(),
        });
    }

    MatchesView {
        event: view.event.clone(),
        stages,
    }
}

/// A Playoffs Match sorts by its bracket slot; others by time.
fn slot_of(placement: MatchPlacement) -> u8 {
    match placement {
        MatchPlacement::Playoffs { slot, .. } => slot,
        _ => 0,
    }
}
