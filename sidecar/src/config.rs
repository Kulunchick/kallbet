use crate::*;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize)]
pub enum Policy {
    VrsOnly,
    MarketOnly,
    HybridAnchored,
    Promoted { name: String, report: PathBuf },
    /// The calibrated forecaster (#72), opt-in: `models` is the directory of
    /// the exported model files (`lgbm-ext.json` + `.txt`, `logreg-ext.json`).
    Forecaster {
        variant: crate::forecaster::live::Variant,
        models: PathBuf,
        /// The Event tier of the bot's Leagues (`s`, `a`, `b`, `c`); KallBet
        /// Leagues follow tier-S Events.
        #[serde(default = "default_event_tier")]
        event_tier: String,
    },
}
fn default_event_tier() -> String {
    "s".into()
}
#[derive(Clone, Deserialize)]
pub struct BotProfile {
    pub bot_key: String,
    pub nickname: String,
    pub language: Option<String>,
    pub avatar_url: Option<String>,
    pub invite_links: Vec<String>,
    pub policy: Policy,
    #[serde(default)]
    pub provider_chain: Vec<String>,
}
#[derive(Deserialize)]
pub struct Config {
    pub platform_url: String,
    pub audit_file: PathBuf,
    pub vrs_files: Vec<PathBuf>,
    pub bots: Vec<BotProfile>,
    #[serde(default)]
    pub context: adapters::context::ContextConfig,
    #[serde(default)]
    pub llm: adapters::llm::LlmConfig,
    #[serde(default)]
    pub debate: adapters::debate::DebateConfig,
    /// Opt-in DP catch-up policy (ticket #73), by `bot_key`. A bot not listed
    /// here never runs it.
    #[serde(default)]
    pub catch_up: std::collections::BTreeMap<String, crate::catchup::CatchUpConfig>,
    /// Opt-in forecaster Pick'em (ticket #74), by `bot_key`: the bot's
    /// forecaster gives the pairwise probabilities, and the slip follows
    /// `strategy` (default: the highest chance of at least five correct picks).
    /// A bot not listed here keeps the default Pick'em.
    #[serde(default)]
    pub pickem_forecast:
        std::collections::BTreeMap<String, crate::adapters::pickem::PickemForecastConfig>,
    /// The forecaster's feature store (#69): the SQLite file the
    /// `feature-store` collectors and backfill write. Default: `audit_file`
    /// (where the live VRS snapshots are kept too). Opened only when a bot
    /// runs the `Forecaster` policy.
    #[serde(default)]
    pub feature_store: Option<PathBuf>,
}
/// Invite Links grant League membership: `Debug` shows how many there are, not
/// what they say.
impl std::fmt::Debug for BotProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotProfile")
            .field("bot_key", &self.bot_key)
            .field("nickname", &self.nickname)
            .field("language", &self.language)
            .field("avatar_url", &self.avatar_url)
            .field("invite_links", &format_args!("[{} redacted]", self.invite_links.len()))
            .field("policy", &self.policy)
            .field("provider_chain", &self.provider_chain)
            .finish()
    }
}
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("platform_url", &self.platform_url)
            .field("audit_file", &self.audit_file)
            .field("feature_store", &self.feature_store)
            .field("vrs_files", &self.vrs_files)
            .field("bots", &self.bots)
            .finish_non_exhaustive()
    }
}
impl Config {
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let config: Self = serde_json::from_reader(std::fs::File::open(path)?)?;
        let mut keys = std::collections::HashSet::new();
        for bot in &config.bots {
            if !keys.insert(&bot.bot_key) {
                return Err("duplicate bot_key".into());
            }
        }
        for bot in &config.bots {
            if let Policy::Forecaster { event_tier, .. } = &bot.policy
                && !["s", "a", "b", "c"].contains(&event_tier.as_str())
            {
                return Err(format!(
                    "{}: event_tier {event_tier} is not one of s, a, b, c",
                    bot.bot_key
                )
                .into());
            }
        }
        for (key, cfg) in &config.catch_up {
            let bot = config
                .bots
                .iter()
                .find(|b| &b.bot_key == key)
                .ok_or_else(|| format!("catch_up names {key}, which is no bot"))?;
            cfg.check()?;
            // The DP only helps with calibrated probabilities (CATCHUP.md): the
            // forecaster's (#72) or a promoted signal's.
            if !matches!(bot.policy, Policy::Promoted { .. } | Policy::Forecaster { .. }) {
                return Err(format!(
                    "catch_up for {key}: the DP needs a calibrated probability, and only a Forecaster or Promoted policy gives one; it refuses to run on the raw anchor"
                )
                .into());
            }
        }
        for (key, cfg) in &config.pickem_forecast {
            let bot = config
                .bots
                .iter()
                .find(|b| &b.bot_key == key)
                .ok_or_else(|| format!("pickem_forecast names {key}, which is no bot"))?;
            cfg.check()?;
            if !matches!(bot.policy, Policy::Forecaster { .. }) {
                return Err(format!(
                    "pickem_forecast for {key}: only a bot on the Forecaster policy has a forecaster"
                )
                .into());
            }
        }
        Ok(config)
    }
}
