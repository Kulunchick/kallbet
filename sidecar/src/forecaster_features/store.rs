//! Inputs to the forecaster. Adapters return source rows for a request; the
//! feature engine enforces strict cutoff visibility independently of SQL.

use serde::{Deserialize, Serialize};

use crate::Format;

/// UTC microseconds, matching the reference feature timeline.
pub type Timestamp = i64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureRequest {
    /// The Match id: live, the KallBet Match id (HLTV's match id, or a
    /// negative local id); in research replays, PandaScore's. No id for a
    /// hypothetical pairing.
    pub match_id: Option<i64>,
    pub cutoff: Timestamp,
    pub teams: [String; 2],
    pub format: Format,
    pub tier: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultRow {
    pub match_id: i64,
    pub finished_at: Timestamp,
    pub cutoff: Timestamp,
    pub teams: [String; 2],
    pub a_won: bool,
    pub scores: Option<[i32; 2]>,
    pub lan: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayedMap {
    pub name: String,
    pub a_won: bool,
    pub scores: Option<[i32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HltvRecord {
    /// Linked PandaScore Match id and its known finish.
    pub match_id: i64,
    pub finished_at: Timestamp,
    pub teams: [String; 2],
    pub maps: Vec<PlayedMap>,
    /// Parsed historical page facts in kbml hltv_data record shape.
    #[serde(default)]
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation<T> {
    pub observed_at: Timestamp,
    pub value: T,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankingEntry {
    pub id: i64,
    pub key: String,
    pub rank: u32,
    pub points: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VrsEstimate {
    pub series_p: f64,
    pub points: [i32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageFacts {
    pub match_id: i64,
    pub team_ids: [i64; 2],
    pub lan: Option<bool>,
    /// Pre-match fields in kbml hltv_data shape, oriented to the request.
    /// Use the time the projection was observable. Past-form and head-to-head
    /// panels may contain only earlier finished Matches, excluding this Match.
    #[serde(default)]
    pub details: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeatureRows {
    pub results: Vec<ResultRow>,
    pub hltv: Vec<HltvRecord>,
    pub ranking_weeks: Vec<Observation<Vec<RankingEntry>>>,
    /// Dated rank badges by team key, independent of weekly world ranking pages.
    pub rank_badges: Vec<Observation<(String, u32)>>,
    /// Series probabilities from the market adapter's selected source, for team A.
    pub market: Vec<Observation<f64>>,
    /// Series estimates for the request's team order and format.
    pub vrs: Vec<Observation<VrsEstimate>>,
    pub pages: Vec<Observation<PageFacts>>,
}

/// Return the history prefix (including other teams for Elo), ranking weeks,
/// and request-oriented market, VRS and pre-match observations. Omit rows
/// whose finish is unknown. For historical results, LAN comes from the linked
/// HLTV record. Team strings in rows and requests are canonical team keys.
#[async_trait::async_trait]
pub trait FeatureStore: Send + Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    async fn feature_rows(&self, request: &FeatureRequest) -> Result<FeatureRows, Self::Error>;

    /// Keeps a live market quote for the request's Match (series probability
    /// for `request.teams[0]`, observed at `quote.observed_at`), so that this
    /// and later requests read it like any stored row, visible only to
    /// cutoffs after it. `Ok(false)`: this store does not keep them.
    async fn record_market(
        &self,
        _request: &FeatureRequest,
        _quote: &Observation<f64>,
        _source: &str,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }

    /// The Event tier (`s`, `a`, `b`, `c`, ...) of the Match `teams` play
    /// around `start` (Scheduled Start, UTC microseconds), when the store
    /// knows it (PandaScore's tournament tier).
    async fn event_tier(
        &self,
        _teams: &[String; 2],
        _start: Timestamp,
    ) -> Result<Option<String>, Self::Error> {
        Ok(None)
    }
}
