//! The DP catch-up policy on a live bot (ticket #73). It wraps the promoted
//! signal's or the forecaster's (#72) Prediction and reads every Match's
//! probability through the [`ProbabilityInput`] port: when the DP says the
//! underdog gives a strictly better chance of finishing first, the pick flips
//! and the Rationale says so in the three languages. It reads only the
//! published standing and the League's remaining Matches; other Members'
//! picks are hidden before the start.

use crate::adapters::lab::MatchView;
use crate::catchup::{
    Calibration, CatchUpConfig, Input, MatchTypes, ProbabilityInput, Situation, Verdict,
};
use crate::forecaster::live::input;
use crate::promotion::{Live, Promotion};
use crate::*;
use serde_json::json;

pub(crate) struct Run<'a> {
    pub bot: &'a BotProfile,
    pub cfg: &'a CatchUpConfig,
    pub token: &'a str,
    pub league: i64,
    /// The later Matches' probabilities: the same criterion as this Match's.
    pub probability: &'a dyn ProbabilityInput,
    pub view: &'a MatchView,
    pub live: &'a Live,
    pub listed: &'a [(Match, bool)],
    pub tier: Tier,
    pub now: Instant,
}

/// The promoted signal's live probability as the DP's input.
pub(crate) struct PromotedInput<'a> {
    pub promotion: &'a Promotion,
    pub ports: &'a Ports,
}

#[async_trait::async_trait]
impl ProbabilityInput for PromotedInput<'_> {
    async fn input(&self, game: &Match, now: Instant) -> Result<Option<Input>> {
        let (now, market) = self
            .ports
            .odds
            .live_quote(game, now, Tier::Draft, self.ports.clock.as_ref())
            .await?;
        let signal = self.ports.signal.signal(game, now).await?;
        let view = MatchView::live(game.clone(), now, signal, market);
        let live = self.promotion.live(&view)?;
        Ok(input(&live, view.anchor()?))
    }
}

impl Sidecar {
    /// What the DP makes of `pick`: the same Prediction, or its flip. A step
    /// the DP cannot take (no standing, a raw anchor, no consensus) leaves the
    /// pick as it is and is logged.
    pub(crate) async fn catch_up(&self, run: Run<'_>, pick: Prediction) -> Result<Prediction> {
        let bot = &run.bot.bot_key;
        let Some(this) = input(run.live, run.view.anchor()?) else {
            return Ok(pick);
        };
        let standing = match self.ports.platform.standing(run.token, run.league).await {
            Ok(Some(standing)) => standing,
            Ok(None) => {
                tracing::warn!(bot = %bot, league = run.league, "catch-up: no standing; keeping the pick");
                return Ok(pick);
            }
            Err(e) if e.is::<PlatformError>() => return Err(e),
            Err(e) => {
                tracing::warn!(bot = %bot, league = run.league, error = %e, "catch-up: could not read the standing; keeping the pick");
                return Ok(pick);
            }
        };
        let Some(sit) = Situation::of(
            standing.own,
            &standing.opponents,
            standing.unpublished + run.cfg.unlisted_matches,
        ) else {
            return Ok(pick);
        };
        let types = self.match_types(&run, &this, sit.r).await;
        match crate::catchup::decide(run.cfg, &this, &sit, standing.opponents.len(), &types) {
            Ok(v) if v.flip => Ok(flipped(&run, &pick, &this, &sit, &v)),
            Ok(_) => Ok(pick),
            Err(why) => {
                tracing::info!(bot = %bot, match_id = run.view.game.id, why = ?why, "catch-up: the DP did not decide this Match");
                Ok(pick)
            }
        }
    }

    /// The remaining schedule's Match types: P(consensus side wins) under our
    /// probability for each listed Match we can compute, the prior for the
    /// rest of the `r` Matches left.
    async fn match_types(&self, run: &Run<'_>, this: &Input, r: usize) -> MatchTypes {
        let mut qs = Vec::new();
        let mut none = Vec::new();
        let mut add = |input: &Input| match input.anchor {
            Some(a) => qs.push(if a >= 0.5 { input.p } else { 1.0 - input.p }),
            None => none.push(input.p.max(1.0 - input.p)),
        };
        add(this);
        for (game, _) in run.listed {
            if game.id == run.view.game.id {
                continue;
            }
            match run.probability.input(game, run.now).await {
                Ok(Some(input))
                    if input.calibration == Calibration::Calibrated || run.cfg.allow_raw_anchor =>
                {
                    add(&input)
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::debug!(match_id = game.id, error = %e, "catch-up: no probability for a later Match");
                }
            }
        }
        let known = qs.len() + none.len();
        MatchTypes::from_schedule(&qs, &none, r.saturating_sub(known))
    }
}

/// The underdog pick, with a Rationale that says why (and keeps the honest
/// chance of the team it now picks).
fn flipped(
    run: &Run<'_>,
    pick: &Prediction,
    this: &Input,
    sit: &Situation,
    v: &Verdict,
) -> Prediction {
    let game = &run.view.game;
    let (to, p_win) = if pick.team_id == game.team_a.id {
        (&game.team_b, 1.0 - this.p)
    } else {
        (&game.team_a, this.p)
    };
    let behind = sit.leader - sit.own;
    let (a, b) = (v.v_favourite * 100.0, v.v_underdog * 100.0);
    let r = sit.r;
    let summary = if behind > 0 {
        json!({
            "en": format!("Catch-up: the bot trails the League leader by {behind} Points with {r} results to come; taking the underdog raises its chance of finishing first from {a:.1}% to {b:.1}%."),
            "ru": format!("Погоня: бот отстаёт от лидера Лиги на {behind} очк. при {r} нерешённых результатах; ставка на аутсайдера повышает шанс финишировать первым с {a:.1}% до {b:.1}%."),
            "uk": format!("Наздоганяння: бот відстає від лідера Ліги на {behind} очк. при {r} нерозіграних результатах; ставка на аутсайдера підвищує шанс фінішувати першим з {a:.1}% до {b:.1}%."),
        })
    } else {
        json!({
            "en": format!("Catch-up: with {r} results to come, taking the underdog raises the bot's chance of finishing first from {a:.1}% to {b:.1}%."),
            "ru": format!("Погоня: при {r} нерешённых результатах ставка на аутсайдера повышает шанс бота финишировать первым с {a:.1}% до {b:.1}%."),
            "uk": format!("Наздоганяння: при {r} нерозіграних результатах ставка на аутсайдера підвищує шанс бота фінішувати першим з {a:.1}% до {b:.1}%."),
        })
    };
    let market_fav_a = run.view.market().ok().flatten().map(|m| m >= 0.5);
    Prediction {
        score: None,
        mvp_player_id: None,
        team_id: to.id,
        rationale: json!({
            "summary": summary,
            "p_win": p_win,
            "override_market": market_fav_a.is_some_and(|fav_a| fav_a != (to.id == game.team_a.id)),
            "preliminary": run.tier == Tier::Draft,
            "factors": [],
        }),
    }
}
