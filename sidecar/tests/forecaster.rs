use kallbet_ai::forecaster::{expected_features, Forecaster, LGBM, LOGREG};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, fs, path::Path, path::PathBuf};

#[derive(Deserialize)]
struct Row {
    /// `null` is a missing value (NaN).
    x: Vec<Option<f64>>,
    forward: f64,
    reverse: f64,
    symmetric: f64,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster")
}

#[test]
fn exported_forecasters_match_python_in_both_orientations_and_after_symmetrizing() {
    let fixture: HashMap<String, Vec<Row>> =
        serde_json::from_str(include_str!("fixtures/forecaster/parity.json")).unwrap();
    for name in [LGBM, LOGREG] {
        let model = Forecaster::load(&fixtures().join(format!("{name}.json"))).unwrap();
        let rows = &fixture[name];
        assert!(rows.len() >= 200, "{name}: {} rows", rows.len());
        let mut max_error = 0.0_f64;
        let mut missing = 0;
        for (i, row) in rows.iter().enumerate() {
            let x: Vec<f64> = row.x.iter().map(|v| v.unwrap_or(f64::NAN)).collect();
            missing += usize::from(x.iter().any(|v| v.is_nan()));
            let actual = model.predict(&x).unwrap();
            for (orientation, actual, expected) in [
                ("forward", actual.forward, row.forward),
                ("reverse", actual.reverse, row.reverse),
                ("symmetric", actual.symmetric, row.symmetric),
            ] {
                let error = (actual - expected).abs();
                assert!(
                    error <= 1e-6,
                    "{name} row {i} {orientation}: Rust {actual}, Python {expected}"
                );
                max_error = max_error.max(error);
            }
            let swapped = 1.0 - actual.symmetric;
            assert!((model.predict(&swap(&model, &x)).unwrap().symmetric - swapped).abs() <= 1e-12);
        }
        if name == LGBM {
            assert!(missing > 0, "the LightGBM fixture covers missing values");
        }
        eprintln!(
            "{name}: {} rows ({missing} with NaN), maximum absolute error {max_error:.3e}",
            rows.len()
        );
    }
}

fn swap(model: &Forecaster, x: &[f64]) -> Vec<f64> {
    x.iter()
        .zip(model.features())
        .map(|(&v, f)| if f.antisymmetric { -v } else { v })
        .collect()
}

#[test]
fn a_model_carries_its_cutoff_feature_order_and_training_data_digest() {
    for name in [LGBM, LOGREG] {
        let model = Forecaster::load(&fixtures().join(format!("{name}.json"))).unwrap();
        assert_eq!(model.name(), name);
        assert_eq!(model.cutoff().to_rfc3339(), "2026-11-01T00:00:00+00:00");
        assert_eq!(model.features(), expected_features(name).unwrap());
        assert_eq!(model.data_sha256().len(), 64);
        assert!(model.training_rows() > 0);
        assert!(model.identity().starts_with(&format!("{name}/")));
    }
}

/// Copies a fixture model into a temporary directory after `edit` changes its metadata.
fn edited(name: &str, edit: impl FnOnce(&mut Value)) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    for entry in fs::read_dir(fixtures()).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, dir.path().join(path.file_name().unwrap())).unwrap();
    }
    let path = dir.path().join(format!("{name}.json"));
    let mut meta: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut meta);
    fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
    (dir, path)
}

fn refusal(name: &str, edit: impl FnOnce(&mut Value)) -> String {
    let (_dir, path) = edited(name, edit);
    match Forecaster::load(&path) {
        Ok(_) => panic!("{name}: the edited model loaded"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_model_whose_feature_order_differs_from_the_code_is_refused() {
    for name in [LGBM, LOGREG] {
        let error = refusal(name, |meta| {
            let features = meta["features"].as_array_mut().unwrap();
            features.swap(1, 2);
        });
        assert!(
            error.contains("feature order differs") && error.contains("column 1"),
            "{error}"
        );

        let error = refusal(name, |meta| {
            meta["features"].as_array_mut().unwrap().pop();
            meta["antisymmetric"].as_array_mut().unwrap().pop();
        });
        assert!(error.contains("features, code expects"), "{error}");

        let error = refusal(name, |meta| {
            meta["antisymmetric"][0] = Value::Bool(false);
        });
        assert!(error.contains("antisymmetric"), "{error}");
    }
}

#[test]
fn a_model_without_provenance_or_with_a_tampered_text_model_is_refused() {
    for name in [LGBM, LOGREG] {
        for field in ["cutoff", "data_sha256", "training_rows"] {
            refusal(name, |meta| {
                meta.as_object_mut().unwrap().remove(field);
            });
        }
        refusal(name, |meta| {
            meta["data_sha256"] = Value::from("not a digest")
        });
        refusal(name, |meta| meta["version"] = Value::from(2));
    }
    let error = refusal(LGBM, |meta| {
        meta["booster_sha256"] = Value::from("0".repeat(64))
    });
    assert!(error.contains("checksum"), "{error}");
    let error = refusal(LGBM, |meta| {
        meta["booster"] = Value::from("../lgbm-ext.txt")
    });
    assert!(error.contains("beside"), "{error}");
    refusal(LOGREG, |meta| meta["scales"][0] = Value::from(0.0));
}

#[test]
fn rows_of_the_wrong_width_or_non_finite_logreg_rows_are_errors() {
    let lgbm = Forecaster::load(&fixtures().join("lgbm-ext.json")).unwrap();
    let logreg = Forecaster::load(&fixtures().join("logreg-ext.json")).unwrap();
    assert!(lgbm.predict(&[0.0; 3]).is_err());
    assert!(lgbm.predict(&vec![f64::NAN; lgbm.features().len()]).is_ok());
    let mut row = vec![0.0; logreg.features().len()];
    assert!(logreg.predict(&row).is_ok());
    row[0] = f64::NAN;
    assert!(logreg.predict(&row).is_err());
}
