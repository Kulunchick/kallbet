//! #74 follow-up (spec #67): the history prefix is read and prepared once per
//! cutoff (`FeatureContext`, `FeatureStore::feature_batch`,
//! `LiveForecaster::forecast_batch`), and many pairwise feature vectors are
//! computed from it. On the parity fixture (`tests/fixtures/forecaster`, all
//! 155 cases):
//!
//! - a context at a case's cutoff gives Python's features (1e-9, missing
//!   values identical), like the per-request path of #70 does;
//! - one context shared by every case at one cutoff gives, bit for bit, what
//!   the per-request path gives each case at that cutoff;
//! - `forecast_batch` gives, bit for bit, what `forecast` gives each request.
//!
//! The default run uses the history up to a few weeks before the shared
//! cutoff for the per-request side (each per-request call replays the whole
//! history, which a debug build cannot do 155 times). Full history, release:
//! `cargo test --release -p kallbet-ai --test feature_batch -- --ignored --nocapture`.
use async_trait::async_trait;
use flate2::read::GzDecoder;
use kallbet_ai::{
    Result,
    forecaster::live::{FeatureSource, LiveForecaster, Variant},
    forecaster_features::{
        FeatureContext, P3_ALL, P3_RW, p3_all, p3_rw,
        store::{FeatureBatch, FeatureRequest, FeatureRows, Observation, PageFacts, VrsEstimate},
    },
};
use serde::Deserialize;
use std::{collections::HashMap, io::Read, path::Path};

const DAY: i64 = 86_400_000_000;

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    history: FeatureRows,
    columns: Vec<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize, Clone)]
struct Case {
    request: FeatureRequest,
    market: Vec<Observation<f64>>,
    vrs: Vec<Observation<VrsEstimate>>,
    pages: Vec<Observation<PageFacts>>,
    expected: Vec<Option<f64>>,
}

fn fixture() -> Fixture {
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice()).read_to_end(&mut json).unwrap();
    serde_json::from_slice(&json).unwrap()
}

fn own_of(case: &Case) -> FeatureRows {
    FeatureRows {
        market: case.market.clone(),
        vrs: case.vrs.clone(),
        pages: case.pages.clone(),
        ..FeatureRows::default()
    }
}

fn rows_of(history: &FeatureRows, case: &Case) -> FeatureRows {
    let mut rows = history.clone();
    rows.market = case.market.clone();
    rows.vrs = case.vrs.clone();
    rows.pages = case.pages.clone();
    rows
}

fn bits(row: &[f64]) -> Vec<u64> {
    row.iter().map(|x| x.to_bits()).collect()
}

fn same_features(expected: &[Option<f64>], actual: &[f64], columns: &[&str], context: &str) {
    assert_eq!(expected.len(), actual.len());
    for ((expected, actual), column) in expected.iter().zip(actual).zip(columns) {
        match expected {
            Some(e) => assert!((e - actual).abs() <= 1e-9, "{context} {column}: Python {e}, Rust {actual}"),
            None => assert!(actual.is_nan(), "{context} {column}: Rust {actual}, Python missing"),
        }
    }
}

/// After the last row of the fixture: every case's own rows are visible.
fn shared_cutoff(fixture: &Fixture) -> i64 {
    let last = fixture.history.results.iter().map(|r| r.finished_at).max().unwrap();
    last + DAY
}

fn at(request: &FeatureRequest, cutoff: i64) -> FeatureRequest {
    FeatureRequest {
        cutoff,
        ..request.clone()
    }
}

/// The history from `days` before `cutoff` on (all of it with `None`).
fn recent(history: &FeatureRows, cutoff: i64, days: Option<i64>) -> FeatureRows {
    let mut rows = history.clone();
    if let Some(days) = days {
        let from = cutoff - days * DAY;
        rows.results.retain(|r| r.finished_at >= from);
        rows.hltv.retain(|r| r.finished_at >= from);
        rows.ranking_weeks.retain(|w| w.observed_at >= from);
        rows.rank_badges.retain(|b| b.observed_at >= from);
    }
    rows
}

// ---------------------------------------------------------------- against Python

fn python_parity(pick: impl Fn(usize) -> bool) {
    let Fixture { history, columns, cases } = fixture();
    assert_eq!(columns, P3_ALL);
    let rw: Vec<_> = P3_RW.iter().map(|n| columns.iter().position(|c| c == n).unwrap()).collect();
    let mut checked = 0;
    for (i, case) in cases.iter().enumerate().filter(|(i, _)| pick(*i)) {
        let context = FeatureContext::new(&history, case.request.cutoff);
        let own = own_of(case);
        let label = format!("case {i} {:?}", case.request);
        same_features(&case.expected, &context.p3_all(&case.request, &own), P3_ALL, &label);
        let expected: Vec<_> = rw.iter().map(|&k| case.expected[k]).collect();
        same_features(&expected, &context.p3_rw(&case.request, &own), P3_RW, &label);
        checked += 1;
    }
    eprintln!("{checked} cases equal Python through a prepared context");
}

/// Every hypothetical pairing and every 10th archived Match.
#[test]
fn a_context_at_the_case_cutoff_gives_the_python_features() {
    let cases = fixture().cases;
    python_parity(|i| cases[i].request.match_id.is_none() || i % 10 == 0);
}

#[test]
#[ignore = "slow in debug: all 155 cases; run in release, see the module doc"]
fn a_context_at_the_case_cutoff_gives_the_python_features_on_all_cases() {
    python_parity(|_| true);
}

// ---------------------------------------------------------------- one context, every case

fn shared_context(days: Option<i64>) {
    let fixture = fixture();
    let cutoff = shared_cutoff(&fixture);
    let history = recent(&fixture.history, cutoff, days);
    let started = std::time::Instant::now();
    let context = FeatureContext::new(&history, cutoff);
    let prepared = started.elapsed();
    let started = std::time::Instant::now();
    let shared: Vec<_> = fixture
        .cases
        .iter()
        .map(|case| {
            let request = at(&case.request, cutoff);
            (context.p3_rw(&request, &own_of(case)), context.p3_all(&request, &own_of(case)))
        })
        .collect();
    eprintln!(
        "context prepared in {prepared:?}; {} cases x (p3_rw + p3_all) from it in {:?}",
        fixture.cases.len(),
        started.elapsed()
    );
    for (i, (case, (rw, all))) in fixture.cases.iter().zip(&shared).enumerate() {
        let request = at(&case.request, cutoff);
        let rows = rows_of(&history, case);
        assert_eq!(bits(rw), bits(&p3_rw(&request, &rows)), "p3_rw case {i}");
        assert_eq!(bits(all), bits(&p3_all(&request, &rows)), "p3_all case {i}");
        assert_eq!(context.knows(&request.teams[0]), rows.results.iter().any(|r| r.finished_at < cutoff && r.teams.contains(&request.teams[0])));
    }
}

#[test]
fn one_context_gives_every_case_what_the_per_request_path_gives() {
    shared_context(Some(20));
}

#[test]
#[ignore = "slow in debug: 155 per-request passes over the whole history; run in release"]
fn one_context_gives_every_case_what_the_per_request_path_gives_on_the_full_history() {
    shared_context(None);
}

// ---------------------------------------------------------------- the forecaster's batch

/// A store with the fixture history and each case's own rows, by request.
struct CaseStore {
    history: FeatureRows,
    own: HashMap<String, FeatureRows>,
}

fn key(request: &FeatureRequest) -> String {
    format!("{:?}/{:?}/{:?}", request.match_id, request.teams, request.format)
}

#[async_trait]
impl FeatureSource for CaseStore {
    async fn rows(&self, request: &FeatureRequest) -> Result<FeatureRows> {
        let mut rows = self.history.clone();
        if let Some(own) = self.own.get(&key(request)) {
            rows.market = own.market.clone();
            rows.vrs = own.vrs.clone();
            rows.pages = own.pages.clone();
        }
        Ok(rows)
    }

    async fn batch(&self, requests: &[FeatureRequest]) -> Result<FeatureBatch> {
        Ok(FeatureBatch {
            history: self.history.clone(),
            own: requests
                .iter()
                .map(|r| self.own.get(&key(r)).cloned().unwrap_or_default())
                .collect(),
        })
    }
}

fn models() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster")
}

async fn forecaster_batch(days: Option<i64>) {
    let fixture = fixture();
    let cutoff = shared_cutoff(&fixture);
    let store = CaseStore {
        history: recent(&fixture.history, cutoff, days),
        own: fixture.cases.iter().map(|c| (key(&c.request), own_of(c))).collect(),
    };
    let requests: Vec<_> = fixture.cases.iter().map(|c| at(&c.request, cutoff)).collect();
    for variant in [Variant::LgbmExt, Variant::LogregExt, Variant::Ensemble] {
        let forecaster = LiveForecaster::load(variant, &models(), "s");
        let started = std::time::Instant::now();
        let batch = forecaster.forecast_batch(&store, &requests).await;
        eprintln!("{variant:?}: {} forecasts in one batch in {:?}", requests.len(), started.elapsed());
        let mut forecasts = 0;
        for (i, (request, got)) in requests.iter().zip(&batch).enumerate() {
            // The per-request path: the store's whole answer for the request.
            let one = forecaster.forecast_rows(request, &store.rows(request).await.unwrap());
            match (got, &one) {
                (Ok(a), Ok(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits(), "{variant:?} case {i}");
                    forecasts += 1;
                }
                (a, b) => assert_eq!(a, b, "{variant:?} case {i}"),
            }
        }
        eprintln!("{variant:?}: {forecasts} forecasts and {} fallbacks equal", requests.len() - forecasts);
        assert!(forecasts > 0, "{variant:?}");
    }
    // Requests at several cutoffs: one history read per cutoff, same answers.
    let forecaster = LiveForecaster::load(Variant::LgbmExt, &models(), "s");
    let mixed: Vec<_> = requests
        .iter()
        .take(12)
        .enumerate()
        .map(|(i, r)| at(r, cutoff - (i as i64 % 3) * DAY))
        .collect();
    let batch = forecaster.forecast_batch(&store, &mixed).await;
    for (request, got) in mixed.iter().zip(batch) {
        assert_eq!(got, forecaster.forecast(&store, request).await);
    }
}

#[tokio::test]
async fn forecast_batch_gives_what_each_request_gives_alone() {
    forecaster_batch(Some(20)).await;
}

#[tokio::test]
#[ignore = "slow in debug: the whole history per request; run in release"]
async fn forecast_batch_gives_what_each_request_gives_alone_on_the_full_history() {
    forecaster_batch(None).await;
}
