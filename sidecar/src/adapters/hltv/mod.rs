//! Ticket #68 (spec #67): the sidecar's HLTV scheduler on the shared
//! `hltv-client` crate.
//!
//! - [`HltvSettings`]: daily budget, concurrency, min interval and the iOS
//!   version, from `SIDECAR_HLTV_*` variables. Off unless
//!   `SIDECAR_HLTV_ENABLED=true`, so the live default profile is unchanged.
//! - [`SqliteGuardStore`]: the stop and the budget in the sidecar's SQLite
//!   file (`migrations/6800_hltv_guard.sql`). A stop stays open across
//!   restarts until [`SqliteGuardStore::clear_stop`] (`kallbet-ai hltv
//!   clear-stop`).
//! - [`OperatorAlert`]: the stop is logged at `error` with the clear command,
//!   and `kallbet-ai health` (the container's HEALTHCHECK) turns unhealthy
//!   while it is open, so `docker compose ps` shows it. With
//!   `SIDECAR_ALERT_TELEGRAM_BOT_TOKEN` and `SIDECAR_ALERT_TELEGRAM_CHAT_ID`
//!   it also sends a Telegram message when a stop opens and when it is
//!   cleared ([`telegram`]).
//! - [`HltvScheduler`]: the guarded client plus [`hltv_client::run_batch`]
//!   for collectors (ticket #69 onwards) to hand their pages to.
//!
//! The stop rule itself (first 403/429/challenge stops everything, no retry,
//! no evasion) is in `hltv_client::guard`.

pub mod cli;
mod store;
pub mod telegram;

pub use store::{SqliteGuardStore, StopRow};
pub use telegram::{TelegramAlert, TelegramAlertConfig};

use crate::{Audit, Clock, Result};
use async_trait::async_trait;
use hltv_client::{
    BatchReport, DEFAULT_CONCURRENCY, DEFAULT_DAILY_BUDGET, DEFAULT_MIN_INTERVAL_SECS,
    GuardConfig, GuardStatus, GuardedClient, HltvHttp, IosVersion, PageSink, PathPolicy, Pause,
    REMOTE_MIN_INTERVAL_SECS, StopAlert, StopRecord, TokioPause,
};
use std::{sync::Arc, time::Duration};

/// The real HLTV origin the scheduler talks to.
pub const HLTV_ORIGIN: &str = "https://www.hltv.org";

/// What the environment says about HLTV collection on this sidecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HltvSettings {
    /// `SIDECAR_HLTV_ENABLED` (default false).
    pub enabled: bool,
    /// `SIDECAR_HLTV_DAILY_BUDGET`: HTTP requests per UTC day (default 400).
    pub daily_budget: u32,
    /// `SIDECAR_HLTV_CONCURRENCY`: connections at once (default 1, at most 4).
    pub concurrency: usize,
    /// `SIDECAR_HLTV_MIN_INTERVAL_SECONDS`: per connection (default 9, at least 4).
    pub min_interval: Duration,
    /// `SIDECAR_HLTV_IOS_VERSION` (`MAJOR.MINOR.PATCH`); unset picks one per
    /// process start.
    pub ios_version: Option<IosVersion>,
    /// `SIDECAR_ALERT_TELEGRAM_BOT_TOKEN` and `SIDECAR_ALERT_TELEGRAM_CHAT_ID`:
    /// where the stop alert also goes (off when unset).
    pub telegram: Option<TelegramAlertConfig>,
}

impl Default for HltvSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            daily_budget: DEFAULT_DAILY_BUDGET,
            concurrency: DEFAULT_CONCURRENCY,
            min_interval: Duration::from_secs(DEFAULT_MIN_INTERVAL_SECS),
            ios_version: None,
            telegram: None,
        }
    }
}

fn number(
    get: &dyn Fn(&str) -> Option<String>,
    name: &str,
    default: u64,
    range: std::ops::RangeInclusive<u64>,
) -> Result<u64> {
    let Some(raw) = get(name).filter(|v| !v.trim().is_empty()) else {
        return Ok(default);
    };
    match raw.trim().parse::<u64>() {
        Ok(n) if range.contains(&n) => Ok(n),
        _ => Err(format!(
            "{name} must be a whole number from {} to {}",
            range.start(),
            range.end()
        )
        .into()),
    }
}

impl HltvSettings {
    pub fn from_lookup(get: &dyn Fn(&str) -> Option<String>) -> Result<Self> {
        let enabled = match get("SIDECAR_HLTV_ENABLED").as_deref().map(str::trim) {
            None | Some("") | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err("SIDECAR_HLTV_ENABLED must be true or false".into()),
        };
        let ios_version = match get("SIDECAR_HLTV_IOS_VERSION").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(raw) => Some(
                IosVersion::parse(raw.trim()).map_err(|e| format!("SIDECAR_HLTV_IOS_VERSION: {e}"))?,
            ),
        };
        Ok(Self {
            enabled,
            daily_budget: number(get, "SIDECAR_HLTV_DAILY_BUDGET", DEFAULT_DAILY_BUDGET.into(), 0..=5000)?
                as u32,
            concurrency: number(get, "SIDECAR_HLTV_CONCURRENCY", DEFAULT_CONCURRENCY as u64, 1..=4)?
                as usize,
            min_interval: Duration::from_secs(number(
                get,
                "SIDECAR_HLTV_MIN_INTERVAL_SECONDS",
                DEFAULT_MIN_INTERVAL_SECS,
                REMOTE_MIN_INTERVAL_SECS..=3600,
            )?),
            ios_version,
            telegram: TelegramAlertConfig::from_lookup(get)?,
        })
    }

    pub fn from_env() -> Result<Self> {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// The configured iOS version, or one picked from `seed`.
    pub fn ios_version_or(&self, seed: u64) -> IosVersion {
        self.ios_version.unwrap_or_else(|| IosVersion::from_seed(seed))
    }

    pub fn guard_config(&self, ios: IosVersion) -> Result<GuardConfig> {
        Ok(GuardConfig {
            daily_budget: self.daily_budget,
            concurrency: self.concurrency,
            min_interval: self.min_interval,
            policy: PathPolicy::MatchesAndRanking,
            user_agent: ios.user_agent()?,
        })
    }
}

/// The sidecar's `Clock` port seen by the shared crate.
pub struct ClockAdapter(pub Arc<dyn Clock>);
impl hltv_client::Clock for ClockAdapter {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0.now()
    }
}

/// The operator alert of a stop: an `error` line with what to do, and a
/// Telegram message when configured (sent in the background: a slow or failed
/// send never holds up the stop). The stop is also open in the database, which
/// `kallbet-ai health` reports.
#[derive(Default)]
pub struct OperatorAlert {
    pub telegram: Option<Arc<TelegramAlert>>,
}

impl OperatorAlert {
    pub fn new(settings: &HltvSettings) -> Self {
        Self {
            telegram: settings.telegram.clone().map(|c| Arc::new(TelegramAlert::new(c))),
        }
    }
}

/// The text the operator sees, in the log and from `kallbet-ai health`.
pub fn alert_text(stop: &StopRecord) -> String {
    format!(
        "{stop}. All HLTV requests are stopped (no retry). Check the server's access to HLTV, \
         then clear the stop with `kallbet-ai hltv clear-stop`."
    )
}

#[async_trait]
impl StopAlert for OperatorAlert {
    async fn stopped(&self, stop: &StopRecord) {
        tracing::error!(
            alert = "hltv_stop",
            status = stop.status,
            reason = %stop.reason,
            url = %stop.url,
            "{}",
            alert_text(stop)
        );
        if let Some(telegram) = &self.telegram {
            let (telegram, text) = (telegram.clone(), telegram::stop_message(stop));
            tokio::spawn(async move {
                telegram.send(&text).await;
            });
        }
    }
}

/// The guarded HLTV client of this sidecar and the batch runner over it.
pub struct HltvScheduler {
    client: Arc<GuardedClient>,
}

impl HltvScheduler {
    /// Production wiring: the impersonating transport (a build without
    /// `hltv-impersonate` fails here), the audit file's store and the
    /// operator alert.
    pub fn production(settings: &HltvSettings, audit: &Audit, clock: Arc<dyn Clock>) -> Result<Self> {
        let seed = clock.now().timestamp_nanos_opt().unwrap_or_default() as u64;
        let ios = settings.ios_version_or(seed);
        let http = hltv_client::build_transport(HLTV_ORIGIN, ios.major)?;
        Self::new(
            settings,
            ios,
            http,
            Arc::new(SqliteGuardStore::from_audit(audit)),
            Arc::new(OperatorAlert::new(settings)),
            clock,
            Arc::new(TokioPause),
        )
    }

    pub fn new(
        settings: &HltvSettings,
        ios: IosVersion,
        http: Arc<dyn HltvHttp>,
        store: Arc<dyn hltv_client::GuardStore>,
        alert: Arc<dyn StopAlert>,
        clock: Arc<dyn Clock>,
        pause: Arc<dyn Pause>,
    ) -> Result<Self> {
        let client = GuardedClient::new(
            settings.guard_config(ios)?,
            http,
            store,
            alert,
            Arc::new(ClockAdapter(clock)),
            pause,
        )?;
        Ok(Self {
            client: Arc::new(client),
        })
    }

    pub fn client(&self) -> Arc<GuardedClient> {
        self.client.clone()
    }

    /// Fetches `jobs` (`(url, job)`) under the budget, pacing and stop rule.
    pub async fn run<J: Send + Sync + 'static>(
        &self,
        jobs: Vec<(String, J)>,
        sink: Arc<dyn PageSink<J>>,
    ) -> BatchReport {
        hltv_client::run_batch(self.client.clone(), jobs, sink).await
    }

    pub async fn status(&self) -> Result<GuardStatus> {
        Ok(self.client.status().await?)
    }
}
