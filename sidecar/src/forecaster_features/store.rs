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

impl FeatureRows {
    /// Splits an answer into its history prefix (`results`, `hltv`,
    /// `ranking_weeks`, `rank_badges`) and the request's own rows (`market`,
    /// `vrs`, `pages`).
    pub fn split(mut self) -> (FeatureRows, FeatureRows) {
        let own = FeatureRows {
            market: std::mem::take(&mut self.market),
            vrs: std::mem::take(&mut self.vrs),
            pages: std::mem::take(&mut self.pages),
            ..FeatureRows::default()
        };
        (self, own)
    }
}

/// The rows of requests that share one cutoff (#74): the history prefix
/// once, and each request's own rows (`market`, `vrs`, `pages`; its history
/// fields empty), in request order.
#[derive(Debug, Clone, Default)]
pub struct FeatureBatch {
    pub history: FeatureRows,
    pub own: Vec<FeatureRows>,
}

/// Return the history prefix (including other teams for Elo), ranking weeks,
/// and request-oriented market, VRS and pre-match observations. Omit rows
/// whose finish is unknown. For historical results, LAN comes from the linked
/// HLTV record. Team strings in rows and requests are canonical team keys.
///
/// The history prefix depends on the cutoff alone; only the market, VRS and
/// page rows are the request's. [`Self::feature_batch`] and
/// [`Self::feature_own_rows`] use that to read the history once for many
/// requests; their defaults go through `feature_rows`.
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

    /// The rows of `requests`, which must share one cutoff: the history
    /// prefix once and each request's own rows. Equal to `feature_rows` of
    /// each request, split.
    async fn feature_batch(&self, requests: &[FeatureRequest]) -> Result<FeatureBatch, Self::Error> {
        let mut batch = FeatureBatch::default();
        for (i, request) in requests.iter().enumerate() {
            let (history, own) = self.feature_rows(request).await?.split();
            if i == 0 {
                batch.history = history;
            }
            batch.own.push(own);
        }
        Ok(batch)
    }

    /// Only the request's own rows (`market`, `vrs`, `pages`), for a caller
    /// that already holds the history prefix at the request's cutoff.
    async fn feature_own_rows(&self, request: &FeatureRequest) -> Result<FeatureRows, Self::Error> {
        Ok(self.feature_rows(request).await?.split().1)
    }
}
