//! The Rust DP (`kallbet_ai::catchup`) reproduces the Python reference
//! (`kbml/catchup_dp.py` on Kulunchick/ml-catchup): value tables, the values of
//! both picks, and the policy's flip decisions, on the fixture written by
//! `tests/fixtures/catchup_dp/generate.py` (ticket #73).

use kallbet_ai::catchup::{MatchTypes, Situation, Tables, flips};
use serde_json::Value;

fn fixture() -> Vec<Value> {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/catchup_dp/parity.json"
    ))
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}
fn floats(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(f).collect()
}

fn tables(c: &Value) -> Tables {
    let types = MatchTypes {
        q: floats(&c["qs"]),
        w: floats(&c["ws"]),
        w_none: f(&c["w_none"]),
        f_none: f(&c["f_none"]),
    };
    Tables::build(
        c["n_opp"].as_u64().unwrap() as usize,
        f(&c["eps"]),
        &types,
        c["rmax"].as_u64().unwrap() as usize,
    )
}

#[test]
fn value_tables_equal_the_python_ones() {
    for c in fixture() {
        let t = tables(&c);
        let py = c["V"].as_array().unwrap();
        assert_eq!(t.v.len(), py.len(), "{}", c["name"]);
        let mut compared = 0;
        for (r, rows) in py.iter().enumerate() {
            let flat: Vec<f64> = rows
                .as_array()
                .unwrap()
                .iter()
                .flat_map(floats)
                .collect();
            assert_eq!(t.v[r].len(), flat.len());
            for (k, (a, b)) in t.v[r].iter().zip(&flat).enumerate() {
                assert!((a - b).abs() < 1e-9, "{} V[{r}][{k}]: {a} vs {b}", c["name"]);
                compared += 1;
            }
        }
        assert!(compared > 500, "{compared}");
    }
}

#[test]
fn pick_values_and_flip_decisions_equal_the_python_ones() {
    for c in fixture() {
        let t = tables(&c);
        for d in c["decisions"].as_array().unwrap() {
            let (cons, other) = t.values(
                d["r"].as_u64().unwrap() as usize,
                d["d"].as_i64().unwrap(),
                d["c0"].as_u64().unwrap() as usize,
                d["c1"].as_u64().unwrap() as usize,
                f(&d["q"]),
            );
            assert!((cons - f(&d["cons"])).abs() < 1e-9, "{d}");
            assert!((other - f(&d["other"])).abs() < 1e-9, "{d}");
        }
        let mut flipped = 0;
        let picks = c["picks"].as_array().unwrap();
        for d in picks {
            let sit = Situation {
                own: d["own"].as_i64().unwrap(),
                leader: d["leader"].as_i64().unwrap(),
                c0: d["c0"].as_u64().unwrap() as usize,
                c1: d["c1"].as_u64().unwrap() as usize,
                r: d["r"].as_u64().unwrap() as usize,
            };
            // The reference's `consensus` flag is the consensus side (True = team A here).
            let got = flips(&t, &sit, f(&d["p"]), Some(d["consensus"].as_bool().unwrap()));
            assert_eq!(got, d["flip"].as_bool().unwrap(), "{d}");
            flipped += usize::from(got);
        }
        assert!(flipped > 0 && flipped < picks.len(), "{flipped}/{}", picks.len());
    }
}
