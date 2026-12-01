//! The calibrated forecaster on a live bot (#72): the opt-in `Forecaster`
//! policy. Features come through the [`FeatureStore`] port as of the Match
//! cutoff (rows finished strictly before it), the exported model files give
//! P(team A wins), and the Rationale states that calibrated percentage with
//! the model's name and version (its training cutoff). When the forecaster
//! cannot predict a Match, the anchor decides and the Rationale says why:
//! missing inputs, no model file, or a model whose feature order differs from
//! the code's.
//!
//! The models come from a directory the retrain job (#71) publishes into
//! ([`super::models`]): the newest version that loads, re-read on change by
//! [`LiveForecaster::refresh`] (every tick), keeping the model in use when a
//! new one fails to load.
//!
//! [`LiveForecaster::pairwise`] is the Pick'em hook (#74): P(A beats B) for
//! any two teams and a format at a cutoff, a hypothetical pairing (no Match
//! page, so page features take the missing-data path).

use super::{Forecaster, LGBM, LOGREG, LoadError, LoadProblem, models};
use crate::adapters::lab::MatchView;
use crate::catchup::{Calibration, Input, ProbabilityInput};
use crate::forecaster_features::FeatureContext;
use crate::forecaster_features::store::{
    FeatureBatch, FeatureRequest, FeatureRows, FeatureStore, Observation,
};
use crate::promotion::Live;
use crate::team_names::team_key;
use crate::*;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Which forecaster a bot runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Variant {
    /// LightGBM on `p3_all`.
    #[serde(rename = "lgbm-ext")]
    LgbmExt,
    /// Logistic regression on `p3_rw`.
    #[serde(rename = "logreg-ext")]
    LogregExt,
    /// Both, averaged 0.5/0.5 in logit.
    #[serde(rename = "ensemble")]
    Ensemble,
}

impl Variant {
    pub fn label(self) -> &'static str {
        match self {
            Self::LgbmExt => LGBM,
            Self::LogregExt => LOGREG,
            Self::Ensemble => "ensemble",
        }
    }

    /// The model files it reads, by forecaster name.
    pub fn models(self) -> &'static [&'static str] {
        match self {
            Self::LgbmExt => &[LGBM],
            Self::LogregExt => &[LOGREG],
            Self::Ensemble => &[LGBM, LOGREG],
        }
    }
}

/// Why the forecaster gave no probability, so the anchor decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// The feature store gave nothing usable for the Match (detail in English).
    MissingInputs(String),
    /// A model file is not there.
    NoModelFile(String),
    /// A model's feature order differs from the code's.
    FeatureOrder(String),
    /// A model file is there but could not be used.
    InvalidModel(String),
}

impl Fallback {
    pub fn detail(&self) -> &str {
        match self {
            Self::MissingInputs(d)
            | Self::NoModelFile(d)
            | Self::FeatureOrder(d)
            | Self::InvalidModel(d) => d,
        }
    }

    /// The reason's short key, as the monitoring log records it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::MissingInputs(_) => "missing_inputs",
            Self::NoModelFile(_) => "no_model_file",
            Self::FeatureOrder(_) => "feature_order",
            Self::InvalidModel(_) => "invalid_model",
        }
    }

    /// The reason in the three interface languages (en, ru, uk).
    pub fn localized(&self) -> [&'static str; 3] {
        match self {
            Self::MissingInputs(_) => [
                "missing inputs",
                "не хватает входных данных",
                "бракує вхідних даних",
            ],
            Self::NoModelFile(_) => ["no model file", "нет файла модели", "немає файлу моделі"],
            Self::FeatureOrder(_) => [
                "the model's feature order differs from the code's",
                "порядок признаков модели не совпадает с кодом",
                "порядок ознак моделі не збігається з кодом",
            ],
            Self::InvalidModel(_) => [
                "the model file is invalid",
                "файл модели недействителен",
                "файл моделі недійсний",
            ],
        }
    }
}

impl std::fmt::Display for Fallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.localized()[0], self.detail())
    }
}

/// The feature store as an object: any [`FeatureStore`] is one.
#[async_trait::async_trait]
pub trait FeatureSource: Send + Sync {
    async fn rows(&self, request: &FeatureRequest) -> Result<FeatureRows>;
    /// [`FeatureStore::record_market`]; by default nothing is kept.
    async fn record_market(
        &self,
        _request: &FeatureRequest,
        _quote: &Observation<f64>,
        _source: &str,
    ) -> Result<bool> {
        Ok(false)
    }
    /// [`FeatureStore::event_tier`]; by default unknown.
    async fn event_tier(&self, _teams: &[String; 2], _start: i64) -> Result<Option<String>> {
        Ok(None)
    }

    /// [`FeatureStore::feature_batch`]: requests sharing one cutoff, the
    /// history once.
    async fn batch(&self, requests: &[FeatureRequest]) -> Result<FeatureBatch> {
        let mut batch = FeatureBatch::default();
        for (i, request) in requests.iter().enumerate() {
            let (history, own) = self.rows(request).await?.split();
            if i == 0 {
                batch.history = history;
            }
            batch.own.push(own);
        }
        Ok(batch)
    }

    /// [`FeatureStore::feature_own_rows`]: only the request's own rows.
    async fn own_rows(&self, request: &FeatureRequest) -> Result<FeatureRows> {
        Ok(self.rows(request).await?.split().1)
    }
}

#[async_trait::async_trait]
impl<S: FeatureStore> FeatureSource for S {
    async fn rows(&self, request: &FeatureRequest) -> Result<FeatureRows> {
        Ok(self.feature_rows(request).await?)
    }
    async fn record_market(
        &self,
        request: &FeatureRequest,
        quote: &Observation<f64>,
        source: &str,
    ) -> Result<bool> {
        Ok(FeatureStore::record_market(self, request, quote, source).await?)
    }
    async fn event_tier(&self, teams: &[String; 2], start: i64) -> Result<Option<String>> {
        Ok(FeatureStore::event_tier(self, teams, start).await?)
    }

    async fn batch(&self, requests: &[FeatureRequest]) -> Result<FeatureBatch> {
        Ok(self.feature_batch(requests).await?)
    }

    async fn own_rows(&self, request: &FeatureRequest) -> Result<FeatureRows> {
        Ok(self.feature_own_rows(request).await?)
    }
}

/// The store of a sidecar without a `Forecaster` bot: it has no rows, so a
/// Match would fall back to the anchor with "missing inputs".
pub struct NoFeatureStore;

#[derive(Debug, thiserror::Error)]
#[error("no feature store is configured")]
pub struct NotConfigured;

#[async_trait::async_trait]
impl FeatureStore for NoFeatureStore {
    type Error = NotConfigured;

    async fn feature_rows(&self, _: &FeatureRequest) -> Result<FeatureRows, NotConfigured> {
        Err(NotConfigured)
    }
}

/// A bot's forecaster: its variant, and its models or why they did not load.
/// The models are re-read when the models directory changes
/// ([`Self::refresh`]); a model that fails to load then keeps the one in use.
pub struct LiveForecaster {
    variant: Variant,
    /// Event tier of the Leagues' Matches (`s`, `a`, `b`, `c`): the Match list
    /// does not carry it.
    tier: String,
    dir: PathBuf,
    state: RwLock<Arc<Models>>,
    /// The feature context of the latest cutoff asked for (#74): a tick's
    /// Matches share the tick's instant, so the history prefix is prepared
    /// once per tick, not once per Match.
    context: std::sync::Mutex<Option<CachedContext>>,
}

/// What a bot's forecaster has loaded: one model per name of the variant.
struct Models {
    /// The models in [`Variant::models`] order, or why the anchor decides.
    models: std::result::Result<Vec<Arc<Forecaster>>, Fallback>,
    /// Per name: the loaded model, or why there is none.
    each: Vec<std::result::Result<Arc<Forecaster>, Fallback>>,
    /// `variant/<model identities>`, recorded in the dossier.
    identity: String,
    /// Newer files passed over, and models kept after a failed reload.
    notes: Vec<String>,
    fingerprint: String,
}

/// A prepared history prefix: its store (by address) and cutoff.
struct CachedContext {
    store: usize,
    context: std::sync::Arc<FeatureContext>,
}

fn store_id(store: &dyn FeatureSource) -> usize {
    store as *const dyn FeatureSource as *const () as usize
}

/// One forecast: the forecaster's probability for team A, or why there is none.
pub type Forecast = std::result::Result<f64, Fallback>;

/// What a bot decides one Match from.
pub struct Outcome {
    /// The probability the pick uses: the forecaster's, or the anchor's.
    pub live: Live,
    /// Why the anchor decided, when it did.
    pub fallback: Option<Fallback>,
}

const MAX_DETAIL: usize = 300;

fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_DETAIL) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

fn logit(p: f64) -> f64 {
    (p / (1.0 - p)).ln()
}

fn fallback(e: LoadError) -> Fallback {
    let detail = e.message;
    match e.problem {
        LoadProblem::NoModelFile => Fallback::NoModelFile(detail),
        LoadProblem::FeatureOrder => Fallback::FeatureOrder(detail),
        LoadProblem::Invalid => Fallback::InvalidModel(detail),
    }
}

impl Models {
    /// Reads the newest valid model of each name; where none loads and
    /// `previous` holds one, keeps it.
    fn read(variant: Variant, dir: &Path, previous: Option<&Models>) -> Self {
        let fingerprint = models::fingerprint(dir, variant.models());
        let mut notes = vec![];
        let each: Vec<_> = variant
            .models()
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let loaded = models::load_newest(dir, name);
                for e in &loaded.rejected {
                    notes.push(format!("passed over: {e}"));
                }
                match (loaded.model, previous.map(|p| &p.each[i])) {
                    (Ok(model), _) => Ok(Arc::new(model)),
                    (Err(e), Some(Ok(kept))) => {
                        notes.push(format!("kept {}: {e}", kept.identity()));
                        Ok(kept.clone())
                    }
                    (Err(e), _) => Err(fallback(e)),
                }
            })
            .collect();
        let models: std::result::Result<Vec<_>, _> = each.iter().cloned().collect();
        let identity = match &models {
            Ok(models) => format!(
                "{}/{}",
                variant.label(),
                models
                    .iter()
                    .map(|m| m.identity())
                    .collect::<Vec<_>>()
                    .join("+")
            ),
            Err(_) => format!("{}/unavailable", variant.label()),
        };
        Self {
            models,
            each,
            identity,
            notes,
            fingerprint,
        }
    }
}

impl LiveForecaster {
    /// Reads the variant's newest valid models from `dir` ([`models`]:
    /// `<dir>/<name>/<version>/`, or a flat `<dir>/lgbm-ext.json`,
    /// `<dir>/logreg-ext.json`). A model that does not load is not a
    /// start-up error: the bot then decides every Match from the anchor and
    /// says why.
    pub fn load(variant: Variant, dir: &Path, tier: &str) -> Self {
        let models = Models::read(variant, dir, None);
        let forecaster = Self {
            variant,
            tier: tier.to_owned(),
            dir: dir.to_owned(),
            state: RwLock::new(Arc::new(models)),
            context: Default::default(),
        };
        forecaster.log(None);
        forecaster
    }

    fn current(&self) -> Arc<Models> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn log(&self, before: Option<&str>) {
        let now = self.current();
        let variant = self.variant.label();
        for note in &now.notes {
            tracing::warn!(variant, dir = %self.dir.display(), note = %note, "forecaster model file not used");
        }
        match &now.models {
            Err(why) => {
                tracing::warn!(variant, reason = %why, "forecaster model not loaded; the anchor will decide")
            }
            Ok(_) if before != Some(now.identity.as_str()) => {
                tracing::info!(variant, model = %now.identity, previous = ?before, "forecaster model loaded")
            }
            Ok(_) => {}
        }
    }

    /// Re-reads the models when the directory changed since the last read
    /// (a publish, a removal, a rewrite). A name whose new files do not load
    /// keeps the model in use, and the reason is logged and kept in
    /// [`Self::notes`]. Returns whether the models in use changed.
    pub fn refresh(&self) -> bool {
        let before = self.current();
        if models::fingerprint(&self.dir, self.variant.models()) == before.fingerprint {
            return false;
        }
        let after = Models::read(self.variant, &self.dir, Some(&before));
        let changed = after.identity != before.identity;
        *self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(after);
        self.log(Some(&before.identity));
        changed
    }

    /// `variant/<model identities>` (or `variant/unavailable`), recorded in the dossier.
    pub fn identity(&self) -> String {
        self.current().identity.clone()
    }

    /// Why newer model files were passed over or a model was kept after a
    /// failed reload (empty when the newest files are in use).
    pub fn notes(&self) -> Vec<String> {
        self.current().notes.clone()
    }

    /// The models in use, in [`Variant::models`] order.
    pub fn models(&self) -> std::result::Result<Vec<Arc<Forecaster>>, Fallback> {
        self.current().models.clone()
    }

    pub fn variant(&self) -> Variant {
        self.variant
    }

    /// The model's version: its training cutoff (each model's, if they differ).
    pub fn version(&self) -> Option<String> {
        let models = self.models().ok()?;
        let mut dates: Vec<String> = models
            .iter()
            .map(|m| m.cutoff().format("%Y-%m-%d").to_string())
            .collect();
        dates.dedup();
        Some(dates.join(" / "))
    }

    /// What the Rationale names: the variant and its version.
    pub fn label(&self) -> String {
        let name = match self.variant {
            Variant::Ensemble => format!("ensemble ({LGBM} + {LOGREG})"),
            v => v.label().to_owned(),
        };
        match self.version() {
            Some(version) => format!("{name} {version}"),
            None => name,
        }
    }

    /// P(team A wins) for a request, from rows the store gives for it. Pure:
    /// the feature computation reads only rows observed strictly before the
    /// request's cutoff.
    pub fn forecast_rows(&self, request: &FeatureRequest, rows: &FeatureRows) -> Forecast {
        self.models()?;
        self.forecast_with(&FeatureContext::new(rows, request.cutoff), request, rows)
    }

    /// [`Self::forecast_rows`] from a prepared history prefix (`context`, at
    /// the request's cutoff) and the request's own rows (`own`: market, VRS,
    /// pages). Equal to `forecast_rows` on the whole answer.
    pub fn forecast_with(
        &self,
        context: &FeatureContext,
        request: &FeatureRequest,
        own: &FeatureRows,
    ) -> Forecast {
        let models = self.models()?;
        for team in &request.teams {
            if !context.knows(team) {
                return Err(Fallback::MissingInputs(format!(
                    "the feature store has no finished Match of {team} before the cutoff"
                )));
            }
        }
        let mut ps = Vec::with_capacity(models.len());
        for model in &models {
            let row = match model.name() {
                LGBM => context.p3_all(request, own),
                _ => context.p3_rw(request, own),
            };
            if model.name() == LOGREG
                && let Some(i) = row.iter().position(|x| !x.is_finite())
            {
                return Err(Fallback::MissingInputs(format!(
                    "feature {} has no value",
                    model.features()[i].name
                )));
            }
            let p = model
                .predict(&row)
                .map_err(|e| Fallback::MissingInputs(e.to_string()))?;
            ps.push(p.symmetric);
        }
        Ok(match ps.as_slice() {
            [p] => *p,
            many => {
                let z = many.iter().map(|&p| logit(p)).sum::<f64>() / many.len() as f64;
                1.0 / (1.0 + (-z).exp())
            }
        })
    }

    /// The feature context at `request`'s cutoff and the request's own rows,
    /// the store's history read once and prepared. With `cache`, the context
    /// last prepared from the same store at the same cutoff is reused (a tick).
    async fn context_for(
        &self,
        store: &dyn FeatureSource,
        request: &FeatureRequest,
        cache: bool,
    ) -> Result<(std::sync::Arc<FeatureContext>, FeatureRows)> {
        let id = store_id(store);
        let cached = cache
            .then(|| {
                self.context.lock().ok().and_then(|c| {
                    c.as_ref()
                        .filter(|c| c.store == id && c.context.cutoff() == request.cutoff)
                        .map(|c| c.context.clone())
                })
            })
            .flatten();
        if let Some(context) = cached {
            return Ok((context, store.own_rows(request).await?));
        }
        let mut batch = store.batch(std::slice::from_ref(request)).await?;
        let own = batch.own.pop().unwrap_or_default();
        let context = std::sync::Arc::new(FeatureContext::new(&batch.history, request.cutoff));
        if cache && let Ok(mut c) = self.context.lock() {
            *c = Some(CachedContext {
                store: id,
                context: context.clone(),
            });
        }
        Ok((context, own))
    }

    /// [`Self::forecast_rows`] with the rows the store gives.
    pub async fn forecast(&self, store: &dyn FeatureSource, request: &FeatureRequest) -> Forecast {
        self.models()?;
        match self.context_for(store, request, false).await {
            Ok((context, own)) => self.forecast_with(&context, request, &own),
            Err(e) => Err(Fallback::MissingInputs(format!("feature store: {e}"))),
        }
    }

    /// Forecasts for many requests (#74: the Pick'em matrix): the store is
    /// asked once per distinct cutoff for the history prefix
    /// ([`FeatureSource::batch`]), which is prepared once; each request then
    /// costs only its own rows. Equal to [`Self::forecast`] of each request.
    pub async fn forecast_batch(
        &self,
        store: &dyn FeatureSource,
        requests: &[FeatureRequest],
    ) -> Vec<Forecast> {
        if let Err(why) = self.models() {
            return vec![Err(why); requests.len()];
        }
        let mut out: Vec<Option<Forecast>> = vec![None; requests.len()];
        let mut cutoffs: Vec<i64> = requests.iter().map(|r| r.cutoff).collect();
        cutoffs.sort_unstable();
        cutoffs.dedup();
        for cutoff in cutoffs {
            let (index, group): (Vec<usize>, Vec<FeatureRequest>) = requests
                .iter()
                .enumerate()
                .filter(|(_, r)| r.cutoff == cutoff)
                .map(|(i, r)| (i, r.clone()))
                .unzip();
            match store.batch(&group).await {
                Ok(batch) => {
                    let context = FeatureContext::new(&batch.history, cutoff);
                    for ((i, request), own) in index.into_iter().zip(&group).zip(&batch.own) {
                        out[i] = Some(self.forecast_with(&context, request, own));
                    }
                }
                Err(e) => {
                    for i in index {
                        out[i] = Some(Err(Fallback::MissingInputs(format!("feature store: {e}"))));
                    }
                }
            }
        }
        out.into_iter()
            .map(|f| f.expect("every request is in one cutoff group"))
            .collect()
    }

    /// The request for a live Match at `cutoff` (the decision instant).
    pub fn request(&self, game: &Match, cutoff: Instant) -> FeatureRequest {
        FeatureRequest {
            match_id: Some(game.id),
            cutoff: cutoff.timestamp_micros(),
            teams: [team_key(&game.team_a.name), team_key(&game.team_b.name)],
            format: game.format,
            tier: Some(self.tier.clone()),
        }
    }

    /// The forecaster's probability for a live Match. The live market quote,
    /// when the Odds Source gave one, is the newest market observation.
    pub async fn forecast_match(
        &self,
        store: &dyn FeatureSource,
        game: &Match,
        cutoff: Instant,
        market: Option<&AsOf<f64>>,
    ) -> Result<Forecast> {
        if let Err(why) = self.models() {
            return Ok(Err(why));
        }
        let mut request = self.request(game, cutoff);
        // The Event tier as PandaScore lists it, else the bot's configured one.
        let start = game
            .scheduled_start
            .unwrap_or(cutoff + crate::HARD_LOCK_LEAD)
            .timestamp_micros();
        match store.event_tier(&request.teams, start).await {
            Ok(Some(tier)) => request.tier = Some(tier),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "event tier not read; the configured tier is used")
            }
        }
        // The live quote is kept in the store first, so the features read it
        // as any other row (only rows observed strictly before the cutoff).
        let quote = match market {
            Some(q) => Some(Observation {
                observed_at: q.observed_at().timestamp_micros(),
                value: *q.at(cutoff)?,
            }),
            None => None,
        };
        let mut kept = false;
        if let Some(quote) = &quote {
            match store.record_market(&request, quote, "live").await {
                Ok(k) => kept = k,
                Err(e) => {
                    tracing::warn!(error = %e, "live market quote not kept in the feature store")
                }
            }
        }
        let (context, mut own) = match self.context_for(store, &request, true).await {
            Ok(found) => found,
            Err(e) => {
                return Ok(Err(Fallback::MissingInputs(format!("feature store: {e}"))));
            }
        };
        if let Some(quote) = quote.filter(|_| !kept) {
            own.market.push(quote);
        }
        Ok(self.forecast_with(&context, &request, &own))
    }

    /// The Pick'em hook (#74): P(`teams[0]` beats `teams[1]`) in `format` as of
    /// `cutoff`, for a pairing that may never be scheduled. Team names are
    /// matched by their key.
    pub async fn pairwise(
        &self,
        store: &dyn FeatureSource,
        teams: [&str; 2],
        format: Format,
        cutoff: Instant,
    ) -> Forecast {
        self.forecast(store, &self.pairwise_request(teams, format, cutoff))
            .await
    }

    /// The request [`Self::pairwise`] makes: no Match id, teams by key.
    pub fn pairwise_request(
        &self,
        teams: [&str; 2],
        format: Format,
        cutoff: Instant,
    ) -> FeatureRequest {
        FeatureRequest {
            match_id: None,
            cutoff: cutoff.timestamp_micros(),
            teams: teams.map(team_key),
            format,
            tier: Some(self.tier.clone()),
        }
    }

    /// Why no forecast is possible at all (the models did not load).
    pub fn unavailable(&self) -> Option<Fallback> {
        self.current().models.as_ref().err().cloned()
    }

    /// The probability a live bot decides `view`'s Match from: the
    /// forecaster's, or the anchor's with the reason.
    pub async fn live(&self, store: &dyn FeatureSource, view: &MatchView) -> Result<Outcome> {
        let forecast = self
            .forecast_match(store, &view.game, view.cutoff, view.market.as_ref())
            .await?;
        Ok(match forecast {
            Ok(p) => Outcome {
                live: Live {
                    probability: Some(p),
                    available: true,
                    reason: None,
                },
                fallback: None,
            },
            Err(why) => Outcome {
                live: Live {
                    probability: view.anchor()?,
                    available: false,
                    reason: Some(why.to_string()),
                },
                fallback: Some(why),
            },
        })
    }

    /// The Prediction and its Rationale in the three interface languages: the
    /// calibrated percentage with the model's name and version, or why the
    /// anchor decided.
    pub fn prediction(
        &self,
        view: &MatchView,
        outcome: &Outcome,
        tier: Tier,
    ) -> Result<Option<Prediction>> {
        let Some(p) = outcome.live.probability else {
            return Ok(None);
        };
        let a = p >= 0.5;
        let (team, p_win) = if a {
            (&view.game.team_a, p)
        } else {
            (&view.game.team_b, 1.0 - p)
        };
        let name = &team.name;
        let percent = format!("{:.1}%", p_win * 100.0);
        let percent_comma = percent.replace('.', ",");
        let label = self.label();
        let summary = match &outcome.fallback {
            None => json!({
                "en": format!("Calibrated forecaster {label} (trained on Matches finished before that date): {name} wins with {percent}."),
                "ru": format!("Калиброванный прогноз {label} (обучен на Матчах, завершённых до этой даты): {name} побеждает с вероятностью {percent_comma}."),
                "uk": format!("Калібрований прогноз {label} (навчений на Матчах, завершених до цієї дати): {name} перемагає з імовірністю {percent_comma}."),
            }),
            Some(why) => {
                let [en, ru, uk] = why.localized();
                let detail = shorten(why.detail());
                json!({
                    "en": format!("No forecast from {label} ({en}: {detail}): the anchor decided, {name} {percent}."),
                    "ru": format!("Нет прогноза {label} ({ru}): решила базовая оценка, {name} {percent_comma}."),
                    "uk": format!("Немає прогнозу {label} ({uk}): вирішила базова оцінка, {name} {percent_comma}."),
                })
            }
        };
        Ok(Some(Prediction {
            score: None,
            mvp_player_id: None,
            team_id: team.id,
            rationale: json!({
                "summary": summary,
                "p_win": p_win,
                "override_market": view.market()?.is_some_and(|m| (m >= 0.5) != a),
                "preliminary": tier == Tier::Draft,
                "factors": [],
            }),
        }))
    }
}

/// The DP catch-up's probability from the forecaster (#73's port): a
/// forecast is `Calibrated`; the anchor in its place is `RawAnchor`, which
/// the DP refuses unless the bot allows it.
pub struct ForecasterInput<'a> {
    pub forecaster: &'a LiveForecaster,
    pub store: &'a dyn FeatureSource,
    pub odds: &'a dyn OddsSource,
    pub signal: &'a dyn SignalEstimator,
    pub clock: &'a dyn Clock,
}

#[async_trait::async_trait]
impl ProbabilityInput for ForecasterInput<'_> {
    async fn input(&self, game: &Match, now: Instant) -> Result<Option<Input>> {
        let (now, market) = self
            .odds
            .live_quote(game, now, Tier::Draft, self.clock)
            .await?;
        let signal = self.signal.signal(game, now).await?;
        let view = MatchView::live(game.clone(), now, signal, market);
        let outcome = self.forecaster.live(self.store, &view).await?;
        Ok(input(&outcome.live, view.anchor()?))
    }
}

/// The DP's input for a probability a live bot decided from.
pub(crate) fn input(live: &Live, anchor: Option<f64>) -> Option<Input> {
    Some(Input {
        p: live.probability?,
        anchor,
        calibration: if live.available {
            Calibration::Calibrated
        } else {
            Calibration::RawAnchor
        },
    })
}
