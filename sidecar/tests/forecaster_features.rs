use std::convert::Infallible;
use std::io::Read;

use flate2::read::GzDecoder;
use kallbet_ai::forecaster::{Forecaster, LGBM, LOGREG, expected_features};
use kallbet_ai::forecaster_features::store::{
    FeatureRequest, FeatureRows, FeatureStore, HltvRecord, Observation, PageFacts, PlayedMap,
    ResultRow, VrsEstimate,
};
use kallbet_ai::forecaster_features::{P3_ALL, P3_RW, compute_all, p3_all, p3_rw};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    history: FeatureRows,
    columns: Vec<String>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    request: FeatureRequest,
    market: Vec<Observation<f64>>,
    vrs: Vec<Observation<VrsEstimate>>,
    pages: Vec<Observation<PageFacts>>,
    expected: Vec<Option<f64>>,
}

impl Fixture {
    fn load() -> Self {
        let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
        let mut json = Vec::new();
        GzDecoder::new(bytes.as_slice())
            .read_to_end(&mut json)
            .unwrap();
        serde_json::from_slice(&json).unwrap()
    }
}

struct FixtureStore(FeatureRows);

#[async_trait::async_trait]
impl FeatureStore for FixtureStore {
    type Error = Infallible;

    async fn feature_rows(&self, _: &FeatureRequest) -> Result<FeatureRows, Self::Error> {
        Ok(self.0.clone())
    }
}

fn same_features(expected: &[Option<f64>], actual: &[f64], columns: &[&str], context: &str) {
    assert_eq!(expected.len(), actual.len());
    for ((expected, actual), column) in expected.iter().zip(actual).zip(columns) {
        match expected {
            Some(expected) => assert!(
                (expected - actual).abs() <= 1e-9,
                "{context} {column}: Python {expected}, Rust {actual}"
            ),
            None => assert!(
                actual.is_nan(),
                "{context} {column}: Rust {actual}, Python missing"
            ),
        }
    }
}

/// Every `every`-th archived case (and every hypothetical pairing) against
/// Python's expected columns; 1 is all of them.
fn match_python(every: usize) {
    let Fixture {
        history: mut rows,
        columns,
        cases,
    } = Fixture::load();
    assert_eq!(columns, P3_ALL);
    assert_eq!(
        cases
            .iter()
            .filter(|c| c.request.match_id.is_some())
            .count(),
        150
    );
    assert_eq!(
        cases
            .iter()
            .filter(|c| c.request.match_id.is_none())
            .count(),
        5
    );
    let rw_indices: Vec<_> = P3_RW
        .iter()
        .map(|name| columns.iter().position(|column| column == name).unwrap())
        .collect();
    let archived = std::cell::Cell::new(0_usize);
    let sampled = |case: &Case| {
        case.request.match_id.is_none() || {
            archived.set(archived.get() + 1);
            (archived.get() - 1).is_multiple_of(every)
        }
    };
    for case in cases.into_iter().filter(sampled) {
        let context = format!("{:?}", case.request);
        rows.market = case.market;
        rows.vrs = case.vrs;
        rows.pages = case.pages;
        same_features(
            &case.expected,
            &p3_all(&case.request, &rows),
            P3_ALL,
            &context,
        );
        let expected: Vec<_> = rw_indices.iter().map(|&i| case.expected[i]).collect();
        same_features(&expected, &p3_rw(&case.request, &rows), P3_RW, &context);
    }
}

/// A sample of the 150 archived cases (every 10th) and all 5 hypothetical
/// pairings: enough to pin each column's computation, in a fraction of the time.
#[test]
fn archived_matches_and_hypothetical_pairings_match_python() {
    match_python(10);
}

/// All 150 archived cases. Run with `cargo test --release -- --ignored`.
#[test]
#[ignore = "every archived case; cargo test --release -- --ignored"]
fn every_archived_match_matches_python() {
    match_python(1);
}

#[tokio::test]
async fn future_rows_are_invisible_at_the_store_seam() {
    let request = FeatureRequest {
        match_id: Some(1),
        cutoff: 100,
        teams: ["left".into(), "right".into()],
        format: kallbet_ai::Format::Bo3,
        tier: Some("c".into()),
    };
    let mut rows = FeatureRows::default();
    let expected = compute_all(&FixtureStore(rows.clone()), &request)
        .await
        .unwrap();
    for at in [100, 101] {
        rows.results.push(ResultRow {
            match_id: at,
            finished_at: at,
            cutoff: 0,
            teams: request.teams.clone(),
            a_won: true,
            scores: Some([2, 0]),
            lan: Some(true),
        });
        rows.hltv.push(HltvRecord { match_id: at, finished_at: at, teams: request.teams.clone(),
            maps: vec![PlayedMap { name: "Nuke".into(), a_won: true, scores: Some([13, 0]) }],
            details: serde_json::json!({"halves": [{"a_ct": 12, "a_ct_n": 12, "a_t": 1, "a_t_n": 1}]}) });
        rows.market.push(Observation {
            observed_at: at,
            value: 0.90,
        });
        rows.vrs.push(Observation {
            observed_at: at,
            value: VrsEstimate {
                series_p: 0.9,
                points: [2000, 1000],
            },
        });
        rows.pages.push(Observation {
            observed_at: at,
            value: PageFacts {
                match_id: 1,
                team_ids: [1, 2],
                lan: Some(true),
                details: serde_json::json!({"notes": {"stage": ["Grand final"]}}),
            },
        });
        rows.ranking_weeks.push(Observation {
            observed_at: at,
            value: vec![],
        });
        rows.rank_badges.push(Observation {
            observed_at: at,
            value: ("left".into(), 1),
        });
    }
    assert_eq!(
        compute_all(&FixtureStore(rows.clone()), &request)
            .await
            .unwrap(),
        expected
    );
    let mut later = request;
    later.cutoff = 101;
    assert_ne!(
        compute_all(&FixtureStore(rows.clone()), &later)
            .await
            .unwrap(),
        expected
    );
    later.match_id = None;
    let hypothetical = p3_all(&later, &rows);
    rows.pages.clear();
    assert_eq!(p3_all(&later, &rows), hypothetical);
}

/// The feature computation and `Forecaster::load` share one column order: the
/// rows #70 computes (whose order the Python fixture pins column by column)
/// are in the order the exported models were trained on and are checked
/// against at load.
#[test]
fn computed_rows_are_in_the_models_feature_order() {
    let Fixture {
        history: mut rows,
        columns,
        cases,
    } = Fixture::load();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster");
    type Compute = fn(&FeatureRequest, &FeatureRows) -> Vec<f64>;
    let sets: [(&str, &[&str], Compute); 2] = [(LGBM, P3_ALL, p3_all), (LOGREG, P3_RW, p3_rw)];
    for (name, computed, compute) in sets {
        let model = Forecaster::load(&dir.join(format!("{name}.json"))).unwrap();
        let model_order: Vec<_> = model.features().iter().map(|f| f.name).collect();
        assert_eq!(computed, model_order, "{name}");
        let code_order: Vec<_> = expected_features(name)
            .unwrap()
            .iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(computed, code_order, "{name}");
        // Python's column order for the computed rows contains the set in order.
        let python: Vec<_> = columns
            .iter()
            .filter(|c| computed.contains(&c.as_str()))
            .map(String::as_str)
            .collect();
        assert_eq!(computed, python, "{name}");
        // A sample is enough here: the parity test covers every case's values.
        let hypothetical = cases.iter().filter(|c| c.request.match_id.is_none());
        for case in cases.iter().take(5).chain(hypothetical) {
            rows.market = case.market.clone();
            rows.vrs = case.vrs.clone();
            rows.pages = case.pages.clone();
            let row = compute(&case.request, &rows);
            assert_eq!(row.len(), model_order.len(), "{name} {:?}", case.request);
            if row.iter().all(|v| v.is_finite()) {
                model.predict(&row).unwrap();
            }
        }
    }
}
