//! Guards `forecaster_features::FEATURE_CODE_VERSION` (#71): the retrain
//! dump's feature cache trusts that version, so a change to what p3_all /
//! p3_rw compute must bump it. This test computes both vectors for a fixed
//! subset of the parity fixture (`fixtures/forecaster/features.json.gz`) and
//! compares them with the values stored in
//! `fixtures/forecaster/feature_golden.json` next to the version they were
//! made with: each value within `1e-9 * max(1, |golden|)`, a missing value
//! (NaN) only as a missing value, and the same column names in the same
//! order. Not exact bits: the dev/test profile's optimisation level (or
//! `--release`) may change a transcendental function's last bit, and such a
//! build difference is not a change to the feature code.
//!
//! Regenerate (after bumping the version):
//!
//! ```text
//! KALLBET_REGENERATE_FEATURE_GOLDEN=1 cargo test -p kallbet-ai --test feature_golden
//! ```
use flate2::read::GzDecoder;
use kallbet_ai::forecaster_features::store::{
    FeatureRequest, FeatureRows, Observation, PageFacts, VrsEstimate,
};
use kallbet_ai::forecaster_features::{FEATURE_CODE_VERSION, P3_ALL, P3_RW, p3_all, p3_rw};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read;
use std::path::PathBuf;

const REGENERATE: &str =
    "KALLBET_REGENERATE_FEATURE_GOLDEN=1 cargo test -p kallbet-ai --test feature_golden";
/// Archived Matches and hypothetical pairings in the subset: the ones with
/// the earliest cutoffs, so the test stays fast in a debug build.
const ARCHIVED: usize = 12;
const HYPOTHETICAL: usize = 2;
/// Relative tolerance of a value against its golden (absolute below 1).
const TOLERANCE: f64 = 1e-9;

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    history: FeatureRows,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    request: FeatureRequest,
    market: Vec<Observation<f64>>,
    vrs: Vec<Observation<VrsEstimate>>,
    pages: Vec<Observation<PageFacts>>,
}

#[derive(Deserialize)]
struct Golden {
    feature_code_version: u32,
    p3_all_columns: Vec<String>,
    p3_rw_columns: Vec<String>,
    rows: Vec<Row>,
}

/// One case's request and its two vectors; `None` is a missing value (NaN).
#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Row {
    request: serde_json::Value,
    p3_all: Vec<Option<f64>>,
    p3_rw: Vec<Option<f64>>,
}

fn values(v: &[f64]) -> Vec<Option<f64>> {
    v.iter().map(|x| (!x.is_nan()).then_some(*x)).collect()
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster/feature_golden.json")
}

/// The subset's p3_all and p3_rw vectors, case by case.
fn computed() -> Vec<Row> {
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    let Fixture {
        history: mut rows,
        cases,
    } = serde_json::from_slice(&json).unwrap();
    let mut subset: Vec<Case> = vec![];
    for archived in [true, false] {
        let mut group: Vec<Case> = cases
            .iter()
            .filter(|c| c.request.match_id.is_some() == archived)
            .map(|c| Case {
                request: c.request.clone(),
                market: c.market.clone(),
                vrs: c.vrs.clone(),
                pages: c.pages.clone(),
            })
            .collect();
        group.sort_by_key(|c| (c.request.cutoff, c.request.match_id));
        group.truncate(if archived { ARCHIVED } else { HYPOTHETICAL });
        subset.extend(group);
    }
    subset
        .iter()
        .map(|case| {
            rows.market.clone_from(&case.market);
            rows.vrs.clone_from(&case.vrs);
            rows.pages.clone_from(&case.pages);
            Row {
                request: serde_json::to_value(&case.request).unwrap(),
                p3_all: values(&p3_all(&case.request, &rows)),
                p3_rw: values(&p3_rw(&case.request, &rows)),
            }
        })
        .collect()
}

/// The first value that differs from its golden, if any.
fn first_difference(computed: &[Row], golden: &[Row]) -> Option<String> {
    if computed.len() != golden.len() {
        return Some(format!(
            "{} cases, golden has {}",
            computed.len(),
            golden.len()
        ));
    }
    for (row, gold) in computed.iter().zip(golden) {
        if row.request != gold.request {
            return Some(format!(
                "request {} instead of {}",
                row.request, gold.request
            ));
        }
        for (set, names, values, expected) in [
            ("p3_all", P3_ALL, &row.p3_all, &gold.p3_all),
            ("p3_rw", P3_RW, &row.p3_rw, &gold.p3_rw),
        ] {
            if values.len() != expected.len() {
                return Some(format!(
                    "{set} has {} values, golden {}",
                    values.len(),
                    expected.len()
                ));
            }
            for ((name, value), golden) in names.iter().zip(values).zip(expected) {
                let same = match (value, golden) {
                    (None, None) => true,
                    (Some(a), Some(b)) => (a - b).abs() <= TOLERANCE * b.abs().max(1.0),
                    _ => false,
                };
                if !same {
                    return Some(format!(
                        "{set} {name} of {}: {value:?}, golden {golden:?}",
                        row.request
                    ));
                }
            }
        }
    }
    None
}

#[test]
fn the_feature_code_version_changes_with_what_the_features_compute() {
    let rows = computed();
    assert_eq!(rows.len(), ARCHIVED + HYPOTHETICAL);
    if std::env::var_os("KALLBET_REGENERATE_FEATURE_GOLDEN").is_some() {
        let golden = json!({
            "feature_code_version": FEATURE_CODE_VERSION,
            "cases": format!(
                "the {ARCHIVED} archived Matches and {HYPOTHETICAL} hypothetical pairings \
                 of features.json.gz with the earliest cutoffs"
            ),
            "tolerance": format!(
                "|value - golden| <= {TOLERANCE:e} * max(1, |golden|); null = missing (NaN)"
            ),
            "regenerate": REGENERATE,
            "p3_all_columns": P3_ALL,
            "p3_rw_columns": P3_RW,
            "rows": rows,
        });
        std::fs::write(
            golden_path(),
            serde_json::to_string_pretty(&golden).unwrap() + "\n",
        )
        .unwrap();
        eprintln!(
            "wrote {} for FEATURE_CODE_VERSION {FEATURE_CODE_VERSION}",
            golden_path().display()
        );
        return;
    }
    let golden: Golden = serde_json::from_slice(&std::fs::read(golden_path()).unwrap()).unwrap();
    if golden.feature_code_version == FEATURE_CODE_VERSION {
        let difference = if golden.p3_all_columns != P3_ALL || golden.p3_rw_columns != P3_RW {
            Some("the column names or order".to_owned())
        } else {
            first_difference(&rows, &golden.rows)
        };
        if let Some(difference) = difference {
            panic!(
                "the p3_all / p3_rw values changed ({difference}) but FEATURE_CODE_VERSION is still \
                 {FEATURE_CODE_VERSION}: bump FEATURE_CODE_VERSION (sidecar/src/forecaster_features/mod.rs) \
                 and regenerate the golden with `{REGENERATE}`"
            );
        }
    } else {
        panic!(
            "FEATURE_CODE_VERSION is {FEATURE_CODE_VERSION} but the golden was made with {}: \
             regenerate the golden with `{REGENERATE}`",
            golden.feature_code_version
        );
    }
}
