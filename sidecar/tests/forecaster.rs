use kallbet_ai::forecaster::{Forecaster, LGBM, LOGREG};
use serde::Deserialize;
use std::{collections::HashMap, path::Path};

#[derive(Deserialize)]
struct Row {
    x: Vec<f64>,
    forward: f64,
    reverse: f64,
    symmetric: f64,
}

#[test]
fn exported_forecasters_match_python_in_both_orientations_and_after_symmetrizing() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster");
    let fixture: HashMap<String, Vec<Row>> =
        serde_json::from_str(include_str!("fixtures/forecaster/parity.json")).unwrap();
    for name in [LGBM, LOGREG] {
        let model = Forecaster::load(&dir.join(format!("{name}.json"))).unwrap();
        assert_eq!(fixture[name].len(), 200);
        let mut max_error = 0.0_f64;
        for (i, row) in fixture[name].iter().enumerate() {
            let actual = model.predict(&row.x).unwrap();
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
        }
        eprintln!("{name}: 200 rows, maximum absolute error {max_error:.3e}");
    }
}
