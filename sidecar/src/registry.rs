use crate::{
    adapters::{baseline::*, http::HttpPlatform},
    *,
};
use std::sync::Arc;
impl Sidecar {
    /// The production sidecar of `config`. Every port that reads the time reads
    /// `clock` (production: `SystemClock`, the only adapter that reads the wall
    /// clock; tests: their fake).
    pub async fn from_config(config: Config, secret: String, clock: Arc<dyn Clock>) -> Result<Self> {
        let mut promotions = std::collections::HashMap::new();
        let mut forecasters = std::collections::HashMap::new();
        for bot in &config.bots {
            match &bot.policy {
                Policy::Promoted { name, report } => {
                    promotions.insert(
                        bot.bot_key.clone(),
                        crate::promotion::Promotion::load(name, report)?,
                    );
                }
                Policy::Forecaster {
                    variant,
                    models,
                    event_tier,
                } => {
                    forecasters.insert(
                        bot.bot_key.clone(),
                        crate::forecaster::live::LiveForecaster::load(*variant, models, event_tier),
                    );
                }
                _ => {}
            }
        }
        let catch_ups: std::collections::HashMap<_, _> =
            config.catch_up.clone().into_iter().collect();
        let pickem_forecasts: std::collections::HashMap<_, _> =
            config.pickem_forecast.clone().into_iter().collect();
        let audit = Audit::open(&config.audit_file).await?;
        let signal = Arc::new(
            adapters::vrs_files::WatchedStandings::load(&config.vrs_files, &audit, clock.clone())
                .await?,
        );
        let odds = adapters::odds::build(&audit)?;
        let context = adapters::context::build(&config.context, &audit, clock.clone());
        let ports = Ports {
            pickem: adapters::pickem::new(
                clock.clone(),
                signal.clone(),
                odds.clone(),
                context.clone(),
            ),
            platform: Arc::new(HttpPlatform::new(&config.platform_url, secret)?),
            clock: clock.clone(),
            signal,
            odds,
            context,
            llm: adapters::debate::build(
                &config.debate,
                adapters::llm::build(&config.llm, clock.clone()),
                &audit,
            )?,
            policy: Arc::new(ConfiguredPolicy),
        };
        let hltv = adapters::hltv::HltvSettings::from_env()?;
        let monitor = crate::monitoring::Monitor {
            probe: Arc::new(crate::monitoring::health::SqliteProbe::new(audit.db.clone())),
            budget: crate::monitoring::HltvBudget {
                enabled: hltv.enabled,
                daily_budget: hltv.daily_budget,
            },
            telegram: hltv.telegram.map(adapters::hltv::TelegramAlert::new),
        };
        // The forecaster's features (#69): only a sidecar with a Forecaster bot
        // opens the store, so the default profile is unchanged.
        let opened_store = if forecasters.is_empty() {
            None
        } else {
            let path = config.feature_store.as_ref().unwrap_or(&config.audit_file);
            Some(adapters::feature_store::SqliteFeatureStore::open(path).await?)
        };
        let mvp_pool = if let Some(store) = &opened_store {
            Some(store.pool().clone())
        } else if let Some(path) = &config.feature_store {
            if path.exists() {
                Some(
                    adapters::feature_store::SqliteFeatureStore::open(path)
                        .await?
                        .pool()
                        .clone(),
                )
            } else {
                None
            }
        } else {
            Some(audit.db.clone())
        };
        let mut sidecar = Sidecar::new(config.bots, audit, ports);
        sidecar.monitor = Some(monitor);
        if let Some(store) = opened_store {
            sidecar.feature_store = Arc::new(store);
        }
        sidecar.mvp_pool = mvp_pool;
        sidecar.promotions = promotions;
        sidecar.forecasters = forecasters;
        sidecar.catch_ups = catch_ups;
        sidecar.pickem_forecasts = pickem_forecasts;
        Ok(sidecar)
    }
}
pub(crate) struct ConfiguredPolicy;
impl DecisionPolicy for ConfiguredPolicy {
    fn wants_adjustment(&self, bot: &BotProfile) -> bool {
        match bot.policy {
            Policy::VrsOnly
            | Policy::MarketOnly
            | Policy::Promoted { .. }
            | Policy::Forecaster { .. } => false,
            Policy::HybridAnchored => adapters::debate::HybridAnchored.wants_adjustment(bot),
        }
    }
    fn decide(
        &self,
        bot: &BotProfile,
        d: &Dossier,
        tier: Tier,
        adjustment: Option<LlmAdjustment>,
    ) -> Result<Option<Prediction>> {
        match bot.policy {
            Policy::Promoted { .. } => Err("missing configured promotion".into()),
            Policy::Forecaster { .. } => Err("missing configured forecaster".into()),
            Policy::VrsOnly => VrsOnly.decide(bot, d, tier, adjustment),
            Policy::MarketOnly => adapters::odds::MarketOnly.decide(bot, d, tier, adjustment),
            Policy::HybridAnchored => {
                adapters::debate::HybridAnchored.decide(bot, d, tier, adjustment)
            }
        }
    }
    fn decide_unadjusted(
        &self,
        bot: &BotProfile,
        d: &Dossier,
        tier: Tier,
        error: LlmError,
    ) -> Result<Option<Prediction>> {
        match bot.policy {
            Policy::HybridAnchored => {
                adapters::debate::HybridAnchored.decide_unadjusted(bot, d, tier, error)
            }
            _ => self.decide(bot, d, tier, None),
        }
    }
}
