use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
pub struct StagePickem {
    pub event_id: i64,
    pub ordinal: u8,
    pub locks_at: Option<Instant>,
    pub locked: bool,
    pub can_edit: bool,
    pub my_updated_at: Option<Instant>,
    pub teams: Vec<Team>,
    pub opening_matches: Vec<Match>,
    pub stage: serde_json::Value,
}

/// A platform failure the scheduler acts on.
#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
pub enum PlatformError {
    /// 401: the bot's token was refused (another registration under the same
    /// bot key rotated it). The scheduler registers again and retries once.
    #[error("the bot token was refused (401)")]
    Unauthorized,
}

/// What joining through an Invite Link came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// The bot is a Member (it was already, or it just joined).
    Member,
    /// 404 `invite_invalid`: the link is unknown or was reissued (or it is not
    /// an Invite Link at all). It will not work again.
    InviteInvalid,
    /// 409 `league_archived`: the League is over.
    LeagueArchived,
}

/// A League's published standing, as a Member sees it: what the catch-up
/// policy may know (never another Member's pick of a Match before its start).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    /// The bot's published Match Points.
    pub own: i64,
    /// Every other Member's published Match Points.
    pub opponents: Vec<i64>,
    /// Matches of the League's view whose result is not published yet
    /// (upcoming or live), the Match being decided included.
    pub unpublished: usize,
}

/// A Match's result as a League Member sees it (ticket #75): what scores the
/// forecast log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchOutcome {
    pub match_id: i64,
    /// The winning team; `None` for a Void (cancelled, or finished with no winner).
    pub winner: Option<i64>,
}

/// An open Match on a League's Match view, as a Bot User sees it.
#[derive(Clone)]
pub struct MatchCard {
    pub game: Match,
    pub has_pick: bool,
    pub lineups: Option<MatchLineups>,
    pub mvp_left_lineup: bool,
}

#[async_trait::async_trait]
pub trait LeaguePlatform: Send + Sync {
    async fn login(&self, bot: &BotProfile) -> Result<String>;
    async fn join(&self, token: &str, invite: &str) -> Result<Join>;
    async fn leagues(&self, token: &str) -> Result<Vec<i64>>;
    async fn matches(&self, token: &str, league: i64) -> Result<Vec<(Match, bool)>>;
    /// Open Matches with their announced lineups and MVP warning state.
    async fn match_cards(&self, token: &str, league: i64) -> Result<Vec<MatchCard>> {
        Ok(self
            .matches(token, league)
            .await?
            .into_iter()
            .map(|(game, has_pick)| MatchCard {
                game,
                has_pick,
                lineups: None,
                mvp_left_lineup: false,
            })
            .collect())
    }
    async fn submit(&self, token: &str, league: i64, game: i64, pick: &Prediction) -> Result<()>;
    async fn pickem_stages(&self, token: &str, league: i64) -> Result<Vec<StagePickem>> {
        let _ = (token, league);
        Ok(vec![])
    }
    async fn submit_pickem(
        &self,
        token: &str,
        league: i64,
        stage: u8,
        payload: &serde_json::Value,
    ) -> Result<bool> {
        let _ = (token, league, stage, payload);
        Ok(false)
    }
    /// The League's published standing (`GET /leagues/{id}/leaderboard`) and
    /// how many results are still to come. `None`: this platform gives none.
    async fn standing(&self, token: &str, league: i64) -> Result<Option<Standing>> {
        let _ = (token, league);
        Ok(None)
    }
    /// The League's Matches that have a result (finished or cancelled).
    async fn results(&self, token: &str, league: i64) -> Result<Vec<MatchOutcome>> {
        let _ = (token, league);
        Ok(vec![])
    }
    /// Hands the monitoring report to the platform's operator page
    /// (`PUT /api/ops/monitoring`, authorised by the Bot secret).
    async fn publish_monitoring(&self, report: &serde_json::Value) -> Result<()> {
        let _ = report;
        Ok(())
    }
}
