//! Guards `forecaster_features::FEATURE_CODE_VERSION` (#71): the retrain
//! dump's feature cache trusts that version, so a change to what p3_all /
//! p3_rw compute must bump it. This test computes both vectors for a fixed
//! subset of the parity fixture (`fixtures/forecaster/features.json.gz`) and
//! compares a SHA-256 of their exact bits with the golden digest stored in
//! `fixtures/forecaster/feature_golden.json` next to the version it was made
//! with. A refactor with bit-identical outputs keeps the digest.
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
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::PathBuf;

const REGENERATE: &str =
    "KALLBET_REGENERATE_FEATURE_GOLDEN=1 cargo test -p kallbet-ai --test feature_golden";
/// Archived Matches and hypothetical pairings in the subset: the ones with
/// the earliest cutoffs, so the test stays fast in a debug build.
const ARCHIVED: usize = 12;
const HYPOTHETICAL: usize = 2;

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
    digest: String,
}

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster/feature_golden.json")
}

/// The digest of the subset's p3_all and p3_rw vectors: column names, then
/// each case's request and the bits of every value (every NaN as one value,
/// so a NaN payload is not part of it).
fn digest() -> (String, usize) {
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
    let mut h = Sha256::new();
    for names in [P3_ALL, P3_RW] {
        h.update(names.join(",").as_bytes());
        h.update(b"\n");
    }
    let bits = |h: &mut Sha256, values: &[f64]| {
        for v in values {
            let b = if v.is_nan() { u64::MAX } else { v.to_bits() };
            h.update(b.to_le_bytes());
        }
    };
    for case in &subset {
        rows.market.clone_from(&case.market);
        rows.vrs.clone_from(&case.vrs);
        rows.pages.clone_from(&case.pages);
        h.update(serde_json::to_vec(&case.request).unwrap());
        bits(&mut h, &p3_all(&case.request, &rows));
        bits(&mut h, &p3_rw(&case.request, &rows));
    }
    (hex::encode(h.finalize()), subset.len())
}

#[test]
fn the_feature_code_version_changes_with_what_the_features_compute() {
    let (digest, cases) = digest();
    assert_eq!(cases, ARCHIVED + HYPOTHETICAL);
    if std::env::var_os("KALLBET_REGENERATE_FEATURE_GOLDEN").is_some() {
        let golden = json!({
            "feature_code_version": FEATURE_CODE_VERSION,
            "digest": digest,
            "cases": format!("the {ARCHIVED} archived Matches and {HYPOTHETICAL} hypothetical pairings \
                of features.json.gz with the earliest cutoffs"),
            "regenerate": REGENERATE,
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
        assert_eq!(
            digest, golden.digest,
            "the p3_all / p3_rw values changed but FEATURE_CODE_VERSION is still {FEATURE_CODE_VERSION}: \
             bump FEATURE_CODE_VERSION (sidecar/src/forecaster_features/mod.rs) and regenerate the golden with \
             `{REGENERATE}`"
        );
    } else {
        panic!(
            "FEATURE_CODE_VERSION is {FEATURE_CODE_VERSION} but the golden was made with {}: \
             regenerate the golden with `{REGENERATE}`",
            golden.feature_code_version
        );
    }
}
