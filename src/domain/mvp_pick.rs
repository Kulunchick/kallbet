//! MVP Pick (pure): the optional choice of the Match MVP in a Prediction.
//!
//! Like `exact_score`, one module per optional part: it says when the part
//! may be made ([`validate`]) and how it scores ([`judge`]). The pick is one
//! of the ten players of the Match's announced lineups, from either team,
//! whichever team the Member picked to win. It is kept when the player later
//! leaves the lineup ([`left_lineup`] raises the card's warning); only a new
//! write replaces it.

use chrono::{DateTime, Duration, Utc};

use super::scoring::Verdict;
use super::{Match, MatchStatus};

pub const STATS_WINDOW: Duration = Duration::hours(24);

#[derive(Debug)]
pub struct PlayerStats {
    pub id: i64,
    pub nickname: String,
    pub rating: f64,
    pub maps_played: i64,
}

/// Ratings come directly from HLTV's displayed series totals.
pub fn top_rating(stats: &[PlayerStats]) -> Option<f64> {
    stats
        .iter()
        .filter(|p| p.maps_played > 0)
        .map(|p| p.rating)
        .reduce(f64::max)
}

/// Why an MVP Pick cannot be part of a Prediction. Each is a 422 code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MvpError {
    /// The Match has no announced lineups for its current teams (not yet
    /// announced, or a Match HLTV does not know: local id, added by hand).
    LineupsNotAvailable,
    /// The player is not one of the Match's lineup players.
    PlayerNotInMatch,
}

impl MvpError {
    pub fn code(self) -> &'static str {
        match self {
            MvpError::LineupsNotAvailable => "lineups_not_available",
            MvpError::PlayerNotInMatch => "player_not_in_match",
        }
    }
}

/// Checks an MVP Pick of `player` (an HLTV player id) against the ids of the
/// Match's current lineup players, `None` while they are unknown.
pub fn validate(lineup: Option<&[i64]>, player: i64) -> Result<(), MvpError> {
    match lineup {
        None => Err(MvpError::LineupsNotAvailable),
        Some(ids) if ids.contains(&player) => Ok(()),
        Some(_) => Err(MvpError::PlayerNotInMatch),
    }
}

/// Whether a stored MVP Pick `player` is no longer in the Match's lineup
/// (changed since the pick, or no lineup for the current teams any more).
pub fn left_lineup(lineup: Option<&[i64]>, player: i64) -> bool {
    !lineup.is_some_and(|ids| ids.contains(&player))
}

/// Judge an MVP Pick against a League's `result` Override MVP (when set),
/// otherwise HLTV's series totals.
pub fn judge(
    game: &Match,
    finished_at: Option<DateTime<Utc>>,
    stats: &[PlayerStats],
    mvp_override: Option<i64>,
    picked: Option<i64>,
    now: DateTime<Utc>,
) -> Verdict {
    if game.is_void() {
        return Verdict::Void;
    }
    if game.status != MatchStatus::Finished {
        return Verdict::Pending;
    }
    let Some(picked) = picked else {
        return Verdict::Missing;
    };
    if let Some(mvp) = mvp_override {
        return if picked == mvp {
            Verdict::Correct
        } else {
            Verdict::Wrong
        };
    }
    match top_rating(stats) {
        Some(best) => match stats.iter().find(|p| p.id == picked && p.maps_played > 0) {
            Some(player) if player.rating == best => Verdict::Correct,
            Some(_) => Verdict::Wrong,
            None => Verdict::Void,
        },
        None if finished_at.is_some_and(|at| now >= at + STATS_WINDOW) => Verdict::Void,
        None => Verdict::Pending,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MatchFormat, MatchId, MatchPlacement, MatchStatus, StageOrdinal, TeamId};

    fn game(status: MatchStatus, winner: Option<TeamId>) -> Match {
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
            winner,
            score: None,
        }
    }

    #[test]
    fn a_player_of_either_lineup_is_allowed() {
        let ids = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        assert_eq!(validate(Some(&ids), 1), Ok(()));
        assert_eq!(validate(Some(&ids), 10), Ok(()));
    }

    #[test]
    fn someone_else_is_not_in_the_match() {
        assert_eq!(validate(Some(&[1, 2]), 99), Err(MvpError::PlayerNotInMatch));
        assert_eq!(MvpError::PlayerNotInMatch.code(), "player_not_in_match");
    }

    #[test]
    fn without_lineups_nobody_can_be_picked() {
        assert_eq!(validate(None, 1), Err(MvpError::LineupsNotAvailable));
        assert_eq!(
            MvpError::LineupsNotAvailable.code(),
            "lineups_not_available"
        );
    }

    #[test]
    fn a_pick_left_the_lineup_when_the_player_is_gone_or_the_lineup_unknown() {
        assert!(!left_lineup(Some(&[1, 2]), 2));
        assert!(left_lineup(Some(&[1, 2]), 3));
        assert!(left_lineup(None, 1));
    }

    #[test]
    fn a_player_with_no_maps_is_void() {
        let game = game(MatchStatus::Finished, Some(TeamId(10)));
        let stats = [
            PlayerStats {
                id: 1,
                nickname: "Sub".into(),
                rating: 1.50,
                maps_played: 0,
            },
            PlayerStats {
                id: 2,
                nickname: "Starter".into(),
                rating: 1.25,
                maps_played: 2,
            },
        ];
        let now = DateTime::UNIX_EPOCH;
        assert_eq!(
            judge(&game, Some(now), &stats, None, Some(1), now),
            Verdict::Void
        );
        assert_eq!(
            judge(&game, Some(now), &stats, None, Some(2), now),
            Verdict::Correct
        );
        assert_eq!(
            judge(&game, Some(now), &stats, None, None, now),
            Verdict::Missing
        );
    }

    #[test]
    fn an_mvp_override_decides_without_hltv_stats_and_wins_over_them() {
        let finished = game(MatchStatus::Finished, Some(TeamId(10)));
        let now = DateTime::UNIX_EPOCH;
        // Without HLTV stats, the Override decides immediately.
        assert_eq!(
            judge(&finished, Some(now), &[], Some(5), Some(5), now),
            Verdict::Correct
        );
        assert_eq!(
            judge(&finished, Some(now), &[], Some(5), Some(6), now),
            Verdict::Wrong
        );
        assert_eq!(
            judge(&finished, Some(now), &[], Some(5), None, now),
            Verdict::Missing
        );
        // With HLTV stats naming another player, the Override still wins.
        let stats = [PlayerStats {
            id: 6,
            nickname: "Other".into(),
            rating: 1.40,
            maps_played: 2,
        }];
        assert_eq!(
            judge(&finished, Some(now), &stats, Some(5), Some(5), now),
            Verdict::Correct
        );
        assert_eq!(
            judge(&finished, Some(now), &stats, Some(5), Some(6), now),
            Verdict::Wrong
        );
        // A Void Match is always Void.
        let void_game = game(MatchStatus::Cancelled, None);
        assert_eq!(
            judge(&void_game, Some(now), &stats, Some(5), Some(5), now),
            Verdict::Void
        );
    }
}
