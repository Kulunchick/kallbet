//! Ticket #74 (spec #67): the Pick'em with the calibrated forecaster.
//!
//! - The 16x16 matrix is built through `LiveForecaster::pairwise` and the
//!   fixture-backed feature store, in the formats the Stage is played in;
//!   pairings it cannot predict take the anchor's probability and are marked.
//! - The Swiss simulation matches Python's (`kbml.pickem_check.simulate`,
//!   200,000 runs, seed 33) on the research replay's Stages within Monte-Carlo
//!   error, and strategy B picks the same slip as Python on a historical Stage
//!   (`tests/fixtures/pickem_forecast/stages.json`, from
//!   `scripts/export_pickem_fixture.py`).
//! - Without any forecast the Pick'em is the default profile's (Seam 1).
//!
//! Heavy variant (every Stage of the replay at 200,000 runs, release build):
//! `cargo test --release -p kallbet-ai --test pickem_forecast -- --ignored --nocapture`.
mod support;
use async_trait::async_trait;
use chrono::{DateTime, Duration};
use flate2::read::GzDecoder;
use kallbet::{
    domain::{MatchFormat, StageKind},
    poller,
    testing::{EventSnapshotBuilder, TEST_BOT_SECRET},
};
use kallbet_ai::{
    adapters::pickem::{
        MonteCarloPickemSolver, PickemForecastConfig, build_matrix, choose_slip, rationale,
        simulate_swiss, slip_value, submitted_pickems,
    },
    forecaster::live::{Fallback, FeatureSource, LiveForecaster, Variant},
    forecaster_features::store::{FeatureRequest, FeatureRows},
    *,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use support::Harness;

// ---------------------------------------------------------------- the Python reference

#[derive(Deserialize)]
struct Reference {
    runs: usize,
    stages: Vec<PyStage>,
}

#[derive(Deserialize)]
struct PyStage {
    id: i64,
    title: String,
    cutoff: i64,
    teams: Vec<String>,
    team_ids: Vec<i64>,
    opening: Vec<[usize; 2]>,
    formats: HashMap<String, u8>,
    seed: Vec<usize>,
    values: Vec<f64>,
    truth: Vec<u8>,
    python: PyResult,
}

#[derive(Deserialize)]
struct PyResult {
    a: Slip,
    b: Slip,
    marginals: [[f64; 16]; 3],
}

#[derive(Deserialize)]
struct Slip {
    roles: [u8; 16],
    p5: f64,
    expected: f64,
    correct: u8,
}

fn reference() -> Reference {
    serde_json::from_str(include_str!("fixtures/pickem_forecast/stages.json")).unwrap()
}

fn instant(micros: i64) -> Instant {
    DateTime::from_timestamp_micros(micros).unwrap()
}

fn format_of(n: u8) -> &'static str {
    if n == 3 { "bo3" } else { "bo1" }
}

impl PyStage {
    fn cut(&self) -> Instant {
        instant(self.cutoff)
    }

    /// The Stage view KallBet would show before it starts: teams in Python's
    /// order, the opening Matches, a format for every later bucket, and the
    /// seed order Python used.
    fn view(&self) -> AsOf<Value> {
        let team = |i: usize| json!({"id": self.team_ids[i], "name": self.teams[i]});
        let mut groups = vec![json!({
            "kind": "record", "wins": 0, "losses": 0,
            "matches": self.opening.iter().map(|&[a, b]| json!({
                "team_a": team(a), "team_b": team(b), "format": format_of(self.formats["0-0"]),
                "status": "upcoming", "winner": null,
            })).collect::<Vec<_>>(),
        })];
        for (bucket, &n) in &self.formats {
            let (w, l) = bucket.split_once('-').unwrap();
            if bucket != "0-0" {
                groups.push(json!({
                    "kind": "record", "wins": w.parse::<u64>().unwrap(), "losses": l.parse::<u64>().unwrap(),
                    "matches": [{"team_a": null, "team_b": null, "format": format_of(n), "status": "upcoming", "winner": null}],
                }));
            }
        }
        let mut order: Vec<usize> = (0..16).collect();
        order.sort_by_key(|&t| self.seed[t]);
        let view = json!({
            "stage": {"ordinal": 1, "kind": "swiss", "name": self.title},
            "teams": (0..16).map(team).collect::<Vec<_>>(),
            "seeds": order.iter().map(|&t| self.team_ids[t]).collect::<Vec<_>>(),
            "groups": groups,
        });
        AsOf::new(view, self.cut() - Duration::hours(1), self.cut()).unwrap()
    }

    /// The replay's probabilities: 120 Bo1 then 120 Bo3, pairs in
    /// `numpy.triu_indices(16, 1)` order.
    fn series(&self) -> Vec<AsOf<SeriesProbability>> {
        let mut out = Vec::new();
        let mut k = 0;
        for format in [Format::Bo1, Format::Bo3] {
            for a in 0..16 {
                for b in (a + 1)..16 {
                    let cell = SeriesProbability {
                        first: self.team_ids[a],
                        second: self.team_ids[b],
                        format,
                        p: self.values[k],
                        anchor: false,
                    };
                    out.push(AsOf::new(cell, self.cut() - Duration::hours(1), self.cut()).unwrap());
                    k += 1;
                }
            }
        }
        out
    }

    fn simulate(&self, runs: usize, seed: u64) -> Vec<[u8; 16]> {
        let sim = simulate_swiss(&self.view(), &[], &self.series(), runs, seed, self.cut())
            .unwrap()
            .unwrap();
        assert_eq!(sim.team_ids.to_vec(), self.team_ids);
        sim.outcomes
    }
}

fn marginals(outcomes: &[[u8; 16]]) -> [[f64; 16]; 3] {
    let mut m = [[0.0; 16]; 3];
    for run in outcomes {
        for (t, &o) in run.iter().enumerate() {
            if o < 3 {
                m[o as usize][t] += 1.0;
            }
        }
    }
    m.map(|row| row.map(|c| c / outcomes.len() as f64))
}

/// The largest difference from Python's marginals in units of the combined
/// Monte-Carlo standard error.
fn worst_z(outcomes: &[[u8; 16]], python: &[[f64; 16]; 3], python_runs: usize) -> f64 {
    let rust = marginals(outcomes);
    let mut worst = 0.0_f64;
    for k in 0..3 {
        for t in 0..16 {
            let p = 0.5 * (rust[k][t] + python[k][t]);
            let se = (p * (1.0 - p) * (1.0 / outcomes.len() as f64 + 1.0 / python_runs as f64))
                .sqrt()
                .max(1e-4);
            worst = worst.max((rust[k][t] - python[k][t]).abs() / se);
        }
    }
    worst
}

const PARITY_RUNS: usize = 200_000;

#[test]
fn the_swiss_simulation_matches_python_within_monte_carlo_error() {
    let reference = reference();
    // A Major Stage (Bo1 then Bo3 for advancement and elimination, published
    // seeds) and an all-Bo3 Stage seeded from the anchor.
    for id in [22378, 22017] {
        let stage = reference.stages.iter().find(|s| s.id == id).unwrap();
        let started = std::time::Instant::now();
        let outcomes = stage.simulate(PARITY_RUNS, 33);
        eprintln!("{}: {PARITY_RUNS} runs in {:?}", stage.title, started.elapsed());
        // Every run is a Swiss Stage: two 3-0, two 0-3, six other advancing.
        for run in &outcomes {
            let mut count = [0; 4];
            for &o in run {
                count[o as usize] += 1;
            }
            assert_eq!(count, [2, 2, 6, 6]);
        }
        let z = worst_z(&outcomes, &stage.python.marginals, reference.runs);
        eprintln!("{}: largest marginal difference {z:.2} standard errors", stage.title);
        assert!(z < 4.5, "{}: {z}", stage.title);
        // The slips' simulated value agrees too.
        for slip in [&stage.python.a, &stage.python.b] {
            let (expected, p5) = slip_value(&outcomes, &slip.roles);
            assert!((expected - slip.expected).abs() < 0.02, "{expected} {}", slip.expected);
            assert!((p5 - slip.p5).abs() < 0.006, "{p5} {}", slip.p5);
        }
    }
    // The same seed gives the same runs, whatever the threads did.
    let stage = &reference.stages[0];
    assert_eq!(stage.simulate(10_000, 7), stage.simulate(10_000, 7));
    assert_ne!(stage.simulate(10_000, 7), stage.simulate(10_000, 8));
}

fn categories(roles: &[u8; 16], ids: &[i64]) -> [Vec<i64>; 3] {
    std::array::from_fn(|k| {
        let mut v: Vec<i64> = (0..16).filter(|&t| roles[t] == k as u8).map(|t| ids[t]).collect();
        v.sort_unstable();
        v
    })
}

#[test]
fn strategy_b_picks_on_a_historical_stage_equal_the_python_picks() {
    let reference = reference();
    // StarLadder Major Budapest 2025 Stage 2 (Bo1, Bo3 to advance or be
    // eliminated), where strategy B moves picks away from the expected-points
    // slip. On some Stages two slips are within Monte-Carlo error of each
    // other (Singapore 2026 Stage 1, for one) or the search's random starts
    // reach another local optimum, and the Rust slip differs from Python's:
    // the ignored test counts them (22 of 28 equal).
    let stage = reference.stages.iter().find(|s| s.id == 17898).unwrap();
    assert_ne!(stage.python.a.roles, stage.python.b.roles);
    let solver = MonteCarloPickemSolver::seeded(33);
    let plan = ForecastPlan {
        strategy: PickemStrategy::AtLeastFive,
        runs: 200_000,
    };
    let started = std::time::Instant::now();
    let solved = solver
        .solve_forecast(&stage.view(), &[], &stage.series(), plan, stage.cut())
        .unwrap()
        .unwrap();
    eprintln!("{}: solve_forecast (200,000 runs, strategy B) in {:?}", stage.title, started.elapsed());
    let sorted = |key: &str| {
        let mut v: Vec<i64> = solved.payload[key].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect();
        v.sort_unstable();
        v
    };
    let got = [sorted("three_nil"), sorted("zero_three"), sorted("advance")];
    assert_eq!(got, categories(&stage.python.b.roles, &stage.team_ids), "{}", stage.title);
    let forecast = solved.forecast.unwrap();
    assert_eq!(forecast.strategy, PickemStrategy::AtLeastFive);
    assert!((forecast.p_at_least_five - stage.python.b.p5).abs() < 0.006, "{forecast:?}");
    assert!((forecast.expected_points - stage.python.b.expected).abs() < 0.02, "{forecast:?}");
    // Strategy A on the same Stage: the expected-points slip, which B beats on P(≥5).
    let outcomes = stage.simulate(200_000, 33);
    let a = choose_slip(&outcomes, PickemStrategy::ExpectedPoints, 33);
    // Two slips can tie on expected points within Monte-Carlo error, so A is
    // checked by its value: at least Python's slip A on the same runs.
    let (a_expected, a_p5) = slip_value(&outcomes, &a);
    assert!(a_expected >= slip_value(&outcomes, &stage.python.a.roles).0 - 1e-12);
    assert!((a_expected - stage.python.a.expected).abs() < 0.02);
    assert!(slip_value(&outcomes, &stage.python.b.roles).1 > a_p5);
}

/// Every Stage of the replay at 200,000 runs: how many slips equal Python's,
/// and how often strategy B reaches five correct picks (Python: 14 of 28).
#[test]
#[ignore = "heavy: 28 Stages at 200,000 runs; run in release, see the module doc"]
fn every_replay_stage_against_python() {
    let reference = reference();
    let (mut same_a, mut same_b, mut five) = (0, 0, 0);
    let started = std::time::Instant::now();
    for stage in &reference.stages {
        let outcomes = stage.simulate(200_000, 33);
        let z = worst_z(&outcomes, &stage.python.marginals, reference.runs);
        let a = choose_slip(&outcomes, PickemStrategy::ExpectedPoints, 33);
        let b = choose_slip(&outcomes, PickemStrategy::AtLeastFive, 33);
        let ids = &stage.team_ids;
        same_a += usize::from(categories(&a, ids) == categories(&stage.python.a.roles, ids));
        let equal_b = categories(&b, ids) == categories(&stage.python.b.roles, ids);
        same_b += usize::from(equal_b);
        let correct = (0..16).filter(|&t| b[t] != 3 && b[t] == stage.truth[t]).count();
        five += usize::from(correct >= 5);
        let (_, p5) = slip_value(&outcomes, &b);
        eprintln!(
            "{:6} {:55} z {z:.2}  B {}, P(>=5) {p5:.3} (Python {:.3}), correct {correct} (Python {})",
            stage.id, stage.title, if equal_b { "same" } else { "differs" }, stage.python.b.p5, stage.python.b.correct
        );
        assert!(z < 4.5, "{}: {z}", stage.title);
    }
    eprintln!(
        "{} Stages in {:?}: slip A equal on {same_a}, slip B equal on {same_b}; B reached five on {five}",
        reference.stages.len(),
        started.elapsed()
    );
}

// ---------------------------------------------------------------- the matrix through the store

fn models() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster")
}

fn history() -> FeatureRows {
    #[derive(Deserialize)]
    struct Fixture {
        #[serde(flatten)]
        history: FeatureRows,
    }
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice()).read_to_end(&mut json).unwrap();
    serde_json::from_slice::<Fixture>(&json).unwrap().history
}

/// The fixture history cut to the last year of results, 120 days of ranking
/// weeks and 21 days of HLTV match records: each forecast replays every row
/// before the cutoff (17 MB of the fixture's HLTV JSON alone), which a
/// 240-forecast matrix in a debug build cannot afford. The live store gives
/// everything.
fn trimmed_history() -> FeatureRows {
    let mut rows = history();
    let day = 86_400_000_000;
    let cut = stage_cutoff().timestamp_micros();
    rows.results.retain(|r| r.finished_at >= cut - 365 * day);
    rows.ranking_weeks.retain(|w| w.observed_at >= cut - 120 * day);
    rows.hltv.retain(|r| r.finished_at >= cut - 21 * day);
    rows
}

/// The feature store backed by fixture rows (the SQLite adapter is #69's).
struct FixtureStore(FeatureRows);
#[async_trait]
impl FeatureSource for FixtureStore {
    async fn rows(&self, _: &FeatureRequest) -> Result<FeatureRows> {
        Ok(self.0.clone())
    }

    // The same rows for every request: the history once, as a live store does.
    async fn batch(&self, requests: &[FeatureRequest]) -> Result<kallbet_ai::forecaster_features::store::FeatureBatch> {
        let (history, own) = self.0.clone().split();
        Ok(kallbet_ai::forecaster_features::store::FeatureBatch {
            history,
            own: vec![own; requests.len()],
        })
    }

    async fn own_rows(&self, _: &FeatureRequest) -> Result<FeatureRows> {
        Ok(FeatureRows {
            market: self.0.market.clone(),
            vrs: self.0.vrs.clone(),
            pages: self.0.pages.clone(),
            ..FeatureRows::default()
        })
    }
}

/// Fifteen teams the fixture history knows and one it does not.
const TEAMS: [&str; 16] = [
    "FaZe", "Heroic", "FURIA", "Legacy", "G2", "MOUZ", "fnatic", "BetBoom", "B8", "paiN",
    "GamerLegion", "Astralis", "Vitality", "3DMAX", "Natus Vincere", "Nowhere Five",
];

fn stage_cutoff() -> Instant {
    "2026-11-24T04:00:00Z".parse().unwrap()
}

#[tokio::test]
async fn the_matrix_is_built_through_the_fixture_store_and_marks_the_anchor_pairings() {
    let forecaster = LiveForecaster::load(Variant::LgbmExt, &models(), "s");
    let store = FixtureStore(trimmed_history());
    let teams: Vec<Team> = TEAMS
        .iter()
        .enumerate()
        .map(|(i, name)| Team { id: 100 + i as i64, name: (*name).into() })
        .collect();
    let anchor = |a: i64, b: i64| if a < b { 0.6 } else { 0.4 };
    let cut = stage_cutoff();
    let started = std::time::Instant::now();
    let matrix = build_matrix(&forecaster, &store, &teams, &[Format::Bo1, Format::Bo3], &anchor, cut).await;
    eprintln!("240 pairwise forecasts in {:?}", started.elapsed());
    assert_eq!(matrix.pairs, 120);
    assert_eq!(matrix.cells.len(), 240);
    // The unknown team's 15 pairings fall back, in both formats, and are marked.
    let unknown = 115;
    assert_eq!(matrix.anchored.len(), 15);
    assert!(matrix.anchored.iter().all(|pair| pair.contains(&unknown)));
    assert!(matches!(matrix.reasons.as_slice(), [Fallback::MissingInputs(_)]), "{:?}", matrix.reasons);
    for (i, cell) in matrix.cells.iter().enumerate() {
        let involved = cell.first == unknown || cell.second == unknown;
        assert_eq!(cell.anchor, involved);
        if cell.anchor {
            let map = anchor(cell.first, cell.second);
            let series = if cell.format == Format::Bo1 { map } else { map * map * (3.0 - 2.0 * map) };
            assert!((cell.p - series).abs() < 1e-12);
            continue;
        }
        // Each forecast is the hook's, for that pairing and format (a sample:
        // every forecast replays the history).
        if i % 9 != 0 {
            continue;
        }
        let name = |id: i64| TEAMS[(id - 100) as usize];
        let p = forecaster
            .pairwise(&store, [name(cell.first), name(cell.second)], cell.format, cut)
            .await
            .unwrap();
        assert_eq!(cell.p, p);
    }
    // The format is an input: Bo3 differs from Bo1 for most pairings.
    let p = |a: i64, b: i64, format| matrix.cells.iter().find(|c| c.first == a && c.second == b && c.format == format).unwrap().p;
    let differ = (100..114)
        .flat_map(|a| ((a + 1)..115).map(move |b| (a, b)))
        .filter(|&(a, b)| p(a, b, Format::Bo1) != p(a, b, Format::Bo3))
        .count();
    assert!(differ > 0, "{differ} of 105");

    // The Rationale says how many pairings fell back and why.
    let forecast = SwissForecast {
        strategy: PickemStrategy::AtLeastFive,
        runs: 200_000,
        expected_points: 4.5,
        p_at_least_five: 0.387,
    };
    let why = rationale(&forecaster, &matrix, Some(&forecast));
    assert_eq!(why["anchor_pairs"], 15);
    assert_eq!(why["pairs"], 120);
    let en = why["summary"]["en"].as_str().unwrap();
    assert!(en.starts_with("Pick'em from the calibrated forecaster lgbm-ext 2026-11-01"), "{en}");
    assert!(en.contains("at least 5 correct") && en.contains("38.7%"), "{en}");
    assert!(en.contains("15 of 120 pairings fell back to the anchor (missing inputs"), "{en}");
    assert!(why["summary"]["ru"].as_str().unwrap().contains("15 из 120"));
    assert!(why["summary"]["uk"].as_str().unwrap().contains("15 з 120"));
}

#[tokio::test]
async fn without_a_model_every_pairing_falls_back_and_says_why() {
    let missing = tempfile::tempdir().unwrap();
    let forecaster = LiveForecaster::load(Variant::LgbmExt, missing.path(), "s");
    let teams: Vec<Team> = TEAMS.iter().enumerate().map(|(i, n)| Team { id: i as i64 + 1, name: (*n).into() }).collect();
    let matrix = build_matrix(&forecaster, &FixtureStore(FeatureRows::default()), &teams, &[Format::Bo3], &|_, _| 0.5, stage_cutoff()).await;
    assert!(!matrix.forecasted());
    assert_eq!(matrix.anchored.len(), 120);
    let why = rationale(&forecaster, &matrix, None);
    let en = why["summary"]["en"].as_str().unwrap();
    assert!(en.starts_with("No forecast from lgbm-ext (no model file:") && en.contains("all 120 pairings"), "{en}");
    assert!(why["summary"]["ru"].as_str().unwrap().contains("нет файла модели"));
    assert!(why["summary"]["uk"].as_str().unwrap().contains("немає файлу моделі"));
    assert!(why.get("p_at_least_five").is_none());
}

#[test]
fn the_forecaster_pickem_is_opt_in_for_forecaster_bots_only() {
    let dir = tempfile::tempdir().unwrap();
    let load = |bots: Value, pickem: Value| {
        let path = dir.path().join("config.json");
        std::fs::write(&path, json!({"platform_url": "http://localhost", "audit_file": "a.db",
            "vrs_files": [], "bots": bots, "pickem_forecast": pickem}).to_string()).unwrap();
        Config::load(path)
    };
    let forecaster = json!({"bot_key": "f", "nickname": "f", "invite_links": [],
        "policy": {"Forecaster": {"variant": "lgbm-ext", "models": models()}}});
    let vrs = json!({"bot_key": "v", "nickname": "v", "invite_links": [], "policy": "VrsOnly"});
    let config = load(json!([forecaster, vrs]), json!({"f": {}})).unwrap();
    assert_eq!(config.pickem_forecast["f"], PickemForecastConfig::default());
    assert_eq!(config.pickem_forecast["f"].runs, 200_000);
    assert_eq!(config.pickem_forecast["f"].strategy, PickemStrategy::AtLeastFive);
    assert!(!config.pickem_forecast.contains_key("v"));
    let a = load(json!([forecaster]), json!({"f": {"strategy": "expected_points", "runs": 50000}})).unwrap();
    assert_eq!(a.pickem_forecast["f"].strategy, PickemStrategy::ExpectedPoints);
    // Only a forecaster bot, a known bot, a sane run count.
    assert!(load(json!([vrs]), json!({"v": {}})).is_err());
    assert!(load(json!([forecaster]), json!({"x": {}})).is_err());
    assert!(load(json!([forecaster]), json!({"f": {"runs": 10}})).is_err());
    assert!(load(json!([forecaster]), json!({"f": {"strategy": "c"}})).is_err());
    // The shipped profiles opt no bot in.
    let shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/../deploy/sidecar");
    for entry in std::fs::read_dir(shipped).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        assert!(!text.contains("pickem_forecast"), "{}", entry.path().display());
    }
}

// ---------------------------------------------------------------- Seam 1

/// A League on a 16-team Swiss Stage (Bo1 opening) with three bots: the
/// default VRS bot, a forecaster bot that opted into the forecaster Pick'em,
/// and one that opted in but has no model file.
#[tokio::test]
async fn a_forecaster_bot_submits_strategy_b_and_without_a_forecast_the_default_pickem() {
    let h = Harness::new().await;
    let t0: Instant = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(t0);
    let start = t0 + Duration::hours(4);
    let mut builder = EventSnapshotBuilder::new(8302, "Major")
        .stage(StageKind::Swiss, "Stage 1")
        .format(MatchFormat::Bo1);
    for i in 0..8 {
        builder = builder.swiss_match(101 + i as i64, (1, 0, 0), TEAMS[i], TEAMS[i + 8], start);
    }
    h.app.source.put_event(builder.build(t0));
    let alice = h.app.user("Alice").await;
    let league = alice.post("/api/leagues", &json!({"name": "Pick'em", "event_id": 8302})).await.json();
    let invite = format!("{}/join/{}", h.base, league["invite_token"].as_str().unwrap());
    poller::tick(&h.app.state).await;

    let dir = tempfile::tempdir().unwrap();
    let missing = tempfile::tempdir().unwrap();
    let vrs = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vrs/standings_global_2026_11_02.md");
    let bot = |key: &str, policy: Value| json!({"bot_key": key, "nickname": key, "invite_links": [invite], "policy": policy});
    let forecaster = |dir: &Path| json!({"Forecaster": {"variant": "lgbm-ext", "models": dir}});
    let path = dir.path().join("config.json");
    std::fs::write(&path, json!({
        "platform_url": h.base, "audit_file": dir.path().join("audit.db"), "vrs_files": [vrs],
        "bots": [bot("vrsbot", json!("VrsOnly")), bot("forecastbot", forecaster(&models())), bot("nomodel", forecaster(missing.path()))],
        // Fewer runs than live (200,000) to keep the debug test quick.
        "pickem_forecast": {"forecastbot": {"runs": 20000}, "nomodel": {"runs": 20000}},
    }).to_string()).unwrap();
    let mut sidecar = Sidecar::from_config(Config::load(path).unwrap(), TEST_BOT_SECRET.into(), h.clock()).await.unwrap();
    sidecar.ports.odds = h.scripts.clone();
    sidecar.ports.context = h.scripts.clone();
    sidecar.ports.llm = h.scripts.clone();
    sidecar.feature_store = Arc::new(FixtureStore(trimmed_history()));

    h.tick(&mut sidecar, t0).await.unwrap();
    assert!(sidecar.audit.failures().await.unwrap().is_empty(), "{:?}", sidecar.audit.failures().await.unwrap());
    let submitted = submitted_pickems(&sidecar.audit).await.unwrap();
    let by_bot: HashMap<&str, _> = submitted.iter().map(|s| (s.bot.as_str(), s)).collect();
    assert_eq!(by_bot.len(), 3, "{submitted:?}");

    // The default bot: unchanged, no Rationale.
    assert!(by_bot["vrsbot"].rationale.is_none());
    // No model file: every pairing fell back, and the Pick'em is the default one.
    let nomodel = by_bot["nomodel"];
    assert_eq!(nomodel.payload, by_bot["vrsbot"].payload);
    let why = nomodel.rationale.as_ref().unwrap();
    assert_eq!(why["anchor_pairs"], 120);
    assert!(why["summary"]["en"].as_str().unwrap().starts_with("No forecast from lgbm-ext (no model file"), "{why}");
    // The forecaster bot: strategy B over the forecaster's matrix, the
    // unknown team's pairings from the anchor.
    let fc = by_bot["forecastbot"];
    let why = fc.rationale.as_ref().unwrap();
    assert_eq!(why["strategy"], "at_least_five");
    assert_eq!(why["runs"], 20000);
    assert_eq!(why["anchor_pairs"], 15);
    let p5 = why["p_at_least_five"].as_f64().unwrap();
    assert!(p5 > 0.0 && p5 < 1.0, "{why}");
    let en = why["summary"]["en"].as_str().unwrap();
    assert!(en.contains("15 of 120 pairings fell back to the anchor"), "{en}");
    // A valid Pick'em the server accepted: 2 + 2 + 6 distinct Stage teams.
    let mut ids: Vec<i64> = ["three_nil", "zero_three", "advance"]
        .iter()
        .flat_map(|k| fc.payload[k].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()))
        .collect();
    assert_eq!(ids.len(), 10);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 10);
    let view = alice.get(&format!("/api/leagues/{}/stages/1/pickem", league["id"])).await.json();
    assert_eq!(view["submitted"], 3, "{view}");
}



/// What a live Stage costs: the 240-forecast matrix on the whole fixture
/// history (12,753 results, 7,623 HLTV records), then the 200,000-run
/// strategy B solve.
#[tokio::test]
#[ignore = "heavy: the full-history matrix; run in release, see the module doc"]
async fn full_history_matrix_and_solve_runtime() {
    let forecaster = LiveForecaster::load(Variant::LgbmExt, &models(), "s");
    let teams: Vec<Team> = TEAMS.iter().enumerate().map(|(i, n)| Team { id: 100 + i as i64, name: (*n).into() }).collect();
    /// The fixture store, timing its own work (cloning the whole history).
    struct Timed(FixtureStore, std::sync::Mutex<std::time::Duration>);
    #[async_trait]
    impl FeatureSource for Timed {
        async fn rows(&self, request: &FeatureRequest) -> Result<FeatureRows> {
            let t = std::time::Instant::now();
            let rows = self.0.rows(request).await;
            *self.1.lock().unwrap() += t.elapsed();
            rows
        }

        async fn batch(&self, requests: &[FeatureRequest]) -> Result<kallbet_ai::forecaster_features::store::FeatureBatch> {
            let t = std::time::Instant::now();
            let batch = self.0.batch(requests).await;
            *self.1.lock().unwrap() += t.elapsed();
            batch
        }
    }
    let store = Timed(FixtureStore(history()), Default::default());
    let started = std::time::Instant::now();
    let matrix = build_matrix(&forecaster, &store, &teams, &[Format::Bo1, Format::Bo3], &|_, _| 0.5, stage_cutoff()).await;
    let in_store = *store.1.lock().unwrap();
    eprintln!("full-history matrix: {} forecasts in {:?} ({in_store:?} of it in the fixture store) on {} threads",
        matrix.cells.len(), started.elapsed(), std::thread::available_parallelism().map_or(1, |n| n.get()));
    assert_eq!(matrix.anchored.len(), 15);
    let stage = &reference().stages[0];
    let started = std::time::Instant::now();
    let plan = ForecastPlan { strategy: PickemStrategy::AtLeastFive, runs: 200_000 };
    MonteCarloPickemSolver::seeded(33).solve_forecast(&stage.view(), &[], &stage.series(), plan, stage.cut()).unwrap().unwrap();
    eprintln!("200,000-run strategy B solve: {:?}", started.elapsed());
}

