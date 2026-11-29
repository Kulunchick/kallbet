//! [`GuardedClient`]: the one way to send a request to HLTV.
//!
//! Every request, redirect hops included, goes through the same steps:
//!
//! 1. the URL must be allowed by the [`PathPolicy`];
//! 2. no stop may be open, in memory or in the [`GuardStore`] (read before each
//!    request, so a stop recorded by another process is honoured and a stop
//!    the operator cleared lets requests resume without a restart);
//! 3. a connection slot is taken (at most `concurrency`), and the request waits
//!    until `min_interval` has passed since that slot's previous request;
//! 4. one request is charged against today's budget in the store (atomic),
//!    and refused when the budget is spent;
//! 5. the response is checked against the stop rule. The first 403, 429,
//!    `cf-mitigated` or challenge body records the stop in the store, cancels
//!    every waiting and in-flight request of this client and alerts the
//!    operator once. Nothing is retried.

use crate::{
    Clock,
    budget::utc_day,
    pacing::{Pause, REMOTE_MIN_INTERVAL_SECS, wait_before_next},
    stop::{StopRecord, stop_reason},
    transport::{HltvHttp, HttpResponse, TransportError},
    urls::{PathPolicy, resolve_same_origin_redirect, validate_url},
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Semaphore, watch};
use tracing::{error, info, warn};

/// Same-origin redirects followed after the first request.
pub const MAX_REDIRECTS: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardConfig {
    pub daily_budget: u32,
    pub concurrency: usize,
    pub min_interval: Duration,
    pub policy: PathPolicy,
    pub user_agent: String,
}

impl GuardConfig {
    pub fn check(&self) -> Result<(), String> {
        if self.concurrency == 0 {
            return Err("HLTV concurrency must be at least 1".into());
        }
        if self.min_interval < Duration::from_secs(REMOTE_MIN_INTERVAL_SECS) {
            return Err(format!(
                "HLTV min interval must be at least {REMOTE_MIN_INTERVAL_SECS} s"
            ));
        }
        if self.user_agent.trim().is_empty() {
            return Err("HLTV user agent is empty".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("HLTV guard store: {0}")]
pub struct StoreError(pub String);

/// Where the stop and the budget live (the sidecar's SQLite file in
/// production, [`crate::MemoryStore`] in tests).
#[async_trait]
pub trait GuardStore: Send + Sync {
    /// The stop the operator has not cleared yet, if any.
    async fn open_stop(&self) -> Result<Option<StopRecord>, StoreError>;
    async fn record_stop(&self, stop: &StopRecord) -> Result<(), StoreError>;
    /// Adds one request to `day` when fewer than `limit` were spent on it, and
    /// says whether it did. Must be atomic across connections and processes.
    async fn try_charge(&self, day: &str, limit: u32) -> Result<bool, StoreError>;
    async fn spent(&self, day: &str) -> Result<u32, StoreError>;
}

/// How the operator hears of a stop. Called once per stop.
#[async_trait]
pub trait StopAlert: Send + Sync {
    async fn stopped(&self, stop: &StopRecord);
}

/// The alert of last resort: an `error` log line.
pub struct LogAlert;

#[async_trait]
impl StopAlert for LogAlert {
    async fn stopped(&self, stop: &StopRecord) {
        error!(
            status = stop.status,
            reason = %stop.reason,
            url = %stop.url,
            "HLTV stop rule: all HLTV requests stopped until the operator clears the stop"
        );
    }
}

/// A response that did not trigger the stop rule. Any status other than 403
/// and 429 can arrive here (404, 5xx, a redirect past [`MAX_REDIRECTS`]); the
/// caller decides what it means. Nothing is retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub requested_url: String,
    pub final_url: String,
    pub status: u16,
    pub body: String,
    /// HTTP requests charged for this page (1 plus redirect hops).
    pub requests: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum GuardError {
    #[error("{0}")]
    Stopped(StopRecord),
    #[error("daily HLTV request budget reached ({spent}/{budget} for {day})")]
    BudgetExhausted { day: String, spent: u32, budget: u32 },
    #[error("disallowed HLTV URL: {0}")]
    Disallowed(String),
    #[error("HLTV redirect without Location (HTTP {0})")]
    BadRedirect(u16),
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardStatus {
    pub stop: Option<StopRecord>,
    pub day: String,
    pub spent_today: u32,
    pub daily_budget: u32,
}

struct StopState {
    current: Option<StopRecord>,
    /// The current stop is in the store, so its absence there later means the
    /// operator cleared it.
    persisted: bool,
}

pub struct GuardedClient {
    config: GuardConfig,
    http: Arc<dyn HltvHttp>,
    store: Arc<dyn GuardStore>,
    alert: Arc<dyn StopAlert>,
    clock: Arc<dyn Clock>,
    pause: Arc<dyn Pause>,
    permits: Semaphore,
    /// Start of each connection's previous request.
    slots: std::sync::Mutex<Vec<Option<DateTime<Utc>>>>,
    stop: tokio::sync::Mutex<StopState>,
    cancel: watch::Sender<Option<StopRecord>>,
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

impl GuardedClient {
    pub fn new(
        config: GuardConfig,
        http: Arc<dyn HltvHttp>,
        store: Arc<dyn GuardStore>,
        alert: Arc<dyn StopAlert>,
        clock: Arc<dyn Clock>,
        pause: Arc<dyn Pause>,
    ) -> Result<Self, String> {
        config.check()?;
        Ok(Self {
            permits: Semaphore::new(config.concurrency),
            slots: std::sync::Mutex::new(vec![None; config.concurrency]),
            config,
            http,
            store,
            alert,
            clock,
            pause,
            stop: tokio::sync::Mutex::new(StopState {
                current: None,
                persisted: false,
            }),
            cancel: watch::channel(None).0,
        })
    }

    pub fn config(&self) -> &GuardConfig {
        &self.config
    }

    pub async fn status(&self) -> Result<GuardStatus, StoreError> {
        let day = utc_day(self.clock.now());
        let stop = match self.store.open_stop().await? {
            Some(s) => Some(s),
            // A stop the store never got still holds in this process.
            None => {
                let state = self.stop.lock().await;
                state.current.clone().filter(|_| !state.persisted)
            }
        };
        Ok(GuardStatus {
            stop,
            spent_today: self.store.spent(&day).await?,
            day,
            daily_budget: self.config.daily_budget,
        })
    }

    /// GET `url` under every rule above.
    pub async fn fetch(&self, url: &str) -> Result<Page, GuardError> {
        validate_url(url, self.config.policy).map_err(GuardError::Disallowed)?;
        self.check_stop().await?;
        let _permit = tokio::select! {
            biased;
            stop = self.cancelled() => return Err(GuardError::Stopped(stop)),
            permit = self.permits.acquire() => permit.expect("the semaphore is never closed"),
        };
        let mut last = self.take_slot();
        let result = self.fetch_on_slot(url, &mut last).await;
        self.slots.lock().unwrap().push(last);
        result
    }

    /// The idle slot that sent least recently (an unused one first).
    fn take_slot(&self) -> Option<DateTime<Utc>> {
        let mut slots = self.slots.lock().unwrap();
        let idx = (0..slots.len())
            .min_by_key(|&i| slots[i])
            .expect("a permit guarantees an idle slot");
        slots.swap_remove(idx)
    }

    async fn fetch_on_slot(
        &self,
        url: &str,
        last: &mut Option<DateTime<Utc>>,
    ) -> Result<Page, GuardError> {
        let mut current = url.to_string();
        let mut requests = 0u32;
        let mut hop = 0u32;
        loop {
            if let Some(wait) = wait_before_next(*last, self.clock.now(), self.config.min_interval)
            {
                tokio::select! {
                    biased;
                    stop = self.cancelled() => return Err(GuardError::Stopped(stop)),
                    () = self.pause.sleep(wait) => {}
                }
            }
            self.check_stop().await?;
            let now = self.clock.now();
            let day = utc_day(now);
            if !self.store.try_charge(&day, self.config.daily_budget).await? {
                let spent = self.store.spent(&day).await?;
                return Err(GuardError::BudgetExhausted {
                    day,
                    spent,
                    budget: self.config.daily_budget,
                });
            }
            *last = Some(now);
            requests += 1;
            let resp = tokio::select! {
                biased;
                stop = self.cancelled() => return Err(GuardError::Stopped(stop)),
                resp = self.http.get(&current, &self.config.user_agent) => resp?,
            };
            if let Some(reason) = stop_reason(&resp) {
                let stop = self.trigger_stop(&current, &resp, reason).await;
                return Err(GuardError::Stopped(stop));
            }
            if hop < MAX_REDIRECTS && is_redirect(resp.status) {
                let location = resp
                    .location
                    .as_deref()
                    .ok_or(GuardError::BadRedirect(resp.status))?;
                current = resolve_same_origin_redirect(&current, location, self.config.policy)
                    .map_err(GuardError::Disallowed)?;
                hop += 1;
                continue;
            }
            return Ok(Page {
                requested_url: url.to_string(),
                final_url: current,
                status: resp.status,
                body: resp.body,
                requests,
            });
        }
    }

    /// Completes with the stop once one is open.
    async fn cancelled(&self) -> StopRecord {
        let mut rx = self.cancel.subscribe();
        let stop = rx.wait_for(Option::is_some).await.map(|s| s.clone());
        match stop {
            Ok(stop) => stop.expect("waited for Some"),
            // The sender lives as long as `self`.
            Err(_) => std::future::pending().await,
        }
    }

    async fn check_stop(&self) -> Result<(), GuardError> {
        let mut state = self.stop.lock().await;
        match self.store.open_stop().await {
            Ok(Some(stop)) => {
                if state.current.is_none() {
                    state.current = Some(stop.clone());
                    state.persisted = true;
                    self.cancel.send_replace(Some(stop.clone()));
                }
                Err(GuardError::Stopped(stop))
            }
            Ok(None) => {
                if let Some(stop) = &state.current {
                    if !state.persisted {
                        // The store never got it: stay stopped until restart.
                        return Err(GuardError::Stopped(stop.clone()));
                    }
                    info!("HLTV stop cleared by the operator; requests may resume");
                    state.current = None;
                    self.cancel.send_replace(None);
                }
                Ok(())
            }
            // Fail closed: without the store no request is sent.
            Err(e) => match &state.current {
                Some(stop) => Err(GuardError::Stopped(stop.clone())),
                None => Err(e.into()),
            },
        }
    }

    /// Records the first stop (later ones from sibling connections return it).
    async fn trigger_stop(&self, url: &str, resp: &HttpResponse, reason: String) -> StopRecord {
        let mut state = self.stop.lock().await;
        if let Some(existing) = &state.current {
            return existing.clone();
        }
        let stop = StopRecord {
            at: self.clock.now(),
            url: url.to_string(),
            status: resp.status,
            reason,
            body_sha256: hex::encode(Sha256::digest(resp.body.as_bytes())),
        };
        state.current = Some(stop.clone());
        state.persisted = false;
        self.cancel.send_replace(Some(stop.clone()));
        let persisted = self.store.record_stop(&stop).await;
        state.persisted = persisted.is_ok();
        drop(state);
        warn!(status = stop.status, reason = %stop.reason, url = %stop.url, "HLTV stop rule triggered");
        if let Err(e) = persisted {
            error!(error = %e, "could not persist the HLTV stop; this process stays stopped");
        }
        self.alert.stopped(&stop).await;
        stop
    }
}
