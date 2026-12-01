//! Ticket #72 (spec #67): the calibrated forecaster on a live bot. At the
//! forecaster's seam, with the fixture-backed feature store and the exported
//! fixture models: its probabilities and picks equal the Python predictions
//! on the fixture Matches (`picks.json`, see `tests/fixtures/forecaster/README.md`),
//! it reads only rows observed before the cutoff, and each fallback names its
//! reason. Seam 1: the real scheduler against the in-process server, with the
//! default profile unchanged and the DP catch-up fed the forecaster's p.
mod support;
use async_trait::async_trait;
use chrono::{DateTime, Duration};
use flate2::read::GzDecoder;
use kallbet::{
    domain::{EventId, MatchId, StageKind},
    poller,
    testing::{EventSnapshotBuilder, TEST_BOT_SECRET},
};
use kallbet_ai::{
    adapters::{http::HttpPlatform, lab::MatchView},
    forecaster::live::{Fallback, FeatureSource, LiveForecaster, Variant},
    forecaster_features::store::{
        FeatureRequest, FeatureRows, Observation, PageFacts, ResultRow, VrsEstimate,
    },
    *,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use support::Harness;

const VARIANTS: [(Variant, &str); 3] = [
    (Variant::LgbmExt, "lgbm-ext"),
    (Variant::LogregExt, "logreg-ext"),
    (Variant::Ensemble, "ensemble"),
];

fn models() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster")
}

#[derive(Deserialize)]
struct Fixture {
    #[serde(flatten)]
    history: FeatureRows,
    cases: Vec<Case>,
}

#[derive(Deserialize, Clone)]
struct Case {
    request: FeatureRequest,
    market: Vec<Observation<f64>>,
    vrs: Vec<Observation<VrsEstimate>>,
    pages: Vec<Observation<PageFacts>>,
}

#[derive(Deserialize)]
struct Picks {
    cases: Vec<HashMap<String, Value>>,
}

fn fixture() -> Fixture {
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    serde_json::from_slice(&json).unwrap()
}

fn rows_of(history: &FeatureRows, case: &Case) -> FeatureRows {
    let mut rows = history.clone();
    rows.market = case.market.clone();
    rows.vrs = case.vrs.clone();
    rows.pages = case.pages.clone();
    rows
}

/// The feature store backed by fixture rows (the SQLite adapter is #69's).
#[derive(Clone)]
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

struct FailingStore;
#[async_trait]
impl FeatureSource for FailingStore {
    async fn rows(&self, _: &FeatureRequest) -> Result<FeatureRows> {
        Err("database is locked".into())
    }
}

fn knows_both(rows: &FeatureRows, request: &FeatureRequest) -> bool {
    request.teams.iter().all(|team| {
        rows.results
            .iter()
            .any(|r| r.finished_at < request.cutoff && r.teams.contains(team))
    })
}

fn instant(micros: i64) -> Instant {
    DateTime::from_timestamp_micros(micros).unwrap()
}

// ---------------------------------------------------------------- the forecaster's seam

#[tokio::test]
async fn forecaster_picks_equal_the_python_predictions_on_fixture_matches() {
    let Fixture { history, cases } = fixture();
    let picks: Picks = serde_json::from_str(include_str!("fixtures/forecaster/picks.json")).unwrap();
    assert_eq!(picks.cases.len(), cases.len());
    let forecasters = VARIANTS.map(|(variant, name)| {
        let forecaster = LiveForecaster::load(variant, &models(), "s");
        assert!(forecaster.identity().starts_with(&format!("{name}/")));
        (forecaster, name)
    });
    let (mut compared, mut missing, mut max_error) = (0, 0, 0.0_f64);
    let mut rows = history;
    for (i, (case, python)) in cases.iter().zip(&picks.cases).enumerate() {
        assert_eq!(python["cutoff"], case.request.cutoff);
        rows.market = case.market.clone();
        rows.vrs = case.vrs.clone();
        rows.pages = case.pages.clone();
        let known = knows_both(&rows, &case.request);
        // The ensemble recomputes both feature sets: a sample is enough for it.
        let checked = if i % 10 == 0 { &forecasters[..] } else { &forecasters[..2] };
        for (forecaster, name) in checked {
            let expected = python[*name].as_f64().unwrap();
            let forecast = forecaster.forecast_rows(&case.request, &rows);
            if !known {
                // A team the store knows no finished Match of: the anchor decides.
                assert!(matches!(forecast, Err(Fallback::MissingInputs(_))), "{forecast:?}");
                missing += 1;
                continue;
            }
            let p = forecast.unwrap();
            let error = (p - expected).abs();
            assert!(error <= 1e-6, "{name} {:?}: Rust {p}, Python {expected}", case.request);
            max_error = max_error.max(error);
            compared += 1;

            // The pick and its stated chance are the Python prediction's.
            let game = Match {
                event_id: 1,
                id: case.request.match_id.unwrap_or(0),
                team_a: Team { id: 1, name: case.request.teams[0].clone() },
                team_b: Team { id: 2, name: case.request.teams[1].clone() },
                format: case.request.format,
                scheduled_start: None,
            };
            let view = MatchView::live(game, instant(case.request.cutoff), None, None);
            let outcome = kallbet_ai::forecaster::live::Outcome {
                live: kallbet_ai::promotion::Live {
                    probability: Some(p),
                    available: true,
                    reason: None,
                },
                fallback: None,
            };
            let pick = forecaster
                .prediction(&view, &outcome, Tier::PreLock)
                .unwrap()
                .unwrap();
            assert_eq!(pick.team_id, if expected >= 0.5 { 1 } else { 2 });
            let p_win = pick.rationale["p_win"].as_f64().unwrap();
            assert!((p_win - expected.max(1.0 - expected)).abs() <= 1e-6);
        }
    }
    // 152 fixture Matches with both teams known; cases 0, 132 and 150 have a
    // team without history. The ensemble runs on every tenth case.
    assert_eq!(missing, 3 + 2 + 3);
    assert_eq!(compared, 2 * 152 + 14);
    eprintln!("{compared} forecasts compared with Python, maximum absolute error {max_error:.3e}");
    // Through the store port too.
    let case = &cases[1];
    let p = forecasters[0].0.forecast(&FixtureStore(rows_of(&fixture().history, case)), &case.request).await.unwrap();
    assert!((p - picks.cases[1]["lgbm-ext"].as_f64().unwrap()).abs() <= 1e-6);
}

#[tokio::test]
async fn the_pickem_hook_gives_pairwise_probabilities_for_hypothetical_pairings() {
    let Fixture { history, cases } = fixture();
    let picks: Picks = serde_json::from_str(include_str!("fixtures/forecaster/picks.json")).unwrap();
    let mut seen = 0;
    for (case, python) in cases.iter().zip(&picks.cases) {
        if case.request.match_id.is_some() || !knows_both(&history, &case.request) {
            continue;
        }
        let tier = case.request.tier.clone().unwrap();
        let forecaster = LiveForecaster::load(Variant::LgbmExt, &models(), &tier);
        let [a, b] = case.request.teams.each_ref().map(String::as_str);
        let cutoff = instant(case.request.cutoff);
        let mut rows = rows_of(&history, case);
        let p = forecaster
            .pairwise(&FixtureStore(rows.clone()), [a, b], case.request.format, cutoff)
            .await
            .unwrap();
        let expected = python["lgbm-ext"].as_f64().unwrap();
        assert!((p - expected).abs() <= 1e-6, "{a} v {b}: Rust {p}, Python {expected}");
        // No Match page for a pairing: a page in the store changes nothing.
        rows.pages.push(Observation {
            observed_at: case.request.cutoff - 1,
            value: PageFacts {
                match_id: 1,
                team_ids: [1, 2],
                lan: Some(true),
                details: json!({"notes": {"stage": ["Grand final"]}}),
            },
        });
        let again = forecaster
            .pairwise(&FixtureStore(rows), [a, b], case.request.format, cutoff)
            .await
            .unwrap();
        assert_eq!(p, again);
        seen += 1;
    }
    assert_eq!(seen, 4);
}

#[tokio::test]
async fn the_live_forecast_reads_only_rows_before_the_match_cutoff() {
    let Fixture { history, .. } = fixture();
    let forecaster = LiveForecaster::load(Variant::Ensemble, &models(), "s");
    let cutoff: Instant = "2026-11-24T03:38:00Z".parse().unwrap();
    let game = Match {
        event_id: 1,
        id: 42,
        team_a: Team { id: 1, name: "MOUZ".into() },
        team_b: Team { id: 2, name: "Team Vitality".into() },
        format: Format::Bo3,
        scheduled_start: None,
    };
    let request = forecaster.request(&game, cutoff);
    assert_eq!(request.teams, ["mouz".to_string(), "vitality".to_string()]);
    assert_eq!(request.cutoff, cutoff.timestamp_micros());
    let quote = AsOf::new(0.40, cutoff - Duration::minutes(5), cutoff).unwrap();
    let before = forecaster
        .forecast_match(&FixtureStore(history.clone()), &game, cutoff, Some(&quote))
        .await
        .unwrap()
        .unwrap();
    // Rows finished or observed at or after the cutoff are invisible.
    let mut later = history.clone();
    let at = request.cutoff;
    for (i, t) in [at, at + 1].into_iter().enumerate() {
        later.results.push(ResultRow {
            match_id: 900 + i as i64,
            finished_at: t,
            cutoff: t - 1,
            teams: request.teams.clone(),
            a_won: true,
            scores: Some([2, 0]),
            lan: Some(true),
        });
        later.market.push(Observation { observed_at: t, value: 0.99 });
        later.vrs.push(Observation {
            observed_at: t,
            value: VrsEstimate { series_p: 0.99, points: [2500, 1000] },
        });
        later.ranking_weeks.push(Observation { observed_at: t, value: vec![] });
    }
    let same = forecaster
        .forecast_match(&FixtureStore(later), &game, cutoff, Some(&quote))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(before, same);
    // The live market quote is the newest market row, and it counts.
    let none = forecaster
        .forecast_match(&FixtureStore(history.clone()), &game, cutoff, None)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(before, none);
    // A quote observed after the cutoff is a leak, not an input.
    let leak = AsOf::new(0.40, cutoff + Duration::minutes(1), cutoff + Duration::hours(1)).unwrap();
    let e = forecaster
        .forecast_match(&FixtureStore(history), &game, cutoff, Some(&leak))
        .await
        .unwrap_err();
    assert!(e.is::<TemporalLeakError>(), "{e}");
}

/// A forecaster, its store, the reason's English detail and the reason in en/ru/uk.
type FallbackCase = (LiveForecaster, Box<dyn FeatureSource>, &'static str, [&'static str; 3]);

/// Copies the fixture models into a temporary directory, after `edit`.
fn edited_models(edit: impl FnOnce(&Path)) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for entry in std::fs::read_dir(models()).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, dir.path().join(path.file_name().unwrap())).unwrap();
    }
    edit(dir.path());
    dir
}

fn view_of(game: Match, cutoff: Instant) -> MatchView {
    let signal = AsOf::new(Signal { map: 0.6, series: 0.7 }, cutoff - Duration::hours(1), cutoff)
        .unwrap();
    MatchView::live(game, cutoff, Some(signal), None)
}

fn mouz_vitality() -> Match {
    Match {
        event_id: 1,
        id: 42,
        team_a: Team { id: 1, name: "MOUZ".into() },
        team_b: Team { id: 2, name: "Vitality".into() },
        format: Format::Bo3,
        scheduled_start: None,
    }
}

#[tokio::test]
async fn each_fallback_decides_from_the_anchor_and_names_its_reason_in_three_languages() {
    let Fixture { history, .. } = fixture();
    let cutoff: Instant = "2026-11-24T03:38:00Z".parse().unwrap();
    let store = FixtureStore(history.clone());

    // Available: the calibrated percentage, the model's name and version.
    let forecaster = LiveForecaster::load(Variant::LgbmExt, &models(), "s");
    assert_eq!(forecaster.label(), "lgbm-ext 2026-11-01");
    let view = view_of(mouz_vitality(), cutoff);
    let outcome = forecaster.live(&store, &view).await.unwrap();
    assert!(outcome.live.available && outcome.fallback.is_none());
    let p = outcome.live.probability.unwrap();
    let pick = forecaster.prediction(&view, &outcome, Tier::Draft).unwrap().unwrap();
    let percent = format!("{:.1}", p.max(1.0 - p) * 100.0);
    let summary = &pick.rationale["summary"];
    let en = summary["en"].as_str().unwrap();
    assert!(en.starts_with("Calibrated forecaster lgbm-ext 2026-11-01"), "{en}");
    assert!(en.contains(&format!("{percent}%")), "{en}");
    for lang in ["ru", "uk"] {
        let text = summary[lang].as_str().unwrap();
        assert!(text.contains("lgbm-ext 2026-11-01"), "{text}");
        assert!(text.contains(&format!("{}%", percent.replace('.', ","))), "{text}");
    }
    assert!(summary["ru"].as_str().unwrap().starts_with("Калиброванный прогноз"));
    assert!(summary["uk"].as_str().unwrap().starts_with("Калібрований прогноз"));
    assert_eq!(pick.rationale["preliminary"], true);
    let ensemble = LiveForecaster::load(Variant::Ensemble, &models(), "s");
    assert_eq!(ensemble.label(), "ensemble (lgbm-ext + logreg-ext) 2026-11-01");

    let anchor = view.anchor().unwrap().unwrap();
    let no_logreg = edited_models(|dir| std::fs::remove_file(dir.join("logreg-ext.json")).unwrap());
    let no_booster = edited_models(|dir| std::fs::remove_file(dir.join("lgbm-ext.txt")).unwrap());
    let reordered = edited_models(|dir| {
        let path = dir.join("logreg-ext.json");
        let mut meta: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        meta["features"].as_array_mut().unwrap().swap(1, 2);
        std::fs::write(&path, meta.to_string()).unwrap();
    });
    let cases: Vec<FallbackCase> = vec![
        // No model file.
        (
            LiveForecaster::load(Variant::Ensemble, no_logreg.path(), "s"),
            Box::new(store.clone()),
            "no model file",
            ["no model file", "нет файла модели", "немає файлу моделі"],
        ),
        (
            LiveForecaster::load(Variant::LgbmExt, no_booster.path(), "s"),
            Box::new(store.clone()),
            "no model file",
            ["no model file", "нет файла модели", "немає файлу моделі"],
        ),
        // A model whose feature order differs from the code's.
        (
            LiveForecaster::load(Variant::LogregExt, reordered.path(), "s"),
            Box::new(store.clone()),
            "feature order",
            ["feature order differs", "порядок признаков", "порядок ознак"],
        ),
        // Missing inputs: the store fails, or knows neither team.
        (
            LiveForecaster::load(Variant::LgbmExt, &models(), "s"),
            Box::new(FailingStore),
            "database is locked",
            ["missing inputs", "не хватает входных данных", "бракує вхідних даних"],
        ),
        (
            LiveForecaster::load(Variant::LgbmExt, &models(), "s"),
            Box::new(FixtureStore(FeatureRows::default())),
            "no finished Match of mouz",
            ["missing inputs", "не хватает входных данных", "бракує вхідних даних"],
        ),
    ];
    for (forecaster, store, detail, [en, ru, uk]) in cases {
        let outcome = forecaster.live(store.as_ref(), &view).await.unwrap();
        assert!(!outcome.live.available);
        assert_eq!(outcome.live.probability, Some(anchor));
        let why = outcome.fallback.clone().unwrap();
        assert!(why.to_string().contains(detail), "{why}");
        let pick = forecaster.prediction(&view, &outcome, Tier::PreLock).unwrap().unwrap();
        assert_eq!(pick.team_id, if anchor >= 0.5 { 1 } else { 2 });
        assert!((pick.rationale["p_win"].as_f64().unwrap() - anchor.max(1.0 - anchor)).abs() < 1e-12);
        let summary = &pick.rationale["summary"];
        let text = summary["en"].as_str().unwrap();
        assert!(text.starts_with("No forecast from") && text.contains(en) && text.contains(detail), "{text}");
        assert!(text.contains("the anchor decided"), "{text}");
        assert!(summary["ru"].as_str().unwrap().contains(ru), "{summary}");
        assert!(summary["ru"].as_str().unwrap().contains("решила базовая оценка"), "{summary}");
        assert!(summary["uk"].as_str().unwrap().contains(uk), "{summary}");
        assert!(summary["uk"].as_str().unwrap().contains("вирішила базова оцінка"), "{summary}");
    }
}

// ---------------------------------------------------------------- Seam 1: the live bot

struct Scripted {
    inner: HttpPlatform,
    standing: Mutex<Option<Standing>>,
}
#[async_trait]
impl LeaguePlatform for Scripted {
    async fn login(&self, bot: &BotProfile) -> Result<String> {
        self.inner.login(bot).await
    }
    async fn join(&self, token: &str, invite: &str) -> Result<Join> {
        self.inner.join(token, invite).await
    }
    async fn leagues(&self, token: &str) -> Result<Vec<i64>> {
        self.inner.leagues(token).await
    }
    async fn matches(&self, token: &str, league: i64) -> Result<Vec<(Match, bool)>> {
        self.inner.matches(token, league).await
    }
    async fn match_cards(&self, token: &str, league: i64) -> Result<Vec<MatchCard>> {
        self.inner.match_cards(token, league).await
    }
    async fn submit(&self, token: &str, league: i64, game: i64, pick: &Prediction) -> Result<()> {
        self.inner.submit(token, league, game, pick).await
    }
    async fn standing(&self, _: &str, _: i64) -> Result<Option<Standing>> {
        Ok(self.standing.lock().unwrap().clone())
    }
    async fn results(&self, token: &str, league: i64) -> Result<Vec<MatchOutcome>> {
        self.inner.results(token, league).await
    }
}

fn bot(key: &str, policy: Value, invite: &str) -> Value {
    json!({"bot_key": key, "nickname": key, "invite_links": [invite], "policy": policy})
}

fn forecaster_policy(variant: &str, dir: &Path) -> Value {
    json!({"Forecaster": {"variant": variant, "models": dir}})
}

struct Live {
    h: Harness,
    sidecar: Sidecar,
    human: kallbet::testing::TestClient,
    path: String,
    start: Instant,
    _dir: tempfile::TempDir,
}

/// A League on MOUZ v Vitality with the bots of `bots(invite)`.
async fn live(
    bots: impl FnOnce(&str) -> Value,
    catch_up: Value,
    standing: Option<Standing>,
) -> Live {
    let h = Harness::new().await;
    let dir = tempfile::tempdir().unwrap();
    let now: Instant = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(now);
    let start = now + Duration::hours(4);
    h.app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", start)
            .build(now),
    );
    let human = h.app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name": "Friends", "event_id": 99}))
        .await
        .json();
    let id = league["id"].as_i64().unwrap();
    let invite = format!("{}/join/{}", h.base, league["invite_token"].as_str().unwrap());
    poller::tick(&h.app.state).await;
    let vrs = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/vrs/standings_global_2026_11_02.md"
    );
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        json!({"platform_url": h.base, "audit_file": dir.path().join("audit.db"),
               "vrs_files": [vrs], "bots": bots(&invite), "catch_up": catch_up})
        .to_string(),
    )
    .unwrap();
    let mut sidecar =
        Sidecar::from_config(Config::load(path).unwrap(), TEST_BOT_SECRET.into(), h.clock())
            .await
            .unwrap();
    sidecar.ports.platform = Arc::new(Scripted {
        inner: HttpPlatform::new(&h.base, TEST_BOT_SECRET.into()).unwrap(),
        standing: Mutex::new(standing),
    });
    sidecar.ports.odds = h.scripts.clone();
    sidecar.ports.context = h.scripts.clone();
    sidecar.ports.llm = h.scripts.clone();
    sidecar.feature_store = Arc::new(FixtureStore(fixture().history));
    Live {
        h,
        sidecar,
        human,
        path: format!("/api/leagues/{id}/matches"),
        start,
        _dir: dir,
    }
}

impl Live {
    /// The bots' revealed picks on Match 42 by nickname, after a human's early Reveal.
    async fn picks(&mut self, bots: usize) -> (Instant, HashMap<String, Value>) {
        let at = self.start - Duration::minutes(22);
        assert_eq!(self.h.tick(&mut self.sidecar, at).await.unwrap(), bots);
        let put = self
            .human
            .put(&format!("{}/42/prediction", self.path), &json!({"team_id": 2}))
            .await;
        assert!(put.status.is_success());
        self.h.app.clock.advance(Duration::minutes(5));
        let view = self.human.get(&self.path).await.json();
        let revealed = view["stages"][0]["groups"][0]["matches"][0]["predictions"]["revealed"]
            .as_array()
            .unwrap()
            .clone();
        let picks = revealed
            .into_iter()
            .filter_map(|p| Some((p["nickname"].as_str()?.to_owned(), p)))
            .collect();
        (at, picks)
    }
}

#[test]
fn the_forecaster_is_opt_in_per_bot_and_the_default_profile_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let write = |bots: Value, catch_up: Value| {
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            json!({"platform_url": "http://localhost", "audit_file": "a.db", "vrs_files": [],
                   "bots": bots, "catch_up": catch_up})
            .to_string(),
        )
        .unwrap();
        Config::load(path)
    };
    // The shipped profile: no bot runs the forecaster.
    let shipped = concat!(env!("CARGO_MANIFEST_DIR"), "/../deploy/sidecar");
    let mut profiles = 0;
    for entry in std::fs::read_dir(shipped).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        profiles += usize::from(text.contains("\"policy\""));
        assert!(!text.contains("Forecaster"), "{}", entry.path().display());
    }
    assert!(profiles > 0);
    for (variant, _) in VARIANTS {
        let name = variant.label();
        let config = write(json!([bot("f", forecaster_policy(name, &models()), "")]), json!({})).unwrap();
        assert!(matches!(&config.bots[0].policy, Policy::Forecaster { variant: v, event_tier, .. }
            if *v == variant && event_tier == "s"));
    }
    // The DP takes the forecaster as a calibrated input.
    write(json!([bot("f", forecaster_policy("ensemble", &models()), "")]), json!({"f": {}})).unwrap();
    assert!(write(json!([bot("f", forecaster_policy("xgb", &models()), "")]), json!({})).is_err());
    let policy = json!({"Forecaster": {"variant": "lgbm-ext", "models": models(), "event_tier": "x"}});
    assert!(write(json!([bot("f", policy, "")]), json!({})).is_err());
}

#[tokio::test]
async fn a_forecaster_bot_submits_the_calibrated_pick_beside_an_unchanged_default_bot() {
    let models = models();
    let mut l = live(
        |invite| {
            json!([
                bot("forecaster", forecaster_policy("ensemble", &models), invite),
                bot("vrs", json!("VrsOnly"), invite),
            ])
        },
        json!({}),
        None,
    )
    .await;
    let (at, picks) = l.picks(2).await;
    let forecaster = LiveForecaster::load(Variant::Ensemble, &models, "s");
    let game = mouz_vitality();
    let p = forecaster
        .forecast_match(&FixtureStore(fixture().history), &game, at, None)
        .await
        .unwrap()
        .unwrap();
    let pick = &picks["forecaster"];
    let p_win = pick["rationale"]["p_win"].as_f64().unwrap();
    assert!((p_win - p.max(1.0 - p)).abs() < 1e-12, "{pick} {p}");
    let en = pick["rationale"]["summary"]["en"].as_str().unwrap();
    assert!(en.starts_with("Calibrated forecaster ensemble (lgbm-ext + logreg-ext) 2026-11-01"), "{en}");
    // The default profile is untouched: the VRS bot's Rationale is its own.
    let vrs = picks["vrs"]["rationale"]["summary"]["en"].as_str().unwrap_or_default();
    assert!(!vrs.contains("forecaster"), "{vrs}");
    assert!(l.sidecar.audit.failures().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_dp_catch_up_takes_the_forecasters_probability_and_still_refuses_the_raw_anchor() {
    let models = models();
    let missing = tempfile::tempdir().unwrap();
    let missing_path = missing.path().to_owned();
    // Tied with the leader, this Match the last result to come (a tie for
    // first counts as first). The forecaster makes Vitality a narrow favourite
    // (51%) against the anchor's consensus (MOUZ, from the Valve rating):
    // following the consensus keeps the tie unless the opponent breaks from
    // it, so with the forecaster's p the DP takes the forecaster's underdog.
    let mut l = live(
        |invite| {
            json!([
                bot("plainbot", forecaster_policy("lgbm-ext", &models), invite),
                bot("dpbot", forecaster_policy("lgbm-ext", &models), invite),
                bot("anchorbot", forecaster_policy("lgbm-ext", &missing_path), invite),
                bot("anchordpbot", forecaster_policy("lgbm-ext", &missing_path), invite),
            ])
        },
        json!({"dpbot": {}, "anchordpbot": {}}),
        Some(Standing { own: 4, opponents: vec![4], unpublished: 1 }),
    )
    .await;
    let (at, picks) = l.picks(4).await;
    let forecaster = LiveForecaster::load(Variant::LgbmExt, &models, "s");
    let p = forecaster
        .forecast_match(&FixtureStore(fixture().history), &mouz_vitality(), at, None)
        .await
        .unwrap()
        .unwrap();
    let (plain, dp) = (&picks["plainbot"], &picks["dpbot"]);
    assert_ne!(plain["team_id"], dp["team_id"], "{plain} {dp}");
    // The DP's p is the forecaster's: the flipped pick states 1 - p of the favourite.
    let p_plain = plain["rationale"]["p_win"].as_f64().unwrap();
    let p_dp = dp["rationale"]["p_win"].as_f64().unwrap();
    assert!((p_plain - p.max(1.0 - p)).abs() < 1e-12, "{p_plain} {p}");
    assert!((p_dp - p.min(1.0 - p)).abs() < 1e-12, "{p_dp} {p}");
    assert!(dp["rationale"]["summary"]["en"].as_str().unwrap().starts_with("Catch-up:"));
    // No model file: the anchor decides, and the DP refuses the raw anchor.
    let (anchor_plain, anchor_dp) = (&picks["anchorbot"], &picks["anchordpbot"]);
    assert_eq!(anchor_plain["team_id"], anchor_dp["team_id"]);
    assert_eq!(anchor_plain["rationale"], anchor_dp["rationale"]);
    let en = anchor_dp["rationale"]["summary"]["en"].as_str().unwrap();
    assert!(en.starts_with("No forecast from lgbm-ext") && en.contains("no model file"), "{en}");
}

#[tokio::test]
async fn a_forecast_is_logged_when_made_and_scored_once_when_the_match_finishes() {
    let models = models();
    let mut l = live(
        |invite| {
            json!([
                bot("forecaster", forecaster_policy("ensemble", &models), invite),
                bot("vrs", json!("VrsOnly"), invite),
            ])
        },
        json!({}),
        None,
    )
    .await;
    let (at, _) = l.picks(2).await;
    // Only the forecaster bot is logged, once, with the anchor at the same instant.
    let before = l.sidecar.audit.forecaster_metrics(None).await.unwrap();
    assert_eq!(before.len(), 1);
    let v = &before[0];
    assert_eq!((v.variant.as_str(), v.model_version.as_str()), ("ensemble", "2026-11-01"));
    assert_eq!((v.forecasts, v.scored), (1, 0));
    assert_eq!(v.fallbacks.total, 0);

    // MOUZ beat Vitality 2-0; the next ticks score the forecast, exactly once.
    l.h.app.source.finish(EventId(99), MatchId(42), "MOUZ", (2, 0));
    l.h.app.clock.set(l.start + Duration::hours(3));
    poller::tick(&l.h.app.state).await;
    for minutes in [180, 181] {
        l.h.tick(&mut l.sidecar, l.start + Duration::minutes(minutes)).await.unwrap();
        let after = l.sidecar.audit.forecaster_metrics(None).await.unwrap();
        assert_eq!((after[0].forecasts, after[0].scored), (1, 1), "tick at +{minutes} min after {at}");
    }
    let model = after_model(&l).await;
    assert_eq!(model.n, 1);
    assert!(l.sidecar.audit.unscored_matches("forecaster").await.unwrap().is_empty());
    assert!(l.sidecar.audit.failures().await.unwrap().is_empty());
}

async fn after_model(l: &Live) -> kallbet_ai::monitoring::metrics::Scores {
    l.sidecar.audit.forecaster_metrics(None).await.unwrap().remove(0).model.unwrap()
}
