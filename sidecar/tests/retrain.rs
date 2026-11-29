//! Ticket #71: the retrain job end to end on a small synthetic store (the
//! Rust dump, the Python job of `scripts/retrain/`, the Rust inference on the
//! published files), its publish refusal, the live forecaster keeping its
//! model when a new one is corrupt, and the schedule.
//!
//! The two tests that run the Python job are `#[ignore]`d by default: they
//! need `uv` on the PATH (the job's pinned environment,
//! `scripts/retrain/uv.lock`; the first run downloads Python 3.12 and the
//! packages). Run them with
//!
//! ```text
//! cargo test -p kallbet-ai --test retrain -- --ignored
//! ```
//!
//! Without `uv` they print `SKIPPED: uv not found` and run nothing.
use kallbet_ai::Format;
use kallbet_ai::adapters::feature_store::{
    SqliteFeatureStore,
    store::{FinishedMatch, NewObservation, ObservationKind, Side, StoredMatch},
    training::{self, Published},
};
use kallbet_ai::forecaster::live::{LiveForecaster, Variant};
use kallbet_ai::forecaster::{Forecaster, LGBM, LOGREG, models};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;
/// 2025-01-06T00:00:00Z: every synthetic Event is in the research scope.
const START: i64 = 1_736_121_600_000_000;

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixtures() -> PathBuf {
    manifest().join("tests/fixtures/forecaster")
}

/// A deterministic pseudo-random stream (no dependency).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// 36 weekly Events of 14 Matches among 16 teams of hidden strength, tiers
/// S, A and B, one qualifier; every Match has a market quote.
async fn synthetic_store(dir: &Path) -> SqliteFeatureStore {
    let store = SqliteFeatureStore::open(&dir.join("sidecar.db"))
        .await
        .unwrap();
    let mut rng = Lcg(71);
    let strength: Vec<f64> = (0..16).map(|i| (i as f64 - 7.5) / 4.0).collect();
    let (mut matches, mut quotes) = (vec![], vec![]);
    let mut id = 1_000;
    for event in 0..36_i64 {
        let tier = ["s", "a", "b"][event as usize % 3];
        let title = if event == 5 {
            "Synthetic League Season Qualifier".to_owned()
        } else {
            format!("Synthetic League Season {event}")
        };
        for k in 0..14_i64 {
            id += 1;
            let a = (rng.next() * 16.0) as usize % 16;
            let b = (a + 1 + (rng.next() * 15.0) as usize % 15) % 16;
            let p = 1.0 / (1.0 + (-(strength[a] - strength[b])).exp());
            let a_won = rng.next() < p;
            let cutoff = START + event * 7 * DAY + k * 6 * HOUR;
            let side = |t: usize| Side {
                id: Some(t as i64 + 1),
                name: format!("Team {t}"),
                key: format!("team{t}"),
            };
            matches.push(FinishedMatch {
                match_id: id,
                tournament_id: Some(500 + event),
                serie_id: Some(100 + event),
                event: Some(title.clone()),
                tier: Some(tier.into()),
                teams: [side(a), side(b)],
                format: Some(if k % 4 == 0 { Format::Bo1 } else { Format::Bo3 }),
                scheduled_at: Some(cutoff + 15 * 60_000_000),
                begin_at: Some(cutoff + 15 * 60_000_000),
                cutoff,
                a_won,
                scores: Some(if a_won { [2, 1] } else { [1, 2] }),
                finished_at: Some(cutoff + 3 * HOUR),
            });
            // A noisy market, so a model of the results beats the anchor.
            let quote = (p + (rng.next() - 0.5) * 0.6).clamp(0.05, 0.95);
            quotes.push(NewObservation {
                kind: ObservationKind::Market,
                match_id: Some(id),
                teams: [format!("team{a}"), format!("team{b}")],
                format: if k % 4 == 0 { Format::Bo1 } else { Format::Bo3 },
                observed_at: cutoff - HOUR,
                value: json!(quote),
                source: "synthetic".into(),
            });
        }
    }
    store.upsert_matches(&matches, 1).await.unwrap();
    store.record_observations(&quotes, 1).await.unwrap();
    store
}

fn uv() -> Option<&'static str> {
    let ok = Command::new("uv")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("SKIPPED: uv not found (the retrain job needs it; see scripts/retrain/)");
        println!("SKIPPED: uv not found");
    }
    ok.then_some("uv")
}

/// Runs the job; returns its exit code and stderr.
fn job(dump: &Path, models: &Path, extra: &[&str]) -> (i32, String) {
    let project = manifest().join("scripts/retrain");
    let out = Command::new(uv().unwrap())
        .args(["run", "--frozen", "--quiet", "--project"])
        .arg(&project)
        .arg("python")
        .arg(project.join("retrain_forecaster.py"))
        .arg("--dump")
        .arg(dump)
        .arg("--models")
        .arg(models)
        .args([
            "--min-train",
            "60",
            "--validation-events",
            "6",
            "--margin",
            "0.01",
            "--jobs",
            "1",
        ])
        .args(extra)
        .output()
        .expect("uv runs");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.code().unwrap_or(-1), stderr)
}

async fn dump_file(dir: &Path, store: &SqliteFeatureStore) -> (PathBuf, i64) {
    let cutoff = START + 36 * 7 * DAY;
    let dump = training::dump(store, cutoff, None, 2, training::Cache::Use).await.unwrap();
    let path = dir.join("dump.json");
    std::fs::write(&path, serde_json::to_vec(&dump).unwrap()).unwrap();
    (path, cutoff)
}

#[tokio::test]
async fn the_dump_carries_event_blocks_and_the_qualifier() {
    let dir = tempfile::tempdir().unwrap();
    let store = synthetic_store(dir.path()).await;
    let dump = training::dump(&store, START + 3 * 7 * DAY, None, 2, training::Cache::Use)
        .await
        .unwrap();
    // Three weekly Events of 14 Matches each finished before the cutoff.
    assert_eq!(dump.rows.len(), 42);
    let event = |e: i64| dump.rows.iter().find(|r| r.event_id == 100 + e).unwrap();
    assert_eq!((event(0).block, event(0).in_scope), ("scope", true));
    assert_eq!((event(2).block, event(2).in_scope), ("b", false));
    assert_eq!(event(0).event_begins, START);
    assert_eq!(event(0).event_ended, START + 13 * 6 * HOUR + 3 * HOUR);
    let all = training::dump(&store, START + 36 * 7 * DAY, None, 2, training::Cache::Off)
        .await
        .unwrap();
    let q = all.rows.iter().find(|r| r.event_id == 105).unwrap();
    assert!(q.qualifier);
    assert_eq!(q.block, "qualifier");
    assert!(all.rows.iter().all(|r| r.p3_rw.len() == 35 && r.p3_all.len() == 87));
}

/// The published model, loaded by the Rust inference, predicts what
/// LightGBM (and scikit-learn) predict for the same rows, to 1e-6; the
/// live forecaster picks it up from the models directory.
#[tokio::test]
#[ignore = "runs the Python job: needs uv; cargo test -p kallbet-ai --test retrain -- --ignored"]
async fn the_job_publishes_models_the_rust_inference_reproduces() {
    if uv().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let store = synthetic_store(dir.path()).await;
    let (dump, cutoff) = dump_file(dir.path(), &store).await;
    let models_dir = dir.path().join("models");
    let check = dir.path().join("check.json");
    let (code, log) = job(
        &dump,
        &models_dir,
        &[
            "--check",
            check.to_str().unwrap(),
            "--created-at",
            "2025-09-15T08:00:00Z",
        ],
    );
    assert_eq!(code, 0, "{log}");
    let check: Value = serde_json::from_slice(&std::fs::read(&check).unwrap()).unwrap();
    for name in [LGBM, LOGREG] {
        let candidates = models::candidates(&models_dir, name);
        assert_eq!(candidates.len(), 1, "{name}: {candidates:?}");
        let version = candidates[0].parent().unwrap();
        assert!(
            version
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("20250915T080000Z-")
        );
        let model = Forecaster::load(&candidates[0]).unwrap();
        assert_eq!(model.cutoff().timestamp_micros(), cutoff);
        assert_eq!(
            model.created_at().unwrap().to_rfc3339(),
            "2025-09-15T08:00:00+00:00"
        );
        let meta: Value = serde_json::from_slice(&std::fs::read(&candidates[0]).unwrap()).unwrap();
        assert_eq!(meta["variant"], name);
        assert!(meta["validation"]["log_loss"].as_f64().unwrap() > 0.0);
        assert!(meta["validation"]["matches"].as_u64().unwrap() > 0);
        let rows = check[name].as_array().unwrap();
        assert!(rows.len() >= 30, "{name}: {} check rows", rows.len());
        for row in rows {
            let x: Vec<f64> = row["x"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap_or(f64::NAN))
                .collect();
            let p = model.predict(&x).unwrap();
            for (got, key) in [
                (p.forward, "forward"),
                (p.reverse, "reverse"),
                (p.symmetric, "symmetric"),
            ] {
                let want = row[key].as_f64().unwrap();
                assert!(
                    (got - want).abs() <= 1e-6,
                    "{name} Match {}: {key} Rust {got}, Python {want}",
                    row["match_id"]
                );
            }
        }
    }
    let live = LiveForecaster::load(Variant::Ensemble, &models_dir, "s");
    assert!(live.models().is_ok(), "{:?}", live.models().err());
    assert!(live.notes().is_empty());
}

/// A model whose validation log-loss is worse than the previous model's by
/// more than the margin is refused: exit status 3, nothing published.
#[tokio::test]
#[ignore = "runs the Python job: needs uv; cargo test -p kallbet-ai --test retrain -- --ignored"]
async fn a_model_worse_than_the_previous_one_is_not_published() {
    if uv().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let store = synthetic_store(dir.path()).await;
    let (dump, _) = dump_file(dir.path(), &store).await;
    let models_dir = dir.path().join("models");
    // The previous model claims a validation log-loss no fit reaches.
    let previous = models_dir.join(LGBM).join("20250101T000000Z-previous");
    std::fs::create_dir_all(&previous).unwrap();
    std::fs::write(
        previous.join("lgbm-ext.json"),
        json!({"name": LGBM, "validation": {"log_loss": 0.05}}).to_string(),
    )
    .unwrap();
    let (code, log) = job(&dump, &models_dir, &["--variants", LGBM]);
    assert_eq!(code, 3, "{log}");
    assert!(
        log.contains("worse than the previous model's 0.05000"),
        "{log}"
    );
    assert_eq!(models::candidates(&models_dir, LGBM), [previous.join("lgbm-ext.json")]);
    // Nothing half-written is left either.
    let left: Vec<_> = std::fs::read_dir(models_dir.join(LGBM))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

// ------------------------------------------------------------------ the sidecar's model choice

fn copy_version(models_dir: &Path, version: &str) -> PathBuf {
    let dir = models_dir.join(LGBM).join(version);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["lgbm-ext.json", "lgbm-ext.txt"] {
        std::fs::copy(fixtures().join(file), dir.join(file)).unwrap();
    }
    dir
}

/// Rewrites a version's metadata (a new identity for the same booster).
fn edit_metadata(dir: &Path, edit: impl FnOnce(&mut Value)) {
    let path = dir.join("lgbm-ext.json");
    let mut meta: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    edit(&mut meta);
    std::fs::write(&path, serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
}

#[test]
fn a_corrupt_or_mismatched_new_model_keeps_the_one_in_use() {
    let dir = tempfile::tempdir().unwrap();
    let models_dir = dir.path();
    copy_version(models_dir, "20261101T000000Z-aaaaaaaa");
    let live = LiveForecaster::load(Variant::LgbmExt, models_dir, "s");
    let first = live.identity();
    assert!(first.starts_with("lgbm-ext/lgbm-ext/"), "{first}");
    assert!(!live.refresh(), "nothing changed");

    // A newer version whose booster does not match its digest.
    let corrupt = copy_version(models_dir, "20261108T000000Z-bbbbbbbb");
    std::fs::write(corrupt.join("lgbm-ext.txt"), "tree\nend of trees\n").unwrap();
    assert!(!live.refresh());
    assert_eq!(live.identity(), first);
    let notes = live.notes().join("\n");
    assert!(notes.contains("checksum does not match"), "{notes}");
    assert!(live.models().is_ok());

    // A newer one whose feature order differs from the code's.
    let reordered = copy_version(models_dir, "20261115T000000Z-cccccccc");
    edit_metadata(&reordered, |m| m["features"].as_array_mut().unwrap().swap(0, 1));
    assert!(!live.refresh());
    assert_eq!(live.identity(), first);
    assert!(live.notes().join("\n").contains("feature order differs"));

    // A fresh process picks the newest valid version, the first one.
    let fresh = LiveForecaster::load(Variant::LgbmExt, models_dir, "s");
    assert_eq!(fresh.identity(), first);
    assert_eq!(fresh.notes().len(), 2, "{:?}", fresh.notes());

    // A valid newer version is picked up without a restart.
    let good = copy_version(models_dir, "20261122T000000Z-dddddddd");
    edit_metadata(&good, |m| m["created_at"] = json!("2026-11-22T00:00:00Z"));
    assert!(live.refresh());
    assert_ne!(live.identity(), first);
    assert!(live.notes().is_empty(), "{:?}", live.notes());
    assert_eq!(
        live.models().unwrap()[0].created_at().unwrap().to_rfc3339(),
        "2026-11-22T00:00:00+00:00"
    );

    // Every file gone: the model in memory stays, and the reason is noted.
    let now = live.identity();
    std::fs::remove_dir_all(models_dir.join(LGBM)).unwrap();
    assert!(!live.refresh());
    assert_eq!(live.identity(), now);
    assert!(live.notes().join("\n").contains("no model file"));
}

#[test]
fn without_any_valid_model_the_anchor_decides_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let live = LiveForecaster::load(Variant::LgbmExt, dir.path(), "s");
    assert!(live.identity().ends_with("/unavailable"));
    let why = live.models().err().unwrap().to_string();
    assert!(why.starts_with("no model file"), "{why}");
    // The flat file of the #65 exporter is still read, as the oldest candidate.
    for file in ["lgbm-ext.json", "lgbm-ext.txt"] {
        std::fs::copy(fixtures().join(file), dir.path().join(file)).unwrap();
    }
    assert!(live.refresh());
    assert!(live.models().is_ok());
}

// ------------------------------------------------------------------ schedule

fn stored(id: i64, serie: i64, tier: &str, event: &str, finished_at: i64) -> StoredMatch {
    StoredMatch {
        match_id: id,
        serie_id: Some(serie),
        tournament_id: None,
        event: Some(event.into()),
        tier: Some(tier.into()),
        teams: ["a".into(), "b".into()],
        format: Format::Bo3,
        cutoff: finished_at - 3 * HOUR,
        finished_at,
        a_won: true,
    }
}

#[test]
fn a_retrain_is_due_weekly_and_after_a_finished_event() {
    let now = START + 100 * DAY;
    let model = |age_days: i64| {
        Some(Published {
            cutoff: now - age_days * DAY,
            created_at: now - age_days * DAY,
        })
    };
    let due = |matches: &[StoredMatch], newest| {
        training::retrain_due(matches, newest, now, 7 * DAY, 24 * HOUR)
    };
    assert!(due(&[], None).due);
    assert!(due(&[], model(7)).due);
    assert!(!due(&[], model(2)).due);
    // A tier-S Event with a result after the cutoff, quiet for a day: due.
    let finished = [stored(1, 7, "s", "Major", now - 30 * HOUR)];
    let d = due(&finished, model(2));
    assert!(d.due && d.reason.contains("Major"), "{d:?}");
    // Still playing (a result in the last 24 h), a tier-B Event, a qualifier, or
    // an Event the model already saw: not due.
    for matches in [
        vec![
            stored(1, 7, "s", "Major", now - 30 * HOUR),
            stored(2, 7, "s", "Major", now - 2 * HOUR),
        ],
        vec![stored(1, 7, "b", "Cup", now - 30 * HOUR)],
        vec![stored(1, 7, "s", "Major Europe RMR", now - 30 * HOUR)],
        vec![stored(1, 7, "s", "Major", now - 3 * DAY)],
    ] {
        assert!(!due(&matches, model(2)).due, "{matches:?}");
    }
}
