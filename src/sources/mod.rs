//! Data Source adapters (ADR-0001). Each adapter implements
//! [`crate::ports::MatchSource`] and is split into a pure parser (Seam 2,
//! tested on saved fixtures) and a thin fetch layer.

pub mod fallback;
pub mod hltv;
pub mod liquipedia;
pub mod pandascore;

/// The shared, guarded HLTV client (ticket #68, spec #67): every HLTV request
/// the server makes outside the headless-Chrome adapter goes through
/// `hltv_client::GuardedClient` (budget, pacing, stop rule). The
/// iOS-impersonating transport is the server's `hltv-impersonate` feature.
pub use hltv_client as guarded_hltv;
