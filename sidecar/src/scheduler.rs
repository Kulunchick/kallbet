use crate::audit::Decision;
use crate::*;
use sha2::{Digest, Sha256};
use std::sync::Arc;
pub(crate) fn digest(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
pub struct Ports {
    pub platform: Arc<dyn LeaguePlatform>,
    pub clock: Arc<dyn Clock>,
    pub signal: Arc<dyn SignalEstimator>,
    pub odds: Arc<dyn OddsSource>,
    pub context: Arc<dyn ContextEnricher>,
    pub llm: Arc<dyn LlmRuntime>,
    pub policy: Arc<dyn DecisionPolicy>,
    pub pickem: Arc<dyn PickemStep>,
}
/// What a tick does when one of its steps fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnFailure {
    /// Live: a failure of one Match, one League, one Stage or one Invite Link
    /// is logged and recorded in the audit (`tick_failures`), and the tick goes
    /// on with the next one. When the LLM gives no answer, the policy decides
    /// from its anchor and that Prediction is submitted. Only a failure to sign
    /// in or to list the bot's Leagues, and a `TemporalLeakError`, end the tick.
    #[default]
    Isolate,
    /// Backtest: the first failure ends the tick with that error, and a missing
    /// LLM answer is never replaced by the anchor's pick.
    Abort,
}
pub struct Sidecar {
    pub bots: Vec<BotProfile>,
    pub(crate) promotions: std::collections::HashMap<String, crate::promotion::Promotion>,
    /// Bots that opted into the DP catch-up policy (ticket #73), by bot key.
    pub(crate) catch_ups: std::collections::HashMap<String, crate::catchup::CatchUpConfig>,
    /// Bots on the `Forecaster` policy (ticket #72), by bot key.
    pub(crate) forecasters:
        std::collections::HashMap<String, crate::forecaster::live::LiveForecaster>,
    /// Bots that opted into the forecaster Pick'em (ticket #74), by bot key.
    pub(crate) pickem_forecasts:
        std::collections::HashMap<String, crate::adapters::pickem::PickemForecastConfig>,
    /// The forecaster's feature store: `SqliteFeatureStore` (#69) when a bot
    /// runs the `Forecaster` policy (`Config::feature_store`), else none.
    pub feature_store: Arc<dyn crate::forecaster::live::FeatureSource>,
    /// SQLite pool holding `fs_hltv_records` for the MVP form book (#86).
    pub(crate) mvp_pool: Option<sqlx::SqlitePool>,
    pub audit: Audit,
    pub ports: Ports,
    /// Monitoring of the forecaster and the collectors (ticket #75); `None`
    /// pushes and sends nothing.
    pub monitor: Option<crate::monitoring::Monitor>,
    pub on_failure: OnFailure,
    /// Invite Links (bot key, link) that answered `invite_invalid` or
    /// `league_archived` in this run: logged once, then skipped.
    dead_invites: std::sync::Mutex<std::collections::HashSet<(String, String)>>,
    /// Each bot's token, by bot key. Registering rotates it (and revokes the
    /// previous one), so a bot registers once and again only on a 401.
    tokens: std::sync::Mutex<std::collections::HashMap<String, String>>,
}
fn unauthorized(e: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    e.downcast_ref::<PlatformError>() == Some(&PlatformError::Unauthorized)
}
/// Where in a tick a failure happened.
#[derive(Clone, Copy, Default)]
struct At {
    league: Option<i64>,
    match_id: Option<i64>,
    stage: Option<u8>,
}
impl Sidecar {
    /// A live sidecar (`OnFailure::Isolate`).
    pub fn new(bots: Vec<BotProfile>, audit: Audit, ports: Ports) -> Self {
        let mvp_pool = Some(audit.db.clone());
        Self {
            bots,
            promotions: Default::default(),
            catch_ups: Default::default(),
            forecasters: Default::default(),
            pickem_forecasts: Default::default(),
            feature_store: Arc::new(crate::forecaster::live::NoFeatureStore),
            mvp_pool,
            audit,
            ports,
            monitor: None,
            on_failure: OnFailure::Isolate,
            dead_invites: Default::default(),
            tokens: Default::default(),
        }
    }
    /// A bot's forecaster for the Pick'em step, when it opted in (#74).
    fn pickem_forecast(
        &self,
        bot: &BotProfile,
    ) -> Option<crate::adapters::pickem::PickemForecast<'_>> {
        Some(crate::adapters::pickem::PickemForecast {
            forecaster: self.forecasters.get(&bot.bot_key)?,
            store: self.feature_store.as_ref(),
            config: *self.pickem_forecasts.get(&bot.bot_key)?,
        })
    }
    pub fn on_failure(mut self, on_failure: OnFailure) -> Self {
        self.on_failure = on_failure;
        self
    }
    pub async fn tick(&mut self) -> Result<usize> {
        let now = self.ports.clock.now();
        let mut submitted = 0;
        let mut error = None;
        // A model the retrain job (#71) published since the last tick is
        // picked up here; one that does not load keeps the model in use.
        for forecaster in self.forecasters.values() {
            forecaster.refresh();
        }
        for bot in &self.bots {
            match self.tick_bot(bot, now).await {
                Ok(n) => submitted += n,
                Err(e) => error = Some(e),
            }
        }
        self.monitor_step(now).await;
        match error {
            Some(e) => Err(e),
            None => Ok(submitted),
        }
    }
    /// Pushes the monitoring report and sends the daily summary when due. A
    /// failure is logged and never fails the tick.
    async fn monitor_step(&self, now: Instant) {
        let Some(monitor) = &self.monitor else { return };
        let platform = self.ports.platform.clone();
        let stepped = monitor
            .step(&self.audit, now, |report| async move {
                platform.publish_monitoring(&report).await
            })
            .await;
        if let Err(e) = stepped {
            tracing::warn!(error = %e, "monitoring step failed");
        }
    }
    /// Scores `bot`'s forecasts whose Match has a result.
    async fn score_forecasts(
        &self,
        bot: &BotProfile,
        token: &str,
        league: i64,
        now: Instant,
    ) -> Result<()> {
        if !self.forecasters.contains_key(&bot.bot_key) {
            return Ok(());
        }
        let waiting = self.audit.unscored_matches(&bot.bot_key).await?;
        if waiting.is_empty() {
            return Ok(());
        }
        for result in self.ports.platform.results(token, league).await? {
            if waiting.contains(&result.match_id) {
                self.audit.score_forecasts(result, now).await?;
            }
        }
        Ok(())
    }
    /// Logs and records a failed step, unless it must end the tick: a leak
    /// always does, and with `OnFailure::Abort` every failure does.
    async fn failed(
        &self,
        bot: &BotProfile,
        now: Instant,
        step: &str,
        at: At,
        e: Box<dyn std::error::Error + Send + Sync>,
    ) -> Result<()> {
        // A refused token fails every step: the tick signs in again instead.
        if self.on_failure == OnFailure::Abort || e.is::<TemporalLeakError>() || unauthorized(&*e) {
            return Err(e);
        }
        tracing::error!(
            bot = %bot.bot_key, step, league = ?at.league, match_id = ?at.match_id,
            stage = ?at.stage, error = %e, "tick step failed; going on with the next one"
        );
        let failure = Failure {
            at: now,
            bot: bot.bot_key.clone(),
            step: step.into(),
            league: at.league,
            match_id: at.match_id,
            stage: at.stage,
            error: e.to_string(),
        };
        if let Err(e) = self.audit.record_failure(&failure).await {
            tracing::error!(error = %e, "could not record a failed step in the audit");
        }
        Ok(())
    }
    /// The bot's kept token, or a new registration.
    async fn token(&self, bot: &BotProfile, fresh: bool) -> Result<String> {
        if !fresh && let Some(token) = self.tokens.lock().unwrap().get(&bot.bot_key) {
            return Ok(token.clone());
        }
        let token = self.ports.platform.login(bot).await?;
        self.tokens
            .lock()
            .unwrap()
            .insert(bot.bot_key.clone(), token.clone());
        Ok(token)
    }
    /// One bot's tick with its kept token; when the platform refuses that token
    /// (another registration under the same key rotated it), it registers again
    /// and runs the tick once more (every step is idempotent through the audit).
    async fn tick_bot(&self, bot: &BotProfile, now: Instant) -> Result<usize> {
        let token = self.token(bot, false).await?;
        match self.tick_bot_with(bot, &token, now).await {
            Err(e) if unauthorized(&*e) => {
                tracing::info!(bot = %bot.bot_key, "bot token refused; registering again");
                let token = self.token(bot, true).await?;
                self.tick_bot_with(bot, &token, now).await
            }
            done => done,
        }
    }
    async fn tick_bot_with(&self, bot: &BotProfile, token: &str, now: Instant) -> Result<usize> {
        let platform = self.ports.platform.as_ref();
        for (n, invite) in bot.invite_links.iter().enumerate() {
            let key = (bot.bot_key.clone(), invite.clone());
            if self.dead_invites.lock().unwrap().contains(&key) {
                continue;
            }
            let why = match platform.join(token, invite).await {
                Ok(Join::Member) => continue,
                Ok(Join::InviteInvalid) => "invite_invalid",
                Ok(Join::LeagueArchived) => "league_archived",
                Err(e) => {
                    self.failed(bot, now, "join", At::default(), e).await?;
                    continue;
                }
            };
            // A League Admin reissued the link (or the League is over): this
            // link will not work again, and the bot's other Leagues go on.
            // Logged once per run; the link itself is a credential, so only
            // its place in the bot's list is named.
            self.dead_invites.lock().unwrap().insert(key);
            let link = n + 1;
            tracing::warn!(bot = %bot.bot_key, link, why, "Invite Link no longer works; skipped until restart");
            let failure = Failure {
                at: now,
                bot: bot.bot_key.clone(),
                step: "join".into(),
                league: None,
                match_id: None,
                stage: None,
                error: format!("Invite Link {link}: {why}"),
            };
            if let Err(e) = self.audit.record_failure(&failure).await {
                tracing::error!(error = %e, "could not record a failed step in the audit");
            }
        }
        let mut submitted = 0;
        for league in platform.leagues(token).await? {
            let at = At {
                league: Some(league),
                ..At::default()
            };
            let forecast = self.pickem_forecast(bot);
            let pickem = self
                .ports
                .pickem
                .tick(platform, token, bot, league, now, &self.audit, forecast)
                .await;
            match pickem {
                Ok(failures) => {
                    for StageFailure { stage, error } in failures {
                        let at = At {
                            stage: Some(stage),
                            ..at
                        };
                        self.failed(bot, now, "pickem", at, error).await?;
                    }
                }
                Err(e) => self.failed(bot, now, "pickem", at, e).await?,
            }
            if let Err(e) = self.score_forecasts(bot, token, league, now).await {
                self.failed(bot, now, "score", at, e).await?;
            }
            let cards = match platform.match_cards(token, league).await {
                Ok(cards) => cards,
                Err(e) => {
                    self.failed(bot, now, "matches", at, e).await?;
                    continue;
                }
            };
            let listed: Vec<(Match, bool)> = cards
                .iter()
                .map(|c| (c.game.clone(), c.has_pick))
                .collect();
            for card in cards {
                let until = card.game.scheduled_start.map(|start| start - now);
                if until.is_some_and(|d| d <= HARD_LOCK_LEAD) {
                    continue;
                }
                let tier = if until.is_some_and(|d| d <= PRE_LOCK_LEAD) {
                    Tier::PreLock
                } else if !card.has_pick || card.mvp_left_lineup {
                    Tier::Draft
                } else {
                    continue;
                };
                let at = At {
                    match_id: Some(card.game.id),
                    ..at
                };
                match self
                    .predict(
                        bot,
                        token,
                        league,
                        card.game,
                        card.lineups,
                        tier,
                        now,
                        &listed,
                    )
                    .await
                {
                    Ok(n) => submitted += n,
                    Err(e) => self.failed(bot, now, "predict", at, e).await?,
                }
            }
        }
        Ok(submitted)
    }
    /// The LLM's adjustment, or why there is none.
    async fn adjustment(
        &self,
        bot: &BotProfile,
        dossier: &Dossier,
        tier: Tier,
    ) -> Result<Option<LlmAdjustment>, LlmError> {
        if !self.ports.policy.wants_adjustment(bot) {
            return Ok(None);
        }
        self.ports
            .llm
            .evaluate(bot, dossier, tier, &RolePrompt::adjustment())
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| LlmError::InvalidOutput)
    }
    /// The MVP form book at `cutoff`, when a feature store database is available.
    async fn form_book(&self, cutoff: Instant) -> Result<Option<adapters::picks::mvp::FormBook>> {
        let Some(pool) = &self.mvp_pool else {
            return Ok(None);
        };
        Ok(Some(
            adapters::picks::mvp::FormBook::load(pool, cutoff.timestamp_micros()).await?,
        ))
    }
    #[allow(clippy::too_many_arguments)]
    async fn predict(
        &self,
        bot: &BotProfile,
        token: &str,
        league: i64,
        game: Match,
        lineups: Option<MatchLineups>,
        tier: Tier,
        now: Instant,
        listed: &[(Match, bool)],
    ) -> Result<usize> {
        let (now, market) = self
            .ports
            .odds
            .live_quote(&game, now, tier, self.ports.clock.as_ref())
            .await?;
        if game
            .scheduled_start
            .is_some_and(|start| now >= hard_lock(start))
        {
            return Ok(0);
        }
        let signal = self.ports.signal.signal(&game, now).await?;
        let context = self.ports.context.facts(&game, now).await?;
        let mut facts = context
            .iter()
            .map(|c| c.at(now).cloned())
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(lineups) = &lineups {
            facts.push(serde_json::json!({"lineups": lineups}));
        }
        facts.sort_by_cached_key(serde_json::Value::to_string);
        // A promoted Signal Lab criterion (ticket #47), computed from the same
        // ports the lab replays, or the calibrated forecaster (#72): recorded
        // in the dossier the audit keeps.
        let view =
            || adapters::lab::MatchView::live(game.clone(), now, signal.clone(), market.clone());
        let criterion = if let Some(promotion) = self.promotions.get(&bot.bot_key) {
            let view = view();
            let live = promotion.live(&view)?;
            Some(Criterion::Promotion(promotion, view, live))
        } else if let Some(forecaster) = self.forecasters.get(&bot.bot_key) {
            let view = view();
            let outcome = forecaster.live(self.feature_store.as_ref(), &view).await?;
            Some(Criterion::Forecaster(forecaster, view, outcome))
        } else {
            None
        };
        if let Some(criterion) = &criterion {
            let live = criterion.live();
            let live_data = match (&live.available, &live.reason) {
                (true, _) => "available".to_string(),
                (false, Some(why)) => format!("unavailable ({why}): the anchor decided"),
                (false, None) => "unavailable: the anchor decided".to_string(),
            };
            let fact = match criterion {
                Criterion::Promotion(promotion, ..) => {
                    if !live.available {
                        tracing::warn!(bot = %bot.bot_key, match_id = game.id, criterion = %promotion.label,
                            live_data = %live_data, "no live data for the promoted criterion; deciding from the anchor");
                    }
                    serde_json::json!({"promotion": {
                        "criterion": promotion.identity,
                        "live_data": live_data,
                    }})
                }
                Criterion::Forecaster(forecaster, ..) => {
                    if !live.available {
                        tracing::warn!(bot = %bot.bot_key, match_id = game.id, model = %forecaster.identity(),
                            live_data = %live_data, "no forecast; deciding from the anchor");
                    }
                    let notes = forecaster.notes();
                    let mut fact = serde_json::json!({"forecaster": {
                        "model": forecaster.identity(),
                        "live_data": live_data,
                    }});
                    if !notes.is_empty() {
                        fact["forecaster"]["model_notes"] = serde_json::json!(notes);
                    }
                    fact
                }
            };
            facts.push(fact);
        }
        let dossier = Dossier {
            game,
            signal: signal.as_ref().map(|s| s.at(now).cloned()).transpose()?,
            market: market.as_ref().map(|m| m.at(now).copied()).transpose()?,
            context: facts,
        };
        let id = dossier.game.id;
        let (run_id, state) = self
            .audit
            .begin(&bot.bot_key, league, &dossier, tier, now)
            .await?;
        let mut prediction = match state {
            Decision::Complete => return Ok(0),
            Decision::Submit(pick) => pick,
            Decision::Pending if criterion.is_some() => {
                let Some(criterion) = &criterion else {
                    unreachable!()
                };
                let pick = criterion.prediction(tier)?;
                let pick = match (pick, self.catch_ups.get(&bot.bot_key)) {
                    (Some(pick), Some(cfg)) => {
                        // The later Matches' probabilities come from the same criterion.
                        let promoted;
                        let forecasted;
                        let probability: &dyn crate::catchup::ProbabilityInput = match criterion {
                            Criterion::Promotion(promotion, ..) => {
                                promoted = crate::catchup_live::PromotedInput {
                                    promotion,
                                    ports: &self.ports,
                                };
                                &promoted
                            }
                            Criterion::Forecaster(forecaster, ..) => {
                                forecasted = crate::forecaster::live::ForecasterInput {
                                    forecaster,
                                    store: self.feature_store.as_ref(),
                                    odds: self.ports.odds.as_ref(),
                                    signal: self.ports.signal.as_ref(),
                                    clock: self.ports.clock.as_ref(),
                                };
                                &forecasted
                            }
                        };
                        let run = crate::catchup_live::Run {
                            bot,
                            cfg,
                            token,
                            league,
                            probability,
                            view: criterion.view(),
                            live: criterion.live(),
                            listed,
                            tier,
                            now,
                        };
                        Some(self.catch_up(run, pick).await?)
                    }
                    (pick, _) => pick,
                };
                self.audit.decide(run_id, pick.as_ref()).await?;
                if let Criterion::Forecaster(forecaster, view, outcome) = criterion {
                    self.audit
                        .record_forecast(&forecast_record(
                            bot,
                            forecaster,
                            view,
                            outcome,
                            pick.as_ref(),
                            now,
                        )?)
                        .await?;
                }
                let Some(pick) = pick else { return Ok(0) };
                pick
            }
            Decision::Pending => match self.adjustment(bot, &dossier, tier).await {
                Ok(adjustment) => {
                    let pick = self.ports.policy.decide(bot, &dossier, tier, adjustment)?;
                    self.audit.decide(run_id, pick.as_ref()).await?;
                    let Some(pick) = pick else { return Ok(0) };
                    pick
                }
                Err(e) if self.on_failure == OnFailure::Abort => return Err(e.into()),
                Err(e) => {
                    let run = Unadjusted {
                        bot,
                        token,
                        league,
                        dossier: &dossier,
                        lineups: lineups.as_ref(),
                        tier,
                        now,
                        run_id,
                    };
                    return self.submit_unadjusted(run, e).await;
                }
            },
        };
        let form_book = if lineups.is_some() {
            self.form_book(now).await?
        } else {
            None
        };
        complete_prediction(
            &dossier.game,
            lineups.as_ref(),
            form_book.as_ref(),
            &mut prediction,
        );
        self.ports
            .platform
            .submit(token, league, id, &prediction)
            .await?;
        self.audit.submitted(run_id, now, &prediction).await?;
        Ok(1)
    }
    /// Every LLM chain (or the Arbiter) failed: the anchor's Prediction is
    /// submitted, once per run, and its Rationale says so. It is not the run's
    /// decision, so a later tick with the same dossier asks the LLM again.
    async fn submit_unadjusted(&self, run: Unadjusted<'_>, error: LlmError) -> Result<usize> {
        let Unadjusted {
            bot,
            token,
            league,
            dossier,
            lineups,
            tier,
            now,
            run_id,
        } = run;
        tracing::warn!(
            bot = %bot.bot_key, match_id = dossier.game.id, tier = tier.name(), error = %error,
            "no LLM adjustment available; deciding from the anchor"
        );
        if self.audit.unadjusted(run_id).await? {
            return Ok(0);
        }
        let decided = self
            .ports
            .policy
            .decide_unadjusted(bot, dossier, tier, error)?;
        let Some(mut pick) = decided else {
            return Ok(0);
        };
        let form_book = if lineups.is_some() {
            self.form_book(now).await?
        } else {
            None
        };
        complete_prediction(&dossier.game, lineups, form_book.as_ref(), &mut pick);
        self.ports
            .platform
            .submit(token, league, dossier.game.id, &pick)
            .await?;
        self.audit
            .submitted_unadjusted(run_id, now, &error.to_string(), &pick)
            .await?;
        Ok(1)
    }
}
/// Add deterministic optional Prediction parts after the winner decision.
fn complete_prediction(
    game: &Match,
    lineups: Option<&MatchLineups>,
    form_book: Option<&adapters::picks::mvp::FormBook>,
    pick: &mut Prediction,
) {
    if let Some(p) = pick.rationale.get("p_win").and_then(|p| p.as_f64()) {
        let p_a = if pick.team_id == game.team_a.id {
            p
        } else {
            1.0 - p
        };
        let q = adapters::picks::score::map_probability(p_a, game.format);
        let score = adapters::picks::score::distribution(q, game.format)
            .into_iter()
            .filter(|s| (s.team_a > s.team_b) == (pick.team_id == game.team_a.id))
            .max_by(|a, b| a.probability.total_cmp(&b.probability));
        pick.score = score.map(|s| crate::Score {
            team_a: s.team_a,
            team_b: s.team_b,
        });
        if let Some(score) = score {
            pick.rationale["p_score"] = serde_json::json!(score.probability);
        } else if let Some(rationale) = pick.rationale.as_object_mut() {
            rationale.remove("p_score");
        }
    }
    let mvp = lineups.zip(form_book).and_then(|(lineups, book)| {
        let candidates = if pick.team_id == game.team_a.id {
            &lineups.team_a
        } else if pick.team_id == game.team_b.id {
            &lineups.team_b
        } else {
            return None;
        };
        book.best_of(candidates)
    });
    pick.mvp_player_id = mvp.as_ref().map(|p| p.player_id);
    if let Some(player) = mvp {
        pick.rationale["mvp_form"] = serde_json::json!(player.rating);
    } else if let Some(rationale) = pick.rationale.as_object_mut() {
        rationale.remove("mvp_form");
    }
}
/// The forecast log's row for what the forecaster decided one Match from.
fn forecast_record(
    bot: &BotProfile,
    forecaster: &crate::forecaster::live::LiveForecaster,
    view: &adapters::lab::MatchView,
    outcome: &crate::forecaster::live::Outcome,
    pick: Option<&Prediction>,
    now: Instant,
) -> Result<crate::monitoring::log::Forecast> {
    let anchor_p = view.anchor()?;
    Ok(crate::monitoring::log::Forecast {
        bot: bot.bot_key.clone(),
        match_id: view.game.id,
        event_id: view.game.event_id,
        team_a_id: view.game.team_a.id,
        team_b_id: view.game.team_b.id,
        variant: forecaster.variant().label().to_owned(),
        model_version: forecaster.version().unwrap_or_else(|| "unavailable".into()),
        p: outcome.live.probability.or(anchor_p).unwrap_or(0.5),
        pick_team_id: pick.map(|p| p.team_id),
        fallback_reason: outcome.fallback.as_ref().map(|f| f.kind().to_owned()),
        fallback_detail: outcome.fallback.as_ref().map(|f| f.detail().to_owned()),
        anchor_p,
        forecasted_at: now,
    })
}

/// What a promoted criterion or the forecaster made of a Match.
enum Criterion<'a> {
    Promotion(
        &'a crate::promotion::Promotion,
        adapters::lab::MatchView,
        crate::promotion::Live,
    ),
    Forecaster(
        &'a crate::forecaster::live::LiveForecaster,
        adapters::lab::MatchView,
        crate::forecaster::live::Outcome,
    ),
}
impl Criterion<'_> {
    fn live(&self) -> &crate::promotion::Live {
        match self {
            Self::Promotion(_, _, live) => live,
            Self::Forecaster(_, _, outcome) => &outcome.live,
        }
    }
    fn view(&self) -> &adapters::lab::MatchView {
        match self {
            Self::Promotion(_, view, _) | Self::Forecaster(_, view, _) => view,
        }
    }
    fn prediction(&self, tier: Tier) -> Result<Option<Prediction>> {
        match self {
            Self::Promotion(promotion, view, live) => promotion.prediction(view, live, tier),
            Self::Forecaster(forecaster, view, outcome) => {
                forecaster.prediction(view, outcome, tier)
            }
        }
    }
}
/// A run whose LLM gave no answer.
struct Unadjusted<'a> {
    bot: &'a BotProfile,
    token: &'a str,
    league: i64,
    dossier: &'a Dossier,
    lineups: Option<&'a MatchLineups>,
    tier: Tier,
    now: Instant,
    run_id: i64,
}
