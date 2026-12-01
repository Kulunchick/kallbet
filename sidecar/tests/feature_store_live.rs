//! Ticket #69 follow-up: the SQLite feature store wired to the live
//! forecaster of #72. The request contract at the seam: the Match id is the
//! KallBet Match id (HLTV's), teams are `team_key`s on both sides, the Event
//! tier comes from PandaScore's tournament, and the live market quote is kept
//! in the store on every tick before the features are read. No network:
//! PandaScore and HLTV inputs are saved responses (`tests/fixtures/research`,
//! `../tests/fixtures/pandascore`, provenance in their READMEs).
use chrono::{Duration, TimeZone, Utc};
use flate2::read::GzDecoder;
use kallbet_ai::adapters::feature_store::{
    SqliteFeatureStore,
    collect::{self, CollectError, FinishedSettings, PandaScoreSource},
    hltv_pages::parse_page,
    records::{stored_page, stored_record},
    store::{FinishedMatch, Side, micros},
};
use kallbet_ai::adapters::hltv_research::parse::parse_match_page;
use kallbet_ai::forecaster::live::{FeatureSource, LiveForecaster, Variant};
use kallbet_ai::forecaster_features::store::{FeatureRequest, FeatureRows, Observation};
use kallbet_ai::{AsOf, Audit, Config, Format, Instant, Match, Result, Sidecar, Team};
use serde_json::{Value, json};
use std::{io::Read, path::Path, sync::Arc, sync::Mutex};

const HEROIC: i64 = 2394774;
const HOUR: i64 = 3_600_000_000;

fn research(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(if name.starts_with("hltv-match-") { "../hltv-client/tests/fixtures/match" } else { "tests/fixtures/research" })
        .join(name);
    let mut out = String::new();
    GzDecoder::new(std::fs::read(path).unwrap().as_slice())
        .read_to_string(&mut out)
        .unwrap();
    out
}

fn models() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster")
}

/// The real PandaScore Match list of IEM Cologne Major 2026 Stage 1
/// (`real-major-stage1-matches.json`), served as the upcoming list.
struct Upcoming(Vec<Value>);
#[async_trait::async_trait]
impl PandaScoreSource for Upcoming {
    async fn past_matches(&self, _: u32) -> Result<Vec<Value>, CollectError> {
        Ok(vec![])
    }
    async fn upcoming_matches(&self, page: u32) -> Result<Vec<Value>, CollectError> {
        Ok(if page == 1 { self.0.clone() } else { vec![] })
    }
}

fn pandascore_stage1() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/fixtures/pandascore/real-major-stage1-matches.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Records every request the forecaster sends to the store.
struct Spy {
    inner: SqliteFeatureStore,
    requests: Mutex<Vec<FeatureRequest>>,
}
#[async_trait::async_trait]
impl FeatureSource for Spy {
    async fn rows(&self, request: &FeatureRequest) -> Result<FeatureRows> {
        self.requests.lock().unwrap().push(request.clone());
        self.inner.rows(request).await
    }
    async fn record_market(
        &self,
        request: &FeatureRequest,
        quote: &Observation<f64>,
        source: &str,
    ) -> Result<bool> {
        FeatureSource::record_market(&self.inner, request, quote, source).await
    }
    async fn event_tier(&self, teams: &[String; 2], start: i64) -> Result<Option<String>> {
        FeatureSource::event_tier(&self.inner, teams, start).await
    }
}

/// History for both teams (PandaScore names), finished well before `start`.
fn history(start: i64) -> Vec<FinishedMatch> {
    let game = |id: i64, a: &str, b: &str, days: i64| FinishedMatch {
        match_id: id,
        tournament_id: None,
        serie_id: None,
        event: None,
        tier: Some("a".into()),
        teams: [Side::named(None, a), Side::named(None, b)],
        format: Some(Format::Bo3),
        scheduled_at: Some(start - days * 24 * HOUR),
        begin_at: Some(start - days * 24 * HOUR),
        cutoff: start - days * 24 * HOUR - HOUR / 4,
        a_won: true,
        scores: Some([2, 1]),
        finished_at: Some(start - days * 24 * HOUR + 2 * HOUR),
    };
    vec![
        game(1, "Heroic", "B8", 10),
        game(2, "Sharks", "B8", 9),
        game(3, "Heroic", "Sharks", 5),
    ]
}

struct Setup {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    spy: Spy,
    /// The KallBet Match as the server lists it: HLTV's id and names.
    game: Match,
    start: Instant,
}

async fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sidecar.db");
    let store = SqliteFeatureStore::open(&path).await.unwrap();
    let html = research("hltv-match-2394774-heroic-vs-sharks.html.gz");
    let rec = parse_match_page(
        HEROIC,
        "https://www.hltv.org/matches/2394774/x",
        Utc::now(),
        &html,
    )
    .unwrap();
    let start = rec.started_at;
    // PandaScore: the upcoming list (tier) and finished history.
    let report = collect::collect_upcoming(
        &store,
        &Upcoming(pandascore_stage1()),
        micros(start) - 48 * HOUR,
        &FinishedSettings::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.matches.inserted, 33);
    store
        .upsert_matches(&history(micros(start)), 1)
        .await
        .unwrap();
    // HLTV: a pre-match view of this Match, keyed by its HLTV id only.
    let page = parse_page(&html);
    let mut view = stored_page(
        &stored_record(&rec, Some(&page)),
        Some(&page),
        micros(start) - 3 * HOUR,
        false,
    )
    .unwrap();
    view.started_at = None;
    store.upsert_pages(&[view], 1).await.unwrap();
    let game = Match {
        event_id: 8040,
        id: HEROIC,
        team_a: Team {
            id: rec.team_a.id,
            name: rec.team_a.name.clone(),
        },
        team_b: Team {
            id: rec.team_b.id,
            name: rec.team_b.name.clone(),
        },
        format: Format::Bo1,
        scheduled_start: Some(start),
    };
    Setup {
        _dir: dir,
        path,
        spy: Spy {
            inner: store,
            requests: Mutex::new(vec![]),
        },
        game,
        start,
    }
}

#[tokio::test]
async fn a_live_match_resolves_to_the_store_keys_tier_and_hltv_page() {
    let s = setup().await;
    // HLTV names ("HEROIC") and PandaScore names ("Heroic") meet on team_key.
    assert_eq!(s.game.team_a.name, "HEROIC");
    let keys: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT team_a_key, team_b_key, tier FROM fs_upcoming_matches WHERE team_a = 'Heroic' OR team_b = 'Heroic'",
    )
    .fetch_all(s.spy.inner.pool())
    .await
    .unwrap();
    let pair = keys
        .iter()
        .find(|(a, b, _)| [a.as_str(), b.as_str()].contains(&"sharks"))
        .unwrap();
    assert_eq!(pair.2.as_deref(), Some("s"));
    // The bot's configured tier is "b"; PandaScore's tournament says "s".
    let forecaster = LiveForecaster::load(Variant::LogregExt, &models(), "b");
    let cutoff = s.start - Duration::minutes(20);
    let forecast = forecaster
        .forecast_match(&s.spy, &s.game, cutoff, None)
        .await
        .unwrap();
    let request = s.spy.requests.lock().unwrap()[0].clone();
    assert_eq!(request.match_id, Some(HEROIC));
    let mut both = request.teams.to_vec();
    both.sort();
    let mut stored = vec![pair.0.clone(), pair.1.clone()];
    stored.sort();
    assert_eq!(both, stored);
    assert_eq!(request.tier.as_deref(), Some("s"));
    // The page is found by the HLTV Match id; history is there for both.
    let rows = s.spy.inner.rows(&request).await.unwrap();
    assert_eq!(rows.pages.len(), 1);
    assert_eq!(rows.pages[0].value.match_id, HEROIC);
    assert!(
        rows.pages[0].value.details["lineups"]
            .as_array()
            .is_some_and(|l| l.len() == 2)
    );
    assert!(forecast.is_ok(), "{forecast:?}");
    // A pairing PandaScore does not list keeps the configured tier.
    let mut other = s.game.clone();
    other.team_b = Team {
        id: 1,
        name: "B8".into(),
    };
    let _ = forecaster
        .forecast_match(&s.spy, &other, cutoff, None)
        .await
        .unwrap();
    assert_eq!(s.spy.requests.lock().unwrap()[1].tier.as_deref(), Some("b"));
}

#[tokio::test]
async fn the_live_market_quote_is_kept_every_tick_and_read_only_after_it() {
    let s = setup().await;
    let forecaster = LiveForecaster::load(Variant::LogregExt, &models(), "s");
    let cutoff = s.start - Duration::minutes(20);
    let first = AsOf::new(0.62, cutoff - Duration::minutes(10), cutoff).unwrap();
    let _ = forecaster
        .forecast_match(&s.spy, &s.game, cutoff, Some(&first))
        .await
        .unwrap();
    let later = cutoff + Duration::minutes(3);
    let second = AsOf::new(0.58, later - Duration::minutes(1), later).unwrap();
    let _ = forecaster
        .forecast_match(&s.spy, &s.game, later, Some(&second))
        .await
        .unwrap();
    let kept: Vec<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT match_id, finished_at, value, source FROM fs_observations WHERE kind = 'market' ORDER BY finished_at",
    )
    .fetch_all(s.spy.inner.pool())
    .await
    .unwrap();
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].0, HEROIC);
    assert_eq!(
        kept[0].1,
        (cutoff - Duration::minutes(10)).timestamp_micros()
    );
    assert_eq!((kept[1].2.as_str(), kept[1].3.as_str()), ("0.58", "live"));
    // What each tick read: its own quote and older ones, never a later one.
    let requests = s.spy.requests.lock().unwrap().clone();
    let at_first = s.spy.inner.rows(&requests[0]).await.unwrap();
    assert_eq!(at_first.market.len(), 1);
    assert_eq!(at_first.market[0].value, 0.62);
    let at_second = s.spy.inner.rows(&requests[1]).await.unwrap();
    assert_eq!(at_second.market.len(), 2);
    // A request in the other team order reads the quote for its own team A.
    let mut flipped = requests[1].clone();
    flipped.teams.reverse();
    let rows = s.spy.inner.rows(&flipped).await.unwrap();
    let newest = rows.market.iter().max_by_key(|o| o.observed_at).unwrap();
    assert!((newest.value - 0.42).abs() < 1e-12);
}

#[tokio::test]
async fn the_live_valve_snapshot_reaches_the_store_through_the_audit_file() {
    let s = setup().await;
    // What the live VRS watcher does on every tick (`vrs_files`): it keeps
    // each Valve snapshot in the audit file, the store's file by default.
    let audit = Audit::open(&s.path).await.unwrap();
    let day = (s.start - Duration::days(3)).format("%Y_%m_%d");
    let markdown = format!(
        "### Standings as of {day}<br />\n\n| Standing | Points | Team Name | Roster |\n| :- | -: | :- | :- |\n| 1 | 1800 | HEROIC | a |\n| 2 | 1650 | Sharks | b |\n"
    );
    audit
        .record_vrs(&markdown, s.start - Duration::days(2))
        .await
        .unwrap();
    let forecaster = LiveForecaster::load(Variant::LogregExt, &models(), "s");
    let cutoff = s.start - Duration::minutes(20);
    let _ = forecaster
        .forecast_match(&s.spy, &s.game, cutoff, None)
        .await
        .unwrap();
    let request = s.spy.requests.lock().unwrap()[0].clone();
    let vrs = s.spy.inner.rows(&request).await.unwrap().vrs;
    assert_eq!(vrs.len(), 1);
    assert_eq!(vrs[0].value.points, [1800, 1650]);
    let p = kallbet_ai::vrs::map_probability(1800, 1650);
    assert_eq!(
        vrs[0].value.series_p,
        kallbet_ai::vrs::series_probability(p, Format::Bo1)
    );
    // Before the snapshot's UTC day has ended it is not visible.
    let mut early = request;
    early.cutoff = (s.start - Duration::days(3)).timestamp_micros();
    assert!(s.spy.inner.rows(&early).await.unwrap().vrs.is_empty());
}

fn write_config(dir: &Path, bots: Value, feature_store: Option<&Path>) -> Config {
    let path = dir.join("config.json");
    let mut config = json!({"platform_url": "http://localhost", "audit_file": dir.join("audit.db"),
                            "vrs_files": [], "bots": bots});
    if let Some(store) = feature_store {
        config["feature_store"] = json!(store);
    }
    std::fs::write(&path, config.to_string()).unwrap();
    Config::load(path).unwrap()
}

fn bot(policy: Value) -> Value {
    json!([{"bot_key": "f", "nickname": "f", "invite_links": [], "policy": policy}])
}

#[tokio::test]
async fn a_forecaster_sidecar_reads_the_configured_sqlite_store_and_the_default_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(kallbet_ai::adapters::baseline::SystemClock);
    let request = FeatureRequest {
        match_id: Some(1),
        cutoff: Utc
            .with_ymd_and_hms(2027, 1, 1, 0, 0, 0)
            .unwrap()
            .timestamp_micros(),
        teams: ["heroic".into(), "sharks".into()],
        format: Format::Bo3,
        tier: None,
    };
    // A separate feature store file with one finished Match.
    let file = dir.path().join("features.db");
    SqliteFeatureStore::open(&file)
        .await
        .unwrap()
        .upsert_matches(&history(request.cutoff)[2..], 1)
        .await
        .unwrap();
    let forecaster = json!({"Forecaster": {"variant": "logreg-ext", "models": models()}});
    let config = write_config(dir.path(), bot(forecaster.clone()), Some(&file));
    let sidecar = Sidecar::from_config(config, "secret".into(), clock.clone())
        .await
        .unwrap();
    assert_eq!(
        sidecar
            .feature_store
            .rows(&request)
            .await
            .unwrap()
            .results
            .len(),
        1
    );
    // Without `feature_store` it is the audit file.
    let config = write_config(dir.path(), bot(forecaster), None);
    let sidecar = Sidecar::from_config(config, "secret".into(), clock.clone())
        .await
        .unwrap();
    assert!(
        sidecar
            .feature_store
            .rows(&request)
            .await
            .unwrap()
            .results
            .is_empty()
    );
    // A sidecar without a Forecaster bot opens no store.
    let config = write_config(dir.path(), bot(json!("VrsOnly")), Some(&file));
    let sidecar = Sidecar::from_config(config, "secret".into(), clock)
        .await
        .unwrap();
    assert!(sidecar.feature_store.rows(&request).await.is_err());
}

/// Coverage (#69 follow-up): how much the shipped forecasters change when a
/// Match has no pre-match HLTV page (the history-only features remain).
/// Reads a backfilled store (`kallbet-ai feature-store backfill`), scores
/// every Match after the models' training cutoff and a sample of earlier
/// 2026 Matches (in-sample for the models), with and without the page:
/// `FEATURE_STORE_DB=<backfilled sidecar.db> cargo test -p kallbet-ai --release
///  --test feature_store_live -- --ignored --nocapture`
#[tokio::test]
#[ignore = "needs a backfilled feature store"]
async fn a_missing_pre_match_page_changes_the_forecast_by() {
    let Ok(path) = std::env::var("FEATURE_STORE_DB") else {
        return;
    };
    // Read only: no migration is run on the file.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .read_only(true),
    )
    .await
    .unwrap();
    let store = SqliteFeatureStore::new(pool);
    let cutoff_model = Utc
        .with_ymd_and_hms(2026, 11, 1, 0, 0, 0)
        .unwrap()
        .timestamp_micros();
    let from = Utc
        .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
        .unwrap()
        .timestamp_micros();
    type Scored = (
        i64,
        i64,
        String,
        String,
        Option<String>,
        Option<String>,
        bool,
    );
    let rows: Vec<Scored> = sqlx::query_as(
        "SELECT m.match_id, m.cutoff, m.team_a_key, m.team_b_key, m.format, m.tier, m.a_won
         FROM fs_matches m
         WHERE m.finished_at IS NOT NULL AND m.cutoff >= ? AND m.format IS NOT NULL
           AND EXISTS (SELECT 1 FROM fs_hltv_pages p WHERE p.match_id = m.match_id)
         ORDER BY m.cutoff, m.match_id",
    )
    .bind(from)
    .fetch_all(store.pool())
    .await
    .unwrap();
    // The models scored directly on the two feature vectors (p3_rw is a
    // subset of p3_all), so each Match walks its history only twice.
    let lgbm = kallbet_ai::forecaster::Forecaster::load(&models().join("lgbm-ext.json")).unwrap();
    let logreg =
        kallbet_ai::forecaster::Forecaster::load(&models().join("logreg-ext.json")).unwrap();
    let all = kallbet_ai::forecaster_features::P3_ALL;
    let rw: Vec<usize> = kallbet_ai::forecaster_features::P3_RW
        .iter()
        .map(|n| all.iter().position(|c| c == n).unwrap())
        .collect();
    #[derive(Default)]
    struct Tally {
        n: usize,
        loss: [[f64; 2]; 2],
        delta: [f64; 2],
        flips: [usize; 2],
        changed: std::collections::BTreeMap<String, usize>,
    }
    let mut tallies: std::collections::BTreeMap<String, Tally> = Default::default();
    let ll = |p: f64, won: bool| -((if won { p } else { 1.0 - p }).clamp(1e-12, 1.0)).ln();
    let mut sample = 0usize;
    let mut scored = 0usize;
    for (id, cutoff, a, b, format, tier, a_won) in rows {
        let oos = cutoff >= cutoff_model;
        sample += usize::from(!oos);
        if !oos && !sample.is_multiple_of(20) {
            continue;
        }
        let format = match format.as_deref() {
            Some("bo1") => Format::Bo1,
            Some("bo5") => Format::Bo5,
            _ => Format::Bo3,
        };
        let request = FeatureRequest {
            match_id: Some(id),
            cutoff,
            teams: [a, b],
            format,
            tier: tier.clone(),
        };
        let with = store.rows(&request).await.unwrap();
        if with.pages.is_empty() {
            continue;
        }
        let mut without = with.clone();
        without.pages.clear();
        let x = kallbet_ai::forecaster_features::p3_all(&request, &with);
        let y = kallbet_ai::forecaster_features::p3_all(&request, &without);
        let sub = |v: &[f64]| rw.iter().map(|&i| v[i]).collect::<Vec<_>>();
        let score = |m: &kallbet_ai::forecaster::Forecaster, v: &[f64]| {
            m.predict(v)
                .ok()
                .map(|p| p.symmetric)
                .filter(|p| p.is_finite())
        };
        let (Some(l0), Some(l1), Some(r0), Some(r1)) = (
            score(&lgbm, &x),
            score(&lgbm, &y),
            score(&logreg, &sub(&x)),
            score(&logreg, &sub(&y)),
        ) else {
            continue;
        };
        let ps = [[l0, l1], [r0, r1]];
        scored += 1;
        if scored.is_multiple_of(25) {
            eprintln!("coverage: {scored} Matches scored");
        }
        let tier = tier.unwrap_or_else(|| "-".into());
        let group = if oos {
            "after cutoff"
        } else {
            "2026 sample (in-sample)"
        };
        for key in [
            format!("{group}: all tiers"),
            format!("{group}: tier {tier}"),
        ] {
            let t = tallies.entry(key).or_default();
            t.n += 1;
            for m in 0..2 {
                t.loss[m][0] += ll(ps[m][0], a_won);
                t.loss[m][1] += ll(ps[m][1], a_won);
                t.delta[m] += (ps[m][0] - ps[m][1]).abs();
                t.flips[m] += usize::from((ps[m][0] >= 0.5) != (ps[m][1] >= 0.5));
            }
            for (i, name) in kallbet_ai::forecaster_features::P3_ALL.iter().enumerate() {
                let same = (x[i].is_nan() && y[i].is_nan()) || x[i] == y[i];
                if !same {
                    *t.changed.entry((*name).to_owned()).or_default() += 1;
                }
            }
        }
    }
    println!("| set | n | model | log-loss with page | without | Δ | mean abs Δp | pick flips |");
    println!("|---|---|---|---|---|---|---|---|");
    for (set, t) in &tallies {
        for (m, name) in ["lgbm-ext", "logreg-ext"].iter().enumerate() {
            let n = t.n as f64;
            let (w, wo) = (t.loss[m][0] / n, t.loss[m][1] / n);
            println!(
                "| {set} | {} | {name} | {w:.4} | {wo:.4} | {:+.4} | {:.4} | {} ({:.1}%) |",
                t.n,
                wo - w,
                t.delta[m] / n,
                t.flips[m],
                100.0 * t.flips[m] as f64 / n
            );
        }
    }
    for (set, t) in &tallies {
        let mut changed: Vec<_> = t.changed.iter().collect();
        changed.sort_by(|a, b| b.1.cmp(a.1));
        println!(
            "{set}: {} p3_all features change without the page: {:?}",
            changed.len(),
            &changed[..changed.len().min(40)]
        );
    }
}
