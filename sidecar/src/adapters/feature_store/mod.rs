//! Ticket #69 (spec #67): the feature store of the opt-in forecaster.
//!
//! - `store`: `SqliteFeatureStore`, the `forecaster_features::store::FeatureStore`
//!   port over the sidecar's SQLite file (migration `6900_feature_store.sql`),
//!   with idempotent upserts.
//! - `hltv_pages`: what the forecaster reads from raw HLTV pages beyond the #36
//!   record (port of `kbml/hltv_html.py`); `records`: parsed sources to rows.
//! - `collect`: incremental collectors (PandaScore finished Matches; HLTV
//!   ranking, pre-match views and records through `HltvPageSource`, in
//!   production `GuardedPages` over the shared client of ticket #68).
//! - `backfill`: the one-time import of the research archive.
//! - `training`: the retrain job's training matrix and schedule (#71).
//! - `cli`: `kallbet-ai feature-store ...`.
//!
//! Nothing here is wired into the live bots: the default profile is unchanged.
pub mod backfill;
pub mod cli;
pub mod collect;
pub mod hltv_pages;
pub mod records;
pub mod store;
pub mod training;

pub use store::SqliteFeatureStore;
