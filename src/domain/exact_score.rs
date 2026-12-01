//! Exact Score (pure, #79): the optional series map score of a Prediction.
//!
//! One module per optional part of a Prediction: it says when the part may be
//! made ([`validate`]) and how it scores ([`judge`]). `domain::scoring`
//! combines the parts into one [`Judgement`](super::scoring::Judgement).
//!
//! An Exact Score is always in favour of the picked team (a Bo3 offers 2-0
//! and 2-1, a Bo5 3-0, 3-1 and 3-2; a Bo1 none), so a wrong winner pick makes
//! it wrong too. It is stored in the Match's team order, but read through
//! [`oriented`]: the larger number belongs to the picked team, whichever side
//! a later teams Override puts it on.

use chrono::{DateTime, Duration, Utc};

use super::scoring::{Pick, Verdict};
use super::{Match, MatchFormat, MatchScore, MatchStatus, TeamId};

/// How long a Finished Match without a map score keeps its Exact Scores
/// pending; after that they are Void.
pub fn result_wait() -> Duration {
    Duration::hours(24)
}

/// Why an Exact Score cannot be part of a Prediction. Each is a 422 code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreError {
    /// The Match is a Bo1: it offers no Exact Score.
    NotAvailable,
    /// Not a possible final score of the format, or not in the picked
    /// team's favour.
    Invalid,
}

impl ScoreError {
    pub fn code(self) -> &'static str {
        match self {
            ScoreError::NotAvailable => "score_not_available",
            ScoreError::Invalid => "score_invalid",
        }
    }
}

/// Maps a team must win to take the series, for a format that offers an
/// Exact Score (`None` for a Bo1).
pub fn maps_to_win(format: MatchFormat) -> Option<u8> {
    match format {
        MatchFormat::Bo1 => None,
        MatchFormat::Bo3 => Some(2),
        MatchFormat::Bo5 => Some(3),
    }
}

/// Whether `score` can end a series of `format`, whichever side won.
pub fn is_possible(format: MatchFormat, score: MatchScore) -> bool {
    let (won, lost) = winner_first(score);
    maps_to_win(format).is_some_and(|needed| won == needed && lost < needed)
}

/// Checks an Exact Score for a Prediction of `team` on `game`: the format
/// must offer one and the score must be a final score won by `team`.
pub fn validate(game: &Match, team: TeamId, score: MatchScore) -> Result<(), ScoreError> {
    if maps_to_win(game.format).is_none() {
        return Err(ScoreError::NotAvailable);
    }
    let favours_team = if Some(team) == game.team_a {
        score.team_a > score.team_b
    } else if Some(team) == game.team_b {
        score.team_b > score.team_a
    } else {
        false
    };
    if favours_team && is_possible(game.format, score) {
        Ok(())
    } else {
        Err(ScoreError::Invalid)
    }
}

/// `score` as `game`'s current sides show it with `team` winning: the larger
/// number on `team`'s side.
pub fn oriented(game: &Match, team: TeamId, score: MatchScore) -> MatchScore {
    let (won, lost) = winner_first(score);
    if Some(team) == game.team_b {
        MatchScore {
            team_a: lost,
            team_b: won,
        }
    } else {
        MatchScore {
            team_a: won,
            team_b: lost,
        }
    }
}

/// How `pick`'s Exact Score scores on `game` at `now`; `None` when the Match
/// offers none (a Bo1). `finished_at` is when the Match was first seen
/// Finished, which starts the [`result_wait`] for a missing map score.
///
/// - A Void Match: `Void`. Not decided yet: `Pending`.
/// - No Exact Score (or no Prediction): `Missing`.
/// - A score the current format cannot end on (the format changed after the
///   pick): `Void`.
/// - A wrong winner pick: `Wrong` (the score was in that team's favour).
/// - Else against the Match's map score: `Correct` or `Wrong`; without one,
///   `Pending`, and `Void` from `finished_at` + [`result_wait`].
pub fn judge(
    game: &Match,
    finished_at: Option<DateTime<Utc>>,
    pick: Option<&Pick>,
    now: DateTime<Utc>,
) -> Option<Verdict> {
    maps_to_win(game.format)?;
    if game.is_void() {
        return Some(Verdict::Void);
    }
    let (MatchStatus::Finished, Some(winner)) = (game.status, game.winner) else {
        return Some(Verdict::Pending);
    };
    let Some((team, score)) = pick.and_then(|p| Some((p.team, p.score?))) else {
        return Some(Verdict::Missing);
    };
    if !is_possible(game.format, score) {
        return Some(Verdict::Void);
    }
    if team != winner {
        return Some(Verdict::Wrong);
    }
    // The Match's map score counts only if it is a final score won by the
    // winner (a Data Source may report a partial or contradictory one).
    let actual = game
        .score
        .filter(|&actual| validate(game, winner, actual).is_ok());
    Some(match actual {
        Some(actual) if winner_first(actual) == winner_first(score) => Verdict::Correct,
        Some(_) => Verdict::Wrong,
        None if finished_at.is_some_and(|at| now >= at + result_wait()) => Verdict::Void,
        None => Verdict::Pending,
    })
}

/// `(maps of the side that won more, maps of the other)`.
fn winner_first(score: MatchScore) -> (u8, u8) {
    (
        score.team_a.max(score.team_b),
        score.team_a.min(score.team_b),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MatchId, MatchPlacement, StageOrdinal};

    const A: TeamId = TeamId(10);
    const B: TeamId = TeamId(20);

    fn score(a: u8, b: u8) -> MatchScore {
        MatchScore {
            team_a: a,
            team_b: b,
        }
    }

    fn game(format: MatchFormat) -> Match {
        Match {
            id: MatchId(1),
            stage: StageOrdinal(1),
            placement: MatchPlacement::Unplaced,
            team_a: Some(A),
            team_b: Some(B),
            format,
            scheduled_start: None,
            actual_start: None,
            status: MatchStatus::Upcoming,
            winner: None,
            score: None,
        }
    }

    fn finished(format: MatchFormat, winner: TeamId, actual: Option<MatchScore>) -> Match {
        Match {
            status: MatchStatus::Finished,
            winner: Some(winner),
            score: actual,
            ..game(format)
        }
    }

    fn pick(team: TeamId, s: Option<MatchScore>) -> Pick {
        Pick {
            team,
            score: s,
            mvp_player_id: None,
        }
    }

    fn at(hours: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + Duration::hours(hours)
    }

    #[test]
    fn a_bo3_offers_2_0_and_2_1_for_the_picked_team_only() {
        let g = game(MatchFormat::Bo3);
        assert_eq!(validate(&g, A, score(2, 0)), Ok(()));
        assert_eq!(validate(&g, A, score(2, 1)), Ok(()));
        assert_eq!(validate(&g, B, score(0, 2)), Ok(()));
        assert_eq!(validate(&g, B, score(1, 2)), Ok(()));
        // Contradicting the winner pick.
        assert_eq!(validate(&g, A, score(0, 2)), Err(ScoreError::Invalid));
        assert_eq!(validate(&g, B, score(2, 1)), Err(ScoreError::Invalid));
        // Impossible for a Bo3.
        for s in [
            score(3, 0),
            score(2, 2),
            score(1, 0),
            score(0, 0),
            score(3, 2),
        ] {
            assert_eq!(validate(&g, A, s), Err(ScoreError::Invalid), "{s:?}");
        }
    }

    #[test]
    fn a_bo5_offers_3_0_3_1_and_3_2() {
        let g = game(MatchFormat::Bo5);
        for s in [score(3, 0), score(3, 1), score(3, 2)] {
            assert_eq!(validate(&g, A, s), Ok(()));
        }
        for s in [score(2, 0), score(2, 1), score(3, 3), score(4, 1)] {
            assert_eq!(validate(&g, A, s), Err(ScoreError::Invalid), "{s:?}");
        }
    }

    #[test]
    fn a_bo1_offers_no_exact_score() {
        let g = game(MatchFormat::Bo1);
        assert_eq!(validate(&g, A, score(1, 0)), Err(ScoreError::NotAvailable));
        let done = finished(MatchFormat::Bo1, A, Some(score(1, 0)));
        assert_eq!(judge(&done, Some(at(0)), Some(&pick(A, None)), at(1)), None);
    }

    #[test]
    fn a_team_outside_the_match_is_invalid() {
        let g = game(MatchFormat::Bo3);
        assert_eq!(
            validate(&g, TeamId(99), score(2, 0)),
            Err(ScoreError::Invalid)
        );
    }

    #[test]
    fn the_score_is_read_with_the_larger_number_on_the_picked_teams_side() {
        let g = game(MatchFormat::Bo3);
        assert_eq!(oriented(&g, A, score(2, 1)), score(2, 1));
        assert_eq!(oriented(&g, B, score(1, 2)), score(1, 2));
        // Stored before a teams Override swapped the sides.
        assert_eq!(oriented(&g, B, score(2, 1)), score(1, 2));
    }

    #[test]
    fn each_verdict() {
        let bo3 = MatchFormat::Bo3;
        let done = finished(bo3, A, Some(score(2, 1)));
        let p = |s| Some(pick(A, Some(s)));
        let j = |g: &Match, pk: Option<Pick>| judge(g, Some(at(0)), pk.as_ref(), at(1));
        assert_eq!(j(&done, p(score(2, 1))), Some(Verdict::Correct));
        assert_eq!(j(&done, p(score(2, 0))), Some(Verdict::Wrong));
        // Wrong winner: wrong whatever the score.
        assert_eq!(
            j(&done, Some(pick(B, Some(score(1, 2))))),
            Some(Verdict::Wrong)
        );
        assert_eq!(j(&done, Some(pick(A, None))), Some(Verdict::Missing));
        assert_eq!(j(&done, None), Some(Verdict::Missing));
        // Not decided yet.
        assert_eq!(j(&game(bo3), p(score(2, 1))), Some(Verdict::Pending));
        // Void Match.
        let cancelled = Match {
            status: MatchStatus::Cancelled,
            ..game(bo3)
        };
        assert_eq!(j(&cancelled, p(score(2, 1))), Some(Verdict::Void));
        let no_winner = Match {
            status: MatchStatus::Finished,
            ..game(bo3)
        };
        assert_eq!(j(&no_winner, p(score(2, 1))), Some(Verdict::Void));
    }

    #[test]
    fn a_finished_match_without_a_score_is_pending_then_void_after_24_hours() {
        let done = finished(MatchFormat::Bo3, A, None);
        let p = pick(A, Some(score(2, 0)));
        assert_eq!(
            judge(&done, Some(at(0)), Some(&p), at(23)),
            Some(Verdict::Pending)
        );
        assert_eq!(
            judge(&done, Some(at(0)), Some(&p), at(24)),
            Some(Verdict::Void)
        );
        // Not knowing when it finished: wait.
        assert_eq!(
            judge(&done, None, Some(&p), at(100)),
            Some(Verdict::Pending)
        );
        // A partial or contradictory score is no score.
        let partial = finished(MatchFormat::Bo3, A, Some(score(1, 0)));
        assert_eq!(
            judge(&partial, Some(at(0)), Some(&p), at(1)),
            Some(Verdict::Pending)
        );
    }

    #[test]
    fn a_score_the_format_no_longer_allows_is_void() {
        // Picked 2-0 in a Bo3; the Match turned out to be a Bo5.
        let done = finished(MatchFormat::Bo5, A, Some(score(3, 0)));
        assert_eq!(
            judge(&done, Some(at(0)), Some(&pick(A, Some(score(2, 0)))), at(1)),
            Some(Verdict::Void)
        );
    }

    #[test]
    fn the_score_is_judged_from_the_winners_side() {
        let done = finished(MatchFormat::Bo3, B, Some(score(1, 2)));
        // Stored as 2-1 before the sides were swapped.
        let p = pick(B, Some(score(2, 1)));
        assert_eq!(
            judge(&done, Some(at(0)), Some(&p), at(1)),
            Some(Verdict::Correct)
        );
    }
}
