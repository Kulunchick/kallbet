//! Scoring (pure): Match Points, Playoff Points, % correct, shared-place ranking.
//!
//! Points are never stored: the Leaderboard is computed on read from the
//! League's effective Match view and its Predictions, so a new result, or an
//! Override (#13), is reflected the next time anyone looks.
//!
//! A Prediction has parts (#77): the winner pick, and optional parts that each
//! have their own module with `validate` and `judge` (`exact_score`, `mvp_pick`).
//! [`judge_prediction`] gives one [`Verdict`] per part. A correct winner pick
//! is worth the Stage's Points; a correct Exact Score and a correct MVP Pick
//! are worth the League's Exact Score Points and MVP Pick Points, which the
//! Stage's Points do not multiply (ADR-0007). See [`PointValues`].

use chrono::{DateTime, Utc};

use super::exact_score;
use super::mvp_pick;
use super::{Match, MatchId, MatchScore, MatchStatus, TeamId, UserId};

/// What one Member's (possible) Prediction is worth on one Match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The picked team won: 1 Point.
    Correct,
    /// The other team won: 0 Points.
    Wrong,
    /// A decided Match without a Prediction: 0 Points.
    Missing,
    /// A Void Match counts for nothing, whatever was predicted.
    Void,
    /// No result yet.
    Pending,
}

impl Verdict {
    pub fn points(self) -> u32 {
        u32::from(self == Verdict::Correct)
    }
}

/// A Prediction as scoring sees it: the winner pick and its optional parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick {
    pub team: TeamId,
    /// The Exact Score, in the Match's team order as stored.
    pub score: Option<MatchScore>,
    pub mvp_player_id: Option<i64>,
}

/// The verdict on each part of one Member's (possible) Prediction on one
/// Match. An optional part is `None` when the Match does not offer it (an
/// Exact Score on a Bo1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judgement {
    pub winner: Verdict,
    pub score: Option<Verdict>,
    /// The MVP Pick.
    pub mvp: Verdict,
}

impl Judgement {
    /// The Points these verdicts earn: each correct part is worth its value in
    /// `values`.
    pub fn points(&self, values: PointValues) -> u32 {
        self.winner.points() * values.winner
            + self.score.map_or(0, Verdict::points) * values.exact_score
            + self.mvp.points() * values.mvp
    }
}

/// What each correct part of a Prediction is worth on one Match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointValues {
    /// The Stage's Points (`league_stage_points`, default 1).
    pub winner: u32,
    /// The League's Exact Score Points (default 1), not multiplied by the
    /// Stage's Points.
    pub exact_score: u32,
    /// The League's MVP Pick Points (default 1), not multiplied by the
    /// Stage's Points.
    pub mvp: u32,
}

impl Default for PointValues {
    /// One Point per correct part: a League's values before any setting.
    fn default() -> Self {
        PointValues {
            winner: 1,
            exact_score: 1,
            mvp: 1,
        }
    }
}

/// Judges every part of `pick` on `game` at `now`. `finished_at` is when the
/// Match was first seen Finished (an optional part may wait for data after
/// that). `mvp_override` is the League's `result` Override Match MVP, if set.
pub fn judge_prediction(
    game: &Match,
    finished_at: Option<DateTime<Utc>>,
    stats: &[mvp_pick::PlayerStats],
    mvp_override: Option<i64>,
    pick: Option<&Pick>,
    now: DateTime<Utc>,
) -> Judgement {
    Judgement {
        winner: judge(game, pick.map(|p| p.team)),
        score: exact_score::judge(game, finished_at, pick, now),
        mvp: mvp_pick::judge(
            game,
            finished_at,
            stats,
            mvp_override,
            pick.and_then(|p| p.mvp_player_id),
            now,
        ),
    }
}

/// Judges the winner pick `pick` against `game`'s result.
pub fn judge(game: &Match, pick: Option<TeamId>) -> Verdict {
    if game.is_void() {
        return Verdict::Void;
    }
    match (game.status, game.winner) {
        (MatchStatus::Finished, Some(winner)) => match pick {
            Some(team) if team == winner => Verdict::Correct,
            Some(_) => Verdict::Wrong,
            None => Verdict::Missing,
        },
        _ => Verdict::Pending,
    }
}

/// A Match to score, and whether it belongs to the Playoffs.
#[derive(Debug, Clone, Copy)]
pub struct ScoredMatch<'a> {
    pub game: &'a Match,
    /// When the Match was first seen Finished (`SourcedMatch::finished_at`).
    pub finished_at: Option<DateTime<Utc>>,
    pub stats: &'a [mvp_pick::PlayerStats],
    /// Match MVP set by a `result` Override in this League (#84).
    pub mvp_override: Option<i64>,
    pub playoffs: bool,
    /// What each correct part is worth on this Match.
    pub points: PointValues,
}

/// One Member's row of the Leaderboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardRow {
    /// 1-based; Members with equal Points share a place and the next place is
    /// skipped (1, 1, 3).
    pub place: u32,
    pub user_id: UserId,
    pub points: u32,
    /// The part of `points` earned on Playoffs Matches.
    pub playoff_points: u32,
    /// Correct winner picks.
    pub correct: u32,
    /// Winner picks on decided, non-Void Matches that were wrong.
    pub wrong: u32,
    /// Correct Exact Scores.
    pub exact_scores: u32,
    /// Correct MVP Picks.
    pub mvps: u32,
}

impl LeaderboardRow {
    /// Correct winner picks as a whole percentage of the winner picks made on
    /// decided, non-Void Matches (optional parts do not count). `None` before
    /// there is any.
    pub fn percent_correct(&self) -> Option<u32> {
        let made = self.correct + self.wrong;
        (made > 0).then(|| (self.correct * 100 + made / 2) / made)
    }
}

/// Ranks `members` by Points over `games` at `now`. `pick_of(user, match)`
/// is the Member's Prediction, if any. Pass a subset of `games` (e.g. one
/// match day) to get the Points gained over it. Rows come ordered by place,
/// then by user id.
pub fn leaderboard(
    members: &[UserId],
    games: &[ScoredMatch],
    now: DateTime<Utc>,
    pick_of: impl Fn(UserId, MatchId) -> Option<Pick>,
) -> Vec<LeaderboardRow> {
    let mut rows: Vec<LeaderboardRow> = members
        .iter()
        .map(|&user_id| {
            let mut row = LeaderboardRow {
                place: 0,
                user_id,
                points: 0,
                playoff_points: 0,
                correct: 0,
                wrong: 0,
                exact_scores: 0,
                mvps: 0,
            };
            for scored in games {
                let pick = pick_of(user_id, scored.game.id);
                let judgement = judge_prediction(
                    scored.game,
                    scored.finished_at,
                    scored.stats,
                    scored.mvp_override,
                    pick.as_ref(),
                    now,
                );
                let points = judgement.points(scored.points);
                row.points += points;
                if scored.playoffs {
                    row.playoff_points += points;
                }
                match judgement.winner {
                    Verdict::Correct => row.correct += 1,
                    Verdict::Wrong => row.wrong += 1,
                    _ => {}
                }
                if judgement.score == Some(Verdict::Correct) {
                    row.exact_scores += 1;
                }
                row.mvps += judgement.mvp.points();
            }
            row
        })
        .collect();
    rows.sort_by_key(|r| (std::cmp::Reverse(r.points), r.user_id));
    let mut place = 0;
    for i in 0..rows.len() {
        if i == 0 || rows[i].points != rows[i - 1].points {
            place = i as u32 + 1;
        }
        rows[i].place = place;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::MatchPlacement;
    use crate::domain::{MatchFormat, StageOrdinal};

    fn game(status: MatchStatus, winner: Option<i64>) -> Match {
        Match {
            id: MatchId(1),
            stage: StageOrdinal(1),
            placement: MatchPlacement::Unplaced,
            team_a: Some(TeamId(10)),
            team_b: Some(TeamId(20)),
            format: MatchFormat::Bo3,
            scheduled_start: None,
            actual_start: None,
            status,
            winner: winner.map(TeamId),
            score: None,
        }
    }

    #[test]
    fn the_winning_pick_is_correct_and_earns_a_point() {
        let v = judge(&game(MatchStatus::Finished, Some(10)), Some(TeamId(10)));
        assert_eq!(v, Verdict::Correct);
        assert_eq!(v.points(), 1);
    }

    #[test]
    fn the_losing_pick_is_wrong_and_earns_nothing() {
        let v = judge(&game(MatchStatus::Finished, Some(10)), Some(TeamId(20)));
        assert_eq!(v, Verdict::Wrong);
        assert_eq!(v.points(), 0);
    }

    #[test]
    fn no_prediction_on_a_decided_match_is_missing() {
        let v = judge(&game(MatchStatus::Finished, Some(10)), None);
        assert_eq!(v, Verdict::Missing);
        assert_eq!(v.points(), 0);
    }

    #[test]
    fn void_matches_count_for_nothing_whatever_was_predicted() {
        let cancelled = game(MatchStatus::Cancelled, None);
        let no_winner = game(MatchStatus::Finished, None);
        for g in [&cancelled, &no_winner] {
            assert_eq!(judge(g, Some(TeamId(10))), Verdict::Void);
            assert_eq!(judge(g, None), Verdict::Void);
        }
    }

    #[test]
    fn a_match_without_a_result_is_pending() {
        assert_eq!(
            judge(&game(MatchStatus::Live, None), Some(TeamId(10))),
            Verdict::Pending
        );
        assert_eq!(
            judge(&game(MatchStatus::Upcoming, None), None),
            Verdict::Pending
        );
    }

    fn decided(id: i64, winner: i64) -> Match {
        Match {
            id: MatchId(id),
            ..game(MatchStatus::Finished, Some(winner))
        }
    }

    /// `picks`: (user, match, team).
    fn board(
        members: &[i64],
        games: &[(Match, bool)],
        picks: &[(i64, i64, i64)],
    ) -> Vec<LeaderboardRow> {
        let members: Vec<UserId> = members.iter().map(|&u| UserId(u)).collect();
        let games: Vec<ScoredMatch> = games
            .iter()
            .map(|(game, playoffs)| ScoredMatch {
                game,
                finished_at: None,
                stats: &[],
                mvp_override: None,
                playoffs: *playoffs,
                points: PointValues::default(),
            })
            .collect();
        leaderboard(&members, &games, DateTime::UNIX_EPOCH, |user, game| {
            picks
                .iter()
                .find(|&&(u, g, _)| UserId(u) == user && MatchId(g) == game)
                .map(|&(_, _, t)| Pick {
                    team: TeamId(t),
                    score: None,
                    mvp_player_id: None,
                })
        })
    }

    fn places(board: &[LeaderboardRow]) -> Vec<(i64, u32, u32)> {
        board
            .iter()
            .map(|s| (s.user_id.0, s.place, s.points))
            .collect()
    }

    #[test]
    fn equal_points_share_a_place_and_the_next_place_is_skipped() {
        let games = [(decided(1, 10), false), (decided(2, 10), false)];
        // users 1 and 2 get 2 points, user 3 gets 1, user 4 gets 1... but 5 gets 0
        let picks = [
            (1, 1, 10),
            (1, 2, 10),
            (2, 1, 10),
            (2, 2, 10),
            (3, 1, 10),
            (4, 2, 10),
        ];
        let b = board(&[5, 4, 3, 2, 1], &games, &picks);
        assert_eq!(
            places(&b),
            [(1, 1, 2), (2, 1, 2), (3, 3, 1), (4, 3, 1), (5, 5, 0)]
        );
    }

    #[test]
    fn playoff_points_count_only_playoffs_matches_but_also_add_to_points() {
        let games = [(decided(1, 10), false), (decided(2, 10), true)];
        let b = board(&[1], &games, &[(1, 1, 10), (1, 2, 10)]);
        assert_eq!((b[0].points, b[0].playoff_points), (2, 1));
    }

    #[test]
    fn a_member_without_predictions_scores_zero() {
        let b = board(&[1], &[(decided(1, 10), false)], &[]);
        assert_eq!((b[0].points, b[0].correct, b[0].wrong), (0, 0, 0));
        assert_eq!(b[0].percent_correct(), None);
    }

    #[test]
    fn percent_correct_excludes_void_pending_and_missing() {
        let games = [
            (decided(1, 10), false),
            (decided(2, 10), false),
            (decided(3, 10), false),
            (
                Match {
                    id: MatchId(4),
                    ..game(MatchStatus::Cancelled, None)
                },
                false,
            ),
            (
                Match {
                    id: MatchId(5),
                    ..game(MatchStatus::Live, None)
                },
                false,
            ),
            (decided(6, 10), false),
        ];
        // right, right, wrong, void, pending, missing: 2 of 3 predictions.
        let picks = [(1, 1, 10), (1, 2, 10), (1, 3, 20), (1, 4, 10), (1, 5, 10)];
        let b = board(&[1], &games, &picks);
        assert_eq!((b[0].correct, b[0].wrong), (2, 1));
        assert_eq!(b[0].percent_correct(), Some(67));
    }

    #[test]
    fn bonus_points_are_the_leagues_values_not_multiplied_by_the_stage_and_count_in_playoffs() {
        let won_2_1 = |id| Match {
            id: MatchId(id),
            score: Some(MatchScore {
                team_a: 2,
                team_b: 1,
            }),
            ..game(MatchStatus::Finished, Some(10))
        };
        let (group, playoff) = (won_2_1(1), won_2_1(2));
        let values = |winner| PointValues {
            winner,
            exact_score: 3,
            mvp: 0,
        };
        let games = [
            ScoredMatch {
                game: &group,
                finished_at: None,
                stats: &[],
                mvp_override: None,
                playoffs: false,
                points: values(1),
            },
            ScoredMatch {
                game: &playoff,
                finished_at: None,
                stats: &[],
                mvp_override: None,
                playoffs: true,
                points: values(2),
            },
        ];
        let exact = Pick {
            team: TeamId(10),
            score: Some(MatchScore {
                team_a: 2,
                team_b: 1,
            }),
            mvp_player_id: None,
        };
        let b = leaderboard(&[UserId(1)], &games, DateTime::UNIX_EPOCH, |_, _| {
            Some(exact)
        });
        // (1 + 3) + (2 + 3): the Stage's 2 multiplies only the winner pick.
        assert_eq!((b[0].points, b[0].playoff_points), (9, 5));
        assert_eq!((b[0].correct, b[0].exact_scores), (2, 2));
        // % correct is about winner picks only.
        assert_eq!(b[0].percent_correct(), Some(100));
    }

    #[test]
    fn each_correct_part_earns_its_own_value() {
        let judgement = Judgement {
            winner: Verdict::Correct,
            score: Some(Verdict::Correct),
            mvp: Verdict::Correct,
        };
        let values = PointValues {
            winner: 2,
            exact_score: 1,
            mvp: 1,
        };
        assert_eq!(judgement.points(values), 4);
        let wrong_score = Judgement {
            score: Some(Verdict::Wrong),
            ..judgement
        };
        assert_eq!(wrong_score.points(values), 3);
        assert_eq!(judgement.points(PointValues { mvp: 0, ..values }), 3);
    }
}
