//! The shared HLTV transport (ticket #68, spec #67).
//!
//! One place holds every rule the operator set for talking to HLTV, so the
//! kallbet-ai sidecar (its research collector and its scheduled collectors) and
//! the KallBet server crate follow the same ones:
//!
//! - **Transport** ([`transport`]): the [`HltvHttp`] port. Remote HLTV goes
//!   only through the iOS-impersonating `wreq` client (feature `impersonate`,
//!   [`impersonate::WreqIosHttp`]); the plain `reqwest` client is for loopback
//!   stand-ins in tests. [`transport::build_transport`] enforces that.
//! - **User-Agent** ([`ua`]): the HLTV iOS app's, one iOS version per run.
//! - **Paths** ([`urls`]): `/matches/*` and, where allowed, the weekly team
//!   ranking `/ranking/teams*`. Never `/stats/*`, never a betting page.
//!   Redirects are followed by hand, same origin and same policy only.
//! - **Stop rule** ([`stop`]): the first HTTP 403, 429, `cf-mitigated` header
//!   or Cloudflare challenge body stops every request. No retry, no evasion.
//! - **Budget** ([`budget`]): a daily UTC request count, charged per HTTP
//!   request (each redirect hop too) before it is sent.
//! - **Pacing** ([`pacing`]): a minimum interval between two requests of one
//!   connection; `concurrency` connections at most.
//!
//! [`guard::GuardedClient`] puts them together over a [`guard::GuardStore`]
//! (where the stop and the budget are persisted, so a restart does not resume)
//! and a [`guard::StopAlert`] (how the operator hears about a stop).
//! [`batch::run_batch`] drains a queue of pages through it. Nothing here
//! touches the network in tests: the transport and the pause are ports.

pub mod batch;
pub mod budget;
pub mod guard;
#[cfg(feature = "impersonate")]
pub mod impersonate;
pub mod match_page;
pub mod memory;
pub mod pacing;
pub mod stop;
pub mod transport;
pub mod ua;
pub mod urls;

pub use batch::{BatchReport, PageSink, run_batch};
pub use budget::{DEFAULT_DAILY_BUDGET, DailyBudget, utc_day};
pub use guard::{
    GuardConfig, GuardError, GuardStatus, GuardStore, GuardedClient, LogAlert, Page, StopAlert,
    StoreError,
};
pub use memory::MemoryStore;
pub use pacing::{
    DEFAULT_CONCURRENCY, DEFAULT_MIN_INTERVAL_SECS, Pause, REMOTE_MIN_INTERVAL_SECS, TokioPause,
    wait_before_next,
};
pub use stop::{StopRecord, is_cloudflare_challenge, stop_reason};
pub use transport::{HltvHttp, HttpResponse, ReqwestHttp, TransportError, build_transport};
pub use ua::{IosVersion, ios_user_agent};
pub use urls::{PathPolicy, is_loopback_url, resolve_same_origin_redirect, validate_url};

use chrono::{DateTime, Utc};

/// The time source of this crate. The sidecar and the server each have their
/// own `Clock` port; they adapt it with a one-line impl.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// Wall-clock time, for production wiring.
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// True when this build carries the impersonating transport, i.e. it can talk
/// to the real HLTV at all.
pub const fn impersonation_available() -> bool {
    cfg!(feature = "impersonate")
}
