//! MVP Pick (pure, #82): the optional bet of a Prediction on the Match MVP.
//!
//! Like `exact_score`, one module per optional part: it says when the part
//! may be made ([`validate`]) and how it scores ([`judge`]). The pick is one
//! of the ten players of the Match's announced lineups, from either team,
//! whichever team the Member picked to win. It is kept when the player later
//! leaves the lineup ([`left_lineup`] raises the card's warning); only a new
//! write replaces it.
//!
//! No Points yet: [`judge`] leaves every MVP Pick `Pending` (or `Void` on a
//! Void Match) until the scoring ticket (#83).

use super::Match;
use super::scoring::Verdict;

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

/// How an MVP Pick scores on `game`. Until #83 the MVP is never decided: a
/// Void Match is `Void`, everything else `Pending`.
pub fn judge(game: &Match) -> Verdict {
    if game.is_void() {
        Verdict::Void
    } else {
        Verdict::Pending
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
    fn the_verdict_stays_pending_until_scoring_arrives() {
        assert_eq!(judge(&game(MatchStatus::Upcoming, None)), Verdict::Pending);
        assert_eq!(
            judge(&game(MatchStatus::Finished, Some(TeamId(10)))),
            Verdict::Pending
        );
        assert_eq!(judge(&game(MatchStatus::Cancelled, None)), Verdict::Void);
        assert_eq!(judge(&game(MatchStatus::Finished, None)), Verdict::Void);
    }
}
