//! Ticket #69: the SQLite feature store, its collectors and the backfill.
//! No network: PandaScore and HLTV are fakes over saved responses
//! (`tests/fixtures/research`, provenance in its README).
use chrono::{TimeZone, Utc};
use flate2::read::GzDecoder;
use kallbet_ai::Format;
use kallbet_ai::adapters::feature_store::{
    SqliteFeatureStore,
    backfill::backfill,
    collect::{self, CollectError, FinishedSettings, GuardedPages, HltvSettings, PandaScoreSource},
    hltv_pages::{parse_page, parse_ranking},
    store::{
        FinishedMatch, NewObservation, ObservationKind, Side, StoredPage, StoredRecord, WeekEntry,
        micros,
    },
};
use kallbet_ai::adapters::hltv::{HltvScheduler, SqliteGuardStore};
use kallbet_ai::forecaster_features::store::{
    FeatureRequest, FeatureRows, FeatureStore, Observation, PageFacts, PlayedMap, RankingEntry,
    VrsEstimate,
};
use kallbet_ai::forecaster_features::{P3_ALL, P3_RW, compute_all, compute_rw};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::Path,
    sync::{Arc, Mutex},
};

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;

fn research(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(if name.starts_with("hltv-match-") { "../hltv-client/tests/fixtures/match" } else { "tests/fixtures/research" })
        .join(name);
    let raw = std::fs::read(&path).unwrap();
    if name.ends_with(".gz") {
        let mut out = String::new();
        GzDecoder::new(&raw[..]).read_to_string(&mut out).unwrap();
        out
    } else {
        String::from_utf8(raw).unwrap()
    }
}

async fn open() -> (tempfile::TempDir, SqliteFeatureStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteFeatureStore::open(&dir.path().join("sidecar.db"))
        .await
        .unwrap();
    (dir, store)
}

fn side(key: &str) -> Side {
    Side {
        id: None,
        name: key.into(),
        key: key.into(),
    }
}

fn result(match_id: i64, teams: [&str; 2], cutoff: i64, finished_at: i64) -> FinishedMatch {
    FinishedMatch {
        match_id,
        tournament_id: None,
        serie_id: None,
        event: None,
        tier: Some("b".into()),
        teams: teams.map(side),
        format: Some(Format::Bo3),
        scheduled_at: None,
        begin_at: Some(cutoff + 15 * 60_000_000),
        cutoff,
        a_won: true,
        scores: Some([2, 1]),
        finished_at: Some(finished_at),
    }
}

fn record(hltv_match_id: i64, match_id: i64, teams: [&str; 2], finished_at: i64) -> StoredRecord {
    StoredRecord {
        hltv_match_id,
        match_id: Some(match_id),
        teams: teams.map(side),
        event_id: None,
        event_name: None,
        format: Some("bo3".into()),
        started_at: finished_at - 2 * HOUR,
        lan: Some(true),
        details: json!({"started_at": finished_at - 2 * HOUR, "overall": [], "per_map": [], "veto": [],
            "halves": [{"map": "Nuke", "a_ct": 9, "a_t": 4, "b_ct": 5, "b_t": 3, "a_ct_n": 12, "a_t_n": 12}],
            "sides": {}, "lineups": null, "igl": null}),
        maps: vec![PlayedMap {
            name: "Nuke".into(),
            a_won: true,
            scores: Some([13, 8]),
        }],
        finished_at: Some(finished_at),
    }
}

// ------------------------------------------------------------------ parity fixture round trip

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

fn same_features(expected: &[Option<f64>], actual: &[f64], columns: &[&str], context: &str) {
    assert_eq!(expected.len(), actual.len());
    for ((expected, actual), column) in expected.iter().zip(actual).zip(columns) {
        match expected {
            Some(e) => assert!(
                (e - actual).abs() <= 1e-9,
                "{context} {column}: Python {e}, SQLite {actual}"
            ),
            None => assert!(
                actual.is_nan(),
                "{context} {column}: SQLite {actual}, Python missing"
            ),
        }
    }
}

/// The fixture's rows as the collectors would store them.
async fn load_fixture(store: &SqliteFeatureStore, rows: &FeatureRows, cases: &[Case]) {
    let lan: HashMap<i64, Option<bool>> =
        rows.results.iter().map(|r| (r.match_id, r.lan)).collect();
    let matches: Vec<_> = rows
        .results
        .iter()
        .map(|r| FinishedMatch {
            match_id: r.match_id,
            tournament_id: None,
            serie_id: None,
            event: None,
            tier: None,
            teams: [side(&r.teams[0]), side(&r.teams[1])],
            format: None,
            scheduled_at: None,
            begin_at: None,
            cutoff: r.cutoff,
            a_won: r.a_won,
            scores: r.scores,
            finished_at: Some(r.finished_at),
        })
        .collect();
    store.upsert_matches(&matches, 1).await.unwrap();
    let records: Vec<_> = rows
        .hltv
        .iter()
        .map(|r| {
            let rec = StoredRecord {
                hltv_match_id: -r.match_id,
                match_id: Some(r.match_id),
                teams: [side(&r.teams[0]), side(&r.teams[1])],
                event_id: None,
                event_name: None,
                format: None,
                started_at: r.details["started_at"].as_i64().unwrap_or(r.finished_at),
                lan: lan.get(&r.match_id).copied().flatten(),
                details: r.details.clone(),
                maps: r.maps.clone(),
                finished_at: Some(r.finished_at),
            };
            (rec, 1)
        })
        .collect();
    store.upsert_records(&records).await.unwrap();
    for week in &rows.ranking_weeks {
        let date = chrono::DateTime::from_timestamp_micros(week.observed_at)
            .unwrap()
            .date_naive();
        let entries: Vec<_> = week
            .value
            .iter()
            .map(|e| WeekEntry {
                entry: e.clone(),
                name: e.key.clone(),
            })
            .collect();
        store
            .upsert_ranking_week(&date.to_string(), week.observed_at, &entries, 1)
            .await
            .unwrap();
    }
    let badges: Vec<_> = rows
        .rank_badges
        .iter()
        .map(|b| (b.value.0.clone(), b.observed_at, b.value.1, None))
        .collect();
    store.upsert_badges(&badges, 1).await.unwrap();
    let mut observations = vec![];
    let mut pages = vec![];
    for case in cases {
        let r = &case.request;
        for (kind, at, value) in case
            .market
            .iter()
            .map(|o| (ObservationKind::Market, o.observed_at, json!(o.value)))
            .chain(
                case.vrs
                    .iter()
                    .map(|o| (ObservationKind::Vrs, o.observed_at, json!(o.value))),
            )
        {
            observations.push(NewObservation {
                kind,
                match_id: r.match_id,
                teams: r.teams.clone(),
                format: r.format,
                observed_at: at,
                value,
                source: "fixture".into(),
            });
        }
        for p in &case.pages {
            pages.push(StoredPage {
                hltv_match_id: -p.value.match_id,
                finished_at: p.observed_at,
                match_id: Some(p.value.match_id),
                team_keys: r.teams.clone(),
                team_ids: p.value.team_ids.map(Some),
                started_at: None,
                lan: p.value.lan,
                details: Some(p.value.details.clone()).filter(|d| !d.is_null()),
                projected: true,
            });
        }
    }
    store.record_observations(&observations, 1).await.unwrap();
    store.upsert_pages(&pages, 1).await.unwrap();
}

/// Loads the whole fixture into SQLite and checks the cases `pick` selects.
async fn round_trip(pick: impl Fn(usize, &Case) -> bool) {
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    let Fixture {
        history,
        columns,
        cases,
    } = serde_json::from_slice(&json).unwrap();
    assert_eq!(columns, P3_ALL);
    let (_dir, store) = open().await;
    load_fixture(&store, &history, &cases).await;
    let rw: Vec<_> = P3_RW
        .iter()
        .map(|name| columns.iter().position(|c| c == name).unwrap())
        .collect();
    for (i, case) in cases.iter().enumerate().filter(|(i, c)| pick(*i, c)) {
        let context = format!("case {i} {:?}", case.request);
        let all = compute_all(&store, &case.request).await.unwrap();
        same_features(&case.expected, &all, P3_ALL, &context);
        let expected: Vec<_> = rw.iter().map(|&i| case.expected[i]).collect();
        same_features(
            &expected,
            &compute_rw(&store, &case.request).await.unwrap(),
            P3_RW,
            &context,
        );
    }
}

/// Every hypothetical pairing and every 50th archived Match (the whole
/// fixture is stored; the full check is the ignored test below).
#[tokio::test]
async fn the_parity_fixture_gives_the_same_features_read_back_from_sqlite() {
    round_trip(|i, c| c.request.match_id.is_none() || i % 50 == 0).await;
}

/// All 155 cases (about 4 minutes in a debug build):
/// `cargo test -p kallbet-ai --release --test feature_store -- --ignored all_cases`
#[tokio::test]
#[ignore = "slow: all 155 fixture cases"]
async fn the_parity_fixture_round_trips_all_cases() {
    round_trip(|_, _| true).await;
}

/// The retrain job's matrix (#71) is the live feature code's: every 50th
/// archived fixture Match, dumped from SQLite as a training row, has the
/// fixture's Python features (p3_all, and p3_rw by name), its label and
/// stays out of the dump at a cutoff before its finish.
#[tokio::test]
async fn the_training_dump_gives_the_fixture_features() {
    use kallbet_ai::adapters::feature_store::training;
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    let Fixture { history, cases, .. } = serde_json::from_slice(&json).unwrap();
    let (_dir, store) = open().await;
    load_fixture(&store, &history, &cases).await;
    let results: HashMap<i64, _> = history.results.iter().map(|r| (r.match_id, r)).collect();
    // The fixture's Matches carry no format or tier; the picked ones get the request's.
    let picked: Vec<(&Case, FinishedMatch)> = cases
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 50 == 0)
        .filter_map(|(_, c)| {
            let r = results.get(&c.request.match_id?)?;
            (r.cutoff == c.request.cutoff && r.teams == c.request.teams).then(|| {
                let m = FinishedMatch {
                    match_id: r.match_id,
                    tournament_id: None,
                    serie_id: Some(9_000 + r.match_id % 7),
                    event: Some("Fixture League Season".into()),
                    tier: c.request.tier.clone(),
                    teams: [side(&r.teams[0]), side(&r.teams[1])],
                    format: Some(c.request.format),
                    scheduled_at: None,
                    begin_at: None,
                    cutoff: r.cutoff,
                    a_won: r.a_won,
                    scores: r.scores,
                    finished_at: Some(r.finished_at),
                };
                (c, m)
            })
        })
        .collect();
    assert!(picked.len() >= 3, "{} fixture Matches picked", picked.len());
    let rows: Vec<_> = picked.iter().map(|(_, m)| m.clone()).collect();
    store.upsert_matches(&rows, 2).await.unwrap();
    let ids: HashSet<i64> = rows.iter().map(|m| m.match_id).collect();
    let last = rows.iter().filter_map(|m| m.finished_at).max().unwrap();
    let dump = training::dump(&store, last + 1, Some(&ids), 2, training::Cache::Off)
        .await
        .unwrap();
    assert_eq!(dump.format, training::DUMP_FORMAT);
    assert_eq!(dump.columns.p3_all, P3_ALL);
    assert_eq!(dump.columns.p3_rw, P3_RW);
    assert_eq!(dump.rows.len(), picked.len());
    let rw: Vec<_> = P3_RW
        .iter()
        .map(|name| P3_ALL.iter().position(|c| c == name).unwrap())
        .collect();
    for row in &dump.rows {
        let (case, m) = picked
            .iter()
            .find(|(_, m)| m.match_id == row.match_id)
            .unwrap();
        let context = format!("dump row {}", row.match_id);
        let nan = |v: &[Option<f64>]| v.iter().map(|x| x.unwrap_or(f64::NAN)).collect::<Vec<_>>();
        same_features(&case.expected, &nan(&row.p3_all), P3_ALL, &context);
        let expected: Vec<_> = rw.iter().map(|&i| case.expected[i]).collect();
        same_features(&expected, &nan(&row.p3_rw), P3_RW, &context);
        assert_eq!(row.a_won, m.a_won);
        assert_eq!(row.cutoff, m.cutoff);
        assert_eq!(row.event_id, m.serie_id.unwrap());
        assert!(!row.qualifier);
    }
    // A Match finished at or after the dump's cutoff is no training row.
    let fewer = training::dump(&store, last, Some(&ids), 1, training::Cache::Off)
        .await
        .unwrap();
    assert_eq!(fewer.rows.len(), picked.len() - 1);

    // The feature cache: the first cached dump computes every row, the next
    // one computes none, and both equal the uncached rows bit for bit.
    type Bits = Vec<(i64, Vec<Option<u64>>, Vec<Option<u64>>)>;
    let bits = |d: &training::Dump| -> Bits {
        let b = |v: &[Option<f64>]| v.iter().map(|x| x.map(f64::to_bits)).collect();
        d.rows
            .iter()
            .map(|r| (r.match_id, b(&r.p3_all), b(&r.p3_rw)))
            .collect()
    };
    let cached = |threads| training::dump(&store, last + 1, Some(&ids), threads, training::Cache::Use);
    let first = cached(2).await.unwrap();
    assert_eq!(first.stats, training::DumpStats { computed: picked.len(), cached: 0 });
    assert_eq!(bits(&first), bits(&dump));
    let second = cached(1).await.unwrap();
    assert_eq!(second.stats, training::DumpStats { computed: 0, cached: picked.len() });
    assert_eq!(bits(&second), bits(&dump));

    // A late result the latest picked Match can see (finished just before its
    // cutoff, after every other picked Match's): only that row is recomputed,
    // and the rows still equal an uncached dump.
    let latest = rows.iter().max_by_key(|m| m.cutoff).unwrap();
    assert!(rows.iter().all(|m| m.match_id == latest.match_id || m.cutoff < latest.cutoff - HOUR));
    let late = result(
        99_999_999,
        [&latest.teams[0].key, &latest.teams[1].key],
        latest.cutoff - 3 * HOUR,
        latest.cutoff - HOUR / 2,
    );
    store.upsert_matches(&[late], 3).await.unwrap();
    let third = cached(2).await.unwrap();
    assert_eq!(third.stats, training::DumpStats { computed: 1, cached: picked.len() - 1 });
    let uncached = training::dump(&store, last + 1, Some(&ids), 2, training::Cache::Off)
        .await
        .unwrap();
    assert_eq!(bits(&third), bits(&uncached));
    assert_ne!(bits(&uncached), bits(&dump), "the late result changes a feature");
}

// ------------------------------------------------------------------ AsOf at the SQLite seam

fn request(cutoff: i64) -> FeatureRequest {
    FeatureRequest {
        match_id: Some(1),
        cutoff,
        teams: ["left".into(), "right".into()],
        format: Format::Bo3,
        tier: Some("b".into()),
    }
}

#[tokio::test]
async fn rows_finished_at_or_after_the_cutoff_are_never_read() {
    let cutoff = 1_800_000_000_000_000;
    let (_dir, store) = open().await;
    // Visible: finished strictly before the cutoff.
    store
        .upsert_matches(
            &[result(10, ["left", "other"], cutoff - DAY, cutoff - 1)],
            1,
        )
        .await
        .unwrap();
    store
        .upsert_records(&[(record(110, 10, ["left", "other"], cutoff - 1), 1)])
        .await
        .unwrap();
    let baseline = compute_all(&store, &request(cutoff)).await.unwrap();
    let rows = store.feature_rows(&request(cutoff)).await.unwrap();
    assert_eq!((rows.results.len(), rows.hltv.len()), (1, 1));

    for (i, at) in [cutoff, cutoff + 1].into_iter().enumerate() {
        let id = 20 + i as i64;
        store
            .upsert_matches(&[result(id, ["left", "right"], at - DAY, at)], 1)
            .await
            .unwrap();
        store
            .upsert_records(&[(record(100 + id, id, ["left", "right"], at), 1)])
            .await
            .unwrap();
        let entry = WeekEntry {
            entry: RankingEntry {
                id: 1,
                key: "left".into(),
                rank: 1,
                points: 900,
            },
            name: "Left".into(),
        };
        store
            .upsert_ranking_week(&format!("2027-01-0{}", i + 1), at, &[entry], 1)
            .await
            .unwrap();
        store
            .upsert_badges(&[("left".into(), at, 1, None)], 1)
            .await
            .unwrap();
        let obs = |kind, value| NewObservation {
            kind,
            match_id: Some(1),
            teams: ["left".into(), "right".into()],
            format: Format::Bo3,
            observed_at: at,
            value,
            source: "test".into(),
        };
        store
            .record_observations(
                &[
                    obs(ObservationKind::Market, json!(0.9)),
                    obs(
                        ObservationKind::Vrs,
                        json!({"series_p": 0.9, "points": [2000, 1000]}),
                    ),
                ],
                1,
            )
            .await
            .unwrap();
        store
            .upsert_pages(
                &[StoredPage {
                    hltv_match_id: 9,
                    finished_at: at,
                    match_id: Some(1),
                    team_keys: ["left".into(), "right".into()],
                    team_ids: [Some(1), Some(2)],
                    started_at: None,
                    lan: Some(true),
                    details: Some(json!({"teams": [{"id": 1}, {"id": 2}], "notes": {"stage": ["Grand final"]}})),
                    projected: false,
                }],
                1,
            )
            .await
            .unwrap();
    }
    let rows = store.feature_rows(&request(cutoff)).await.unwrap();
    assert!(rows.results.iter().all(|r| r.finished_at < cutoff));
    assert!(rows.hltv.iter().all(|r| r.finished_at < cutoff));
    assert!(rows.ranking_weeks.is_empty() && rows.rank_badges.is_empty());
    assert!(rows.market.is_empty() && rows.vrs.is_empty() && rows.pages.is_empty());
    assert_eq!(
        compute_all(&store, &request(cutoff)).await.unwrap(),
        baseline
    );

    // One microsecond later the first of them is visible.
    let later = store.feature_rows(&request(cutoff + 1)).await.unwrap();
    assert_eq!((later.results.len(), later.hltv.len()), (2, 2));
    assert_eq!(
        (later.market.len(), later.vrs.len(), later.pages.len()),
        (1, 1, 1)
    );
    assert_eq!((later.ranking_weeks.len(), later.rank_badges.len()), (1, 1));
    assert_ne!(
        compute_all(&store, &request(cutoff + 1)).await.unwrap(),
        baseline
    );
}

#[tokio::test]
async fn a_valve_snapshot_counts_only_after_its_utc_day() {
    let (_dir, store) = open().await;
    let md = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vrs/standings_global_2026_11_02.md"),
    )
    .unwrap();
    sqlx::query("INSERT INTO vrs_snapshots(observed_at, content_hash, markdown) VALUES(?,?,?)")
        .bind(Utc.with_ymd_and_hms(2026, 11, 2, 23, 59, 59).unwrap())
        .bind("h")
        .bind(&md)
        .execute(store.pool())
        .await
        .unwrap();
    let mut req = request(micros(Utc.with_ymd_and_hms(2026, 11, 2, 23, 0, 0).unwrap()));
    req.teams = ["mouz".into(), "vitality".into()];
    assert!(store.feature_rows(&req).await.unwrap().vrs.is_empty());
    req.cutoff = micros(Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap());
    let vrs = store.feature_rows(&req).await.unwrap().vrs;
    assert_eq!(vrs.len(), 1);
    assert_eq!(vrs[0].value.points, [1960, 1922]);
    let p = kallbet_ai::vrs::map_probability(1960, 1922);
    assert_eq!(
        vrs[0].value.series_p,
        kallbet_ai::vrs::series_probability(p, Format::Bo3)
    );
    assert_eq!(
        vrs[0].observed_at,
        micros(Utc.with_ymd_and_hms(2026, 11, 2, 23, 59, 59).unwrap()) + 999_999
    );
}

// ------------------------------------------------------------------ upserts

#[tokio::test]
async fn upserts_are_idempotent_and_keep_the_first_link() {
    let (_dir, store) = open().await;
    let m = result(10, ["left", "right"], 1_000, 5_000);
    assert_eq!(
        store
            .upsert_matches(std::slice::from_ref(&m), 1)
            .await
            .unwrap()
            .inserted,
        1
    );
    let again = store.upsert_matches(&[m], 2).await.unwrap();
    assert_eq!((again.inserted, again.updated), (0, 1));
    store
        .upsert_records(&[(record(100, 10, ["left", "right"], 5_000), 1)])
        .await
        .unwrap();
    // A second record for the same Match stays unlinked, and a rewrite without
    // a link keeps the stored one.
    store
        .upsert_records(&[(record(101, 10, ["left", "right"], 5_000), 1)])
        .await
        .unwrap();
    let mut unlinked = record(100, 10, ["left", "right"], 5_000);
    unlinked.match_id = None;
    store.upsert_records(&[(unlinked, 2)]).await.unwrap();
    let links: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT hltv_match_id, match_id FROM fs_hltv_records ORDER BY hltv_match_id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(links, [(100, Some(10)), (101, None)]);
    let before = store.counts().await.unwrap();
    store
        .upsert_records(&[(record(100, 10, ["left", "right"], 5_000), 3)])
        .await
        .unwrap();
    assert_eq!(store.counts().await.unwrap(), before);
}

#[tokio::test]
async fn market_and_valve_rows_of_the_other_team_order_are_turned_around() {
    let (_dir, store) = open().await;
    let obs = |kind, value| NewObservation {
        kind,
        match_id: Some(1),
        teams: ["right".into(), "left".into()],
        format: Format::Bo3,
        observed_at: 10,
        value,
        source: "test".into(),
    };
    store
        .record_observations(
            &[
                obs(ObservationKind::Market, json!(0.7)),
                obs(
                    ObservationKind::Vrs,
                    json!({"series_p": 0.6, "points": [1800, 1500]}),
                ),
            ],
            1,
        )
        .await
        .unwrap();
    let rows = store.feature_rows(&request(100)).await.unwrap();
    assert!((rows.market[0].value - 0.3).abs() < 1e-12);
    assert!((rows.vrs[0].value.series_p - 0.4).abs() < 1e-12);
    assert_eq!(rows.vrs[0].value.points, [1500, 1800]);
    let mut other = request(100);
    other.format = Format::Bo1;
    assert!(store.feature_rows(&other).await.unwrap().market.is_empty());
    other = request(100);
    other.match_id = None;
    assert!(store.feature_rows(&other).await.unwrap().market.is_empty());
}

#[tokio::test]
async fn a_live_pre_match_view_is_found_by_pair_and_start_turned_and_guarded() {
    let (_dir, store) = open().await;
    let cutoff = 1_800_000_000_000_000;
    // A linked HLTV Match whose cutoff is after this one's: its past row is dropped.
    store
        .upsert_matches(
            &[result(50, ["right", "x"], cutoff + DAY, cutoff + 2 * DAY)],
            1,
        )
        .await
        .unwrap();
    store
        .upsert_records(&[(record(500, 50, ["right", "x"], cutoff + 2 * DAY), 1)])
        .await
        .unwrap();
    let pre = json!({
        "teams": [{"id": 2, "name": "Right"}, {"id": 1, "name": "Left"}],
        "ranks": [null, {"rank": 3, "date": "2027-01-01"}],
        "lineups": [[{"id": 20}], [{"id": 10}]],
        "past": {"team": [[{"mid": 500}, {"mid": 400}], [{"mid": 77}]], "core": []},
        "streak": {"team": [1, 4], "core": []},
        "h2h": {"summary": [5, 1, 2], "rows": [{"unix_ms": cutoff / 1000 - 1, "mid": 3},
                                                {"unix_ms": cutoff / 1000, "mid": 4}]},
        "notes": null,
    });
    store
        .upsert_pages(
            &[StoredPage {
                hltv_match_id: 777,
                finished_at: cutoff - HOUR,
                match_id: None,
                team_keys: ["right".into(), "left".into()],
                team_ids: [Some(2), Some(1)],
                started_at: Some(cutoff + 15 * 60_000_000),
                lan: Some(false),
                details: Some(pre),
                projected: false,
            }],
            1,
        )
        .await
        .unwrap();
    let pages = store.feature_rows(&request(cutoff)).await.unwrap().pages;
    assert_eq!(pages.len(), 1);
    let p = &pages[0].value;
    assert_eq!((p.match_id, p.team_ids, p.lan), (1, [1, 2], Some(false)));
    assert_eq!(p.details["lineups"], json!([[{"id": 10}], [{"id": 20}]]));
    assert_eq!(
        p.details["past"]["team"],
        json!([[{"mid": 77}], [{"mid": 400}]])
    );
    assert_eq!(p.details["streak"]["team"], json!([4, 1]));
    assert_eq!(p.details["h2h"]["summary"], json!([2, 1, 5]));
    assert_eq!(
        p.details["h2h"]["rows"],
        json!([{"unix_ms": cutoff / 1000 - 1, "mid": 3}])
    );
    // Another start, or a hypothetical pairing, has no page.
    let mut far = request(cutoff + DAY);
    far.match_id = Some(2);
    assert!(store.feature_rows(&far).await.unwrap().pages.is_empty());
    let mut hypothetical = request(cutoff);
    hypothetical.match_id = None;
    assert!(
        store
            .feature_rows(&hypothetical)
            .await
            .unwrap()
            .pages
            .is_empty()
    );
}

// ------------------------------------------------------------------ parsers

#[test]
fn a_saved_match_page_yields_halves_sides_lineups_and_badges() {
    let page = parse_page(&research("hltv-match-2394898-vitality-vs-fut.html.gz"));
    let (pre, post) = (&page["pre"], &page["post"]);
    assert_eq!(pre["teams"].as_array().unwrap().len(), 2);
    assert_eq!(pre["teams"][0]["id"], 9565);
    for side in pre["lineups"].as_array().unwrap() {
        assert_eq!(side.as_array().unwrap().len(), 5);
    }
    assert_eq!(post["halves"].as_array().unwrap().len(), 3);
    for h in post["halves"].as_array().unwrap() {
        assert!(h["a_ct_n"].as_i64().unwrap() + h["a_t_n"].as_i64().unwrap() >= 13);
    }
    assert_eq!(post["sides"].as_object().unwrap().len(), 10);
    assert!(
        post["sides"]
            .as_object()
            .unwrap()
            .values()
            .all(|s| s["ct"]["rating"].is_f64() && s["t"]["rating"].is_f64())
    );
    assert!(!pre["past"]["team"].as_array().unwrap().is_empty());
}

#[test]
fn a_saved_ranking_page_yields_its_date_and_teams_in_order() {
    let page = parse_ranking(&research("hltv-ranking-2026-11-23-top3.html.gz")).unwrap();
    assert_eq!(page.date, "2026-11-23");
    let teams: Vec<_> = page
        .teams
        .iter()
        .map(|t| (t.rank, t.name.as_str(), t.points))
        .collect();
    assert_eq!(teams[0], (1, "FURIA", 985));
    assert_eq!(teams.len(), 3);
    assert_eq!(page.teams[2].team_id, 7020);
    assert!(parse_ranking(&research("hltv-terms.html.gz")).is_err());
}

// ------------------------------------------------------------------ PandaScore collector

fn panda_row(id: i64, end: &str) -> Value {
    json!({
        "id": id, "tournament_id": 9, "serie_id": 8, "status": "finished", "forfeit": false,
        "number_of_games": 3, "tournament": {"tier": "C"},
        "scheduled_at": "2026-11-20T10:00:00Z", "begin_at": "2026-11-20T10:05:00Z", "end_at": end,
        "winner_id": 1,
        "opponents": [{"opponent": {"id": 1, "name": "Team Left"}}, {"opponent": {"id": 2, "name": "Right Esports"}}],
        "results": [{"team_id": 1, "score": 2}, {"team_id": 2, "score": 0}],
    })
}

struct FakePanda {
    pages: Vec<Vec<Value>>,
    calls: Mutex<Vec<u32>>,
}
#[async_trait::async_trait]
impl PandaScoreSource for FakePanda {
    async fn past_matches(&self, page: u32) -> Result<Vec<Value>, CollectError> {
        self.calls.lock().unwrap().push(page);
        Ok(self
            .pages
            .get(page as usize - 1)
            .cloned()
            .unwrap_or_default())
    }
    async fn upcoming_matches(&self, _: u32) -> Result<Vec<Value>, CollectError> {
        Ok(vec![])
    }
}

#[tokio::test]
async fn finished_matches_of_every_tier_are_collected_up_to_the_watermark() {
    let (_dir, store) = open().await;
    let mut forfeit = panda_row(3, "2026-11-20T11:00:00Z");
    forfeit["forfeit"] = json!(true);
    let source = FakePanda {
        pages: vec![
            vec![panda_row(1, "2026-11-20T12:00:00Z"), forfeit],
            vec![panda_row(2, "2026-11-20T11:00:00Z")],
        ],
        calls: Mutex::new(vec![]),
    };
    let now = micros(Utc.with_ymd_and_hms(2026, 11, 21, 0, 0, 0).unwrap());
    let settings = FinishedSettings::default();
    let r = collect::collect_finished(&store, &source, now, &settings)
        .await
        .unwrap();
    assert_eq!((r.pages, r.matches.inserted), (3, 2));
    let row: (String, String, Option<i64>, i64, i64) = sqlx::query_as(
        "SELECT tier, team_a_key, finished_at, cutoff, a_won FROM fs_matches WHERE match_id = 1",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(row.0, "c");
    assert_eq!(row.1, "left");
    assert_eq!(
        row.2,
        Some(micros(
            Utc.with_ymd_and_hms(2026, 11, 20, 12, 0, 0).unwrap()
        ))
    );
    assert_eq!(
        row.3,
        micros(Utc.with_ymd_and_hms(2026, 11, 20, 9, 45, 0).unwrap())
    );
    // Not due again within the interval; then one page reaches the watermark.
    let r = collect::collect_finished(&store, &source, now + 1, &settings)
        .await
        .unwrap();
    assert!(r.skipped_not_due);
    source.calls.lock().unwrap().clear();
    // The overlap (2 days by default) reads page 2 again; a short one stops at page 1.
    let r = collect::collect_finished(&store, &source, now + 2 * HOUR, &settings)
        .await
        .unwrap();
    assert_eq!((r.matches.inserted, r.matches.updated), (0, 2));
    source.calls.lock().unwrap().clear();
    let short = FinishedSettings {
        overlap: HOUR / 2,
        ..FinishedSettings::default()
    };
    let r = collect::collect_finished(&store, &source, now + 4 * HOUR, &short)
        .await
        .unwrap();
    assert_eq!((r.matches.inserted, r.matches.updated), (0, 1));
    assert_eq!(*source.calls.lock().unwrap(), [1]);
}

// ------------------------------------------------------------------ HLTV collector
//
// Through the shared guarded client of #68 (`GuardedPages`) and its SQLite
// stop store (migration 6800), over a transport that serves saved pages.

const VITALITY: i64 = 2394898;
const HEROIC: i64 = 2394774;
const ORIGIN: &str = "https://www.hltv.org";

struct TestClock(Mutex<kallbet_ai::Instant>);
impl kallbet_ai::Clock for TestClock {
    fn now(&self) -> kallbet_ai::Instant {
        *self.0.lock().unwrap()
    }
}

struct NoPause;
#[async_trait::async_trait]
impl hltv_client::Pause for NoPause {
    async fn sleep(&self, _: std::time::Duration) {}
}

/// Saved responses by URL: `(status, location, body)`; anything else is 404.
#[derive(Default)]
struct SavedHttp {
    pages: HashMap<String, (u16, Option<String>, String)>,
    asked: Mutex<Vec<String>>,
}
impl SavedHttp {
    fn page(mut self, path: &str, body: String) -> Self {
        self.pages
            .insert(format!("{ORIGIN}{path}"), (200, None, body));
        self
    }
    fn status(mut self, path: &str, status: u16, location: Option<&str>, body: String) -> Self {
        self.pages.insert(
            format!("{ORIGIN}{path}"),
            (status, location.map(str::to_owned), body),
        );
        self
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}
#[async_trait::async_trait]
impl hltv_client::HltvHttp for SavedHttp {
    async fn get(
        &self,
        url: &str,
        _: &str,
    ) -> Result<hltv_client::HttpResponse, hltv_client::TransportError> {
        self.asked
            .lock()
            .unwrap()
            .push(url.trim_start_matches(ORIGIN).to_owned());
        let (status, location, body) =
            self.pages
                .get(url)
                .cloned()
                .unwrap_or((404, None, String::new()));
        Ok(hltv_client::HttpResponse {
            status,
            cf_mitigated: None,
            location,
            body,
        })
    }
}

/// `GuardedPages` over a guard persisted in the store's file (a second call
/// is a restart: a new client over the same stop).
async fn guarded(
    dir: &Path,
    http: Arc<SavedHttp>,
    daily_budget: u32,
) -> (GuardedPages, SqliteGuardStore) {
    let guard = SqliteGuardStore::open(&dir.join("sidecar.db"))
        .await
        .unwrap();
    let settings = kallbet_ai::adapters::hltv::HltvSettings {
        enabled: true,
        daily_budget,
        ..Default::default()
    };
    let clock = Arc::new(TestClock(Mutex::new(
        Utc.with_ymd_and_hms(2026, 11, 26, 0, 0, 0).unwrap(),
    )));
    let scheduler = HltvScheduler::new(
        &settings,
        hltv_client::IosVersion::from_seed(1),
        http,
        Arc::new(guard.clone()),
        Arc::new(hltv_client::LogAlert),
        clock,
        Arc::new(NoPause),
    )
    .unwrap();
    (GuardedPages::new(scheduler.client(), ORIGIN), guard)
}

/// A Liquipedia revision as the context adapter saves it, naming HLTV ids.
async fn liquipedia(store: &SqliteFeatureStore, ids: &[i64]) {
    let text: String = ids
        .iter()
        .map(|id| format!("{{{{Match|hltv={id}}}}}\\n"))
        .collect();
    let payload =
        json!({"query": {"pages": [{"revisions": [{"slots": {"main": {"content": text}}}]}]}});
    sqlx::query(
        "INSERT INTO raw_feed_snapshots(source, observed_at, content_hash, payload) VALUES(?,?,?,?)",
    )
    .bind("liquipedia:revision:IEM/2026/Cologne")
    .bind(Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap())
    .bind(format!("{ids:?}"))
    .bind(serde_json::to_vec(&payload).unwrap())
    .execute(store.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn hltv_ranking_and_finished_records_are_collected_through_the_guard_and_linked() {
    let (dir, store) = open().await;
    let vitality = research("hltv-match-2394898-vitality-vs-fut.html.gz");
    let start = kallbet_ai::adapters::feature_store::hltv_pages::started_at(&vitality).unwrap();
    let mut m = result(
        1,
        ["vitality", "fut"],
        start - 15 * 60_000_000,
        start + 3 * HOUR,
    );
    m.begin_at = Some(start);
    store.upsert_matches(&[m], 1).await.unwrap();
    liquipedia(&store, &[VITALITY, HEROIC]).await;
    let canonical = format!("/matches/{VITALITY}/vitality-vs-fut-iem-cologne-major-2026");
    let http = Arc::new(
        SavedHttp::default()
            .page(
                "/ranking/teams",
                research("hltv-ranking-2026-11-23-top3.html.gz"),
            )
            // The short slug redirects to the canonical one, as HLTV does.
            .status(
                &format!("/matches/{VITALITY}/match"),
                301,
                Some(&canonical),
                String::new(),
            )
            .page(&canonical, vitality)
            .page(
                &format!("/matches/{HEROIC}/match"),
                research("hltv-match-2394774-heroic-vs-sharks.html.gz"),
            ),
    );
    let (pages, guard) = guarded(dir.path(), http.clone(), 400).await;
    let now = micros(Utc.with_ymd_and_hms(2026, 11, 26, 0, 0, 0).unwrap());
    let settings = HltvSettings {
        max_requests: 3,
        ..Default::default()
    };
    let r = collect::collect_hltv(&store, &pages, now, &settings)
        .await
        .unwrap();
    assert_eq!(
        (r.requests, r.ranking_weeks, r.records, r.stopped.clone()),
        (3, 1, 2, None)
    );
    assert_eq!(
        http.asked(),
        [
            "/ranking/teams".to_owned(),
            format!("/matches/{HEROIC}/match"),
            format!("/matches/{VITALITY}/match"),
            canonical.clone(),
        ]
    );
    // Every hop is charged to the shared daily budget.
    use hltv_client::GuardStore;
    assert_eq!(guard.spent("2026-11-26").await.unwrap(), 4);
    let links: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT hltv_match_id, match_id, finished_at FROM fs_hltv_records ORDER BY hltv_match_id",
    )
    .fetch_all(store.pool())
    .await
    .unwrap();
    assert_eq!(
        links,
        [
            (HEROIC, None, None),
            (VITALITY, Some(1), Some(start + 3 * HOUR))
        ]
    );
    let rows = store
        .feature_rows(&request(start + 4 * HOUR))
        .await
        .unwrap();
    assert_eq!(rows.hltv.len(), 1);
    assert_eq!(rows.hltv[0].maps.len(), 3);
    assert_eq!(rows.hltv[0].details["halves"].as_array().unwrap().len(), 3);
    assert_eq!(rows.hltv[0].details["lineups"].as_array().unwrap().len(), 2);
    assert_eq!(rows.results[0].lan, Some(true));
    assert!(!rows.rank_badges.is_empty());
    assert_eq!(rows.ranking_weeks.len(), 0);
    // Past-matches links became targets; the ranking is not due again.
    let pending: i64 =
        sqlx::query_scalar("SELECT count(*) FROM fs_hltv_targets WHERE done_at IS NULL")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert!(pending > 0);
    http.asked.lock().unwrap().clear();
    let settings = HltvSettings {
        max_requests: 1,
        ..Default::default()
    };
    let r = collect::collect_hltv(&store, &pages, now + 1, &settings)
        .await
        .unwrap();
    assert_eq!(r.requests, 1);
    assert!(http.asked()[0].starts_with("/matches/"));
}

#[tokio::test]
async fn an_upcoming_page_is_kept_as_a_pre_match_view_and_tried_again_after_the_start() {
    let (dir, store) = open().await;
    // The saved finished page with its statistics removed reads as not finished.
    let html = research("hltv-match-2394898-vitality-vs-fut.html.gz")
        .replace("all-content", "none-content");
    let start = kallbet_ai::adapters::feature_store::hltv_pages::started_at(&html).unwrap();
    liquipedia(&store, &[VITALITY]).await;
    let http = Arc::new(SavedHttp::default().page(&format!("/matches/{VITALITY}/match"), html));
    let (pages, _) = guarded(dir.path(), http, 400).await;
    let settings = HltvSettings {
        ranking_age: i64::MAX,
        ..Default::default()
    };
    let now = start - DAY;
    sqlx::query(
        "INSERT INTO fs_hltv_ranking_weeks(week, finished_at, fetched_at) VALUES('x', ?, 0)",
    )
    .bind(now)
    .execute(store.pool())
    .await
    .unwrap();
    let r = collect::collect_hltv(&store, &pages, now, &settings)
        .await
        .unwrap();
    assert_eq!(r.pre_pages, 1);
    let due = || async {
        sqlx::query_scalar::<_, i64>("SELECT due_at FROM fs_hltv_targets WHERE hltv_match_id = ?")
            .bind(VITALITY)
            .fetch_one(store.pool())
            .await
            .unwrap()
    };
    assert_eq!(due().await, start - settings.pre_lead);
    let mut req = request(start - 15 * 60_000_000);
    req.teams = ["vitality".into(), "fut".into()];
    let views = store.feature_rows(&req).await.unwrap().pages;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].observed_at, now);
    assert_eq!(views[0].value.team_ids, [9565, 13286]);
    assert_eq!(views[0].value.lan, Some(true));
    // Not visible to a cutoff at or before the fetch.
    req.cutoff = now;
    assert!(store.feature_rows(&req).await.unwrap().pages.is_empty());
    // Second view 2 h before the start, then the record after it.
    collect::collect_hltv(&store, &pages, start - settings.pre_lead, &settings)
        .await
        .unwrap();
    assert_eq!(due().await, start + settings.record_delay);
}

#[tokio::test]
async fn the_first_challenge_stops_all_hltv_collection_until_the_operator_clears_it() {
    let (dir, store) = open().await;
    liquipedia(&store, &[VITALITY]).await;
    let http = Arc::new(SavedHttp::default().status(
        "/ranking/teams",
        403,
        None,
        research("hltv-mapstats-230770-403-challenge.html"),
    ));
    let (pages, guard) = guarded(dir.path(), http.clone(), 400).await;
    let now = micros(Utc.with_ymd_and_hms(2026, 11, 26, 0, 0, 0).unwrap());
    let r = collect::collect_hltv(&store, &pages, now, &HltvSettings::default())
        .await
        .unwrap();
    assert_eq!(r.requests, 1);
    assert!(r.stopped.as_deref().unwrap().contains("HTTP 403"));
    assert_eq!(http.asked(), ["/ranking/teams"]);
    // One stop state: the shared guard's, persisted in `hltv_stops`.
    assert_eq!(guard.stops().await.unwrap().len(), 1);
    // After a restart (a new client over the same file) nothing is sent.
    let (restarted, _) = guarded(dir.path(), http.clone(), 400).await;
    let r = collect::collect_hltv(&store, &restarted, now + DAY, &HltvSettings::default())
        .await
        .unwrap();
    assert_eq!(r.requests, 0);
    assert!(r.stopped.is_some());
    assert_eq!(http.asked().len(), 1);
    // `kallbet-ai hltv clear-stop` resumes it.
    guard.clear_stop(Utc::now(), "checked").await.unwrap();
    let r = collect::collect_hltv(&store, &restarted, now + 2 * DAY, &HltvSettings::default())
        .await
        .unwrap();
    assert!(r.requests >= 1);
    assert_eq!(http.asked().len(), 1 + r.requests as usize);
}

#[tokio::test]
async fn a_spent_budget_ends_the_run_without_stopping_hltv() {
    let (dir, store) = open().await;
    let http = Arc::new(SavedHttp::default());
    let (pages, guard) = guarded(dir.path(), http.clone(), 0).await;
    let r = collect::collect_hltv(&store, &pages, 1_000, &HltvSettings::default())
        .await
        .unwrap();
    assert!(r.budget_spent && r.stopped.is_none());
    assert!(http.asked().is_empty());
    assert!(guard.stops().await.unwrap().is_empty());
}

// ------------------------------------------------------------------ backfill

fn write_gz(path: &Path, body: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut out, body).unwrap();
    std::fs::write(path, out.finish().unwrap()).unwrap();
}

#[tokio::test]
async fn the_archive_backfill_is_idempotent_and_reports_counts() {
    let archive = tempfile::tempdir().unwrap();
    let dir = archive.path();
    let mut rows = vec![];
    let mut seen_teams = HashSet::new();
    for (id, file, a, b) in [
        (
            VITALITY,
            "hltv-match-2394898-vitality-vs-fut.html.gz",
            (9565, "Vitality"),
            (13286, "FUT"),
        ),
        (
            HEROIC,
            "hltv-match-2394774-heroic-vs-sharks.html.gz",
            (7175, "HEROIC"),
            (8994, "Sharks"),
        ),
    ] {
        let html = research(file);
        let start = kallbet_ai::adapters::feature_store::hltv_pages::started_at(&html).unwrap();
        let at = |us: i64| {
            chrono::DateTime::from_timestamp_micros(us)
                .unwrap()
                .to_rfc3339()
        };
        rows.push(json!({
            "id": id, "tournament_id": 77, "serie_id": 7, "status": "finished", "forfeit": false,
            "number_of_games": if id == VITALITY { 3 } else { 1 },
            "name": "Match", "tournament": {"name": "Stage 1", "tier": "s"},
            "league": {"name": "IEM"}, "serie": {"full_name": "Cologne 2026"},
            "scheduled_at": at(start), "begin_at": at(start), "end_at": at(start + 2 * HOUR),
            "winner_id": a.0,
            "opponents": [{"opponent": {"id": a.0, "name": a.1}}, {"opponent": {"id": b.0, "name": b.1}}],
            "results": [{"team_id": a.0, "score": 1}, {"team_id": b.0, "score": 0}],
        }));
        seen_teams.insert(a.1);
        write_gz(
            &dir.join(format!("hltv/matches/hltv-match-{id}.html.gz")),
            html.as_bytes(),
        );
    }
    write_gz(
        &dir.join("panda-77-matches.json.gz"),
        serde_json::to_vec(&rows).unwrap().as_slice(),
    );
    write_gz(
        &dir.join("hltv/ranking/hltv-ranking-2026-11-23.html.gz"),
        research("hltv-ranking-2026-11-23-top3.html.gz").as_bytes(),
    );
    let md = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/vrs/standings_global_2026_11_02.md"),
    )
    .unwrap();
    std::fs::write(dir.join("standings_global_2026_11_02.md"), md).unwrap();

    let (_db, store) = open().await;
    let first = backfill(&store, dir, 1).await.unwrap();
    assert_eq!(first.matches.inserted, 2);
    assert_eq!(first.records.inserted, 2);
    assert_eq!(first.records_linked, 2);
    assert_eq!(first.pages.inserted, 2);
    assert_eq!(first.ranking_weeks.inserted, 1);
    assert_eq!(first.vrs_snapshots.inserted, 1);
    assert!(first.badges.inserted > 0);
    let counts = store.counts().await.unwrap();
    let second = backfill(&store, dir, 2).await.unwrap();
    assert_eq!(store.counts().await.unwrap(), counts);
    assert_eq!(
        (
            second.matches.inserted,
            second.records.inserted,
            second.pages.inserted,
            second.badges.inserted,
            second.ranking_weeks.inserted,
            second.vrs_snapshots.inserted
        ),
        (0, 0, 0, 0, 0, 0)
    );
    assert_eq!(second.records.updated, 2);
    let text = second.to_string();
    assert!(text.contains("hltv records") && text.contains("already stored"));

    // The projection of the page is visible just before that Match's cutoff.
    let (cutoff,): (i64,) = sqlx::query_as("SELECT cutoff FROM fs_matches WHERE match_id = ?")
        .bind(VITALITY)
        .fetch_one(store.pool())
        .await
        .unwrap();
    let req = FeatureRequest {
        match_id: Some(VITALITY),
        cutoff,
        teams: ["vitality".into(), "fut".into()],
        format: Format::Bo3,
        tier: Some("s".into()),
    };
    let rows = store.feature_rows(&req).await.unwrap();
    assert_eq!(rows.pages.len(), 1);
    assert_eq!(rows.pages[0].observed_at, cutoff - 1);
    // The earlier HEROIC Match is history; the Match itself is not.
    assert_eq!(rows.results.len(), 1);
    assert!(
        rows.results
            .iter()
            .all(|r| r.finished_at < cutoff && r.match_id != VITALITY)
    );
    assert!(rows.hltv.iter().all(|r| r.match_id != VITALITY));
    assert_eq!(rows.ranking_weeks.len(), 0);
    let _ = seen_teams;
}

/// Backfills the real research archive (read-only) and checks the archived
/// Matches of the parity fixture from backfilled rows alone (history, HLTV
/// pages, rankings, market, Valve). Not run by default (needs the archive):
/// `FEATURE_STORE_ARCHIVE=D:/Projects/KallBet/target/research-archive-ext
///  FEATURE_STORE_HLTV_MANIFEST=<archive>/hltv/manifest.json.pre-w5
///  cargo test -p kallbet-ai --release --test feature_store -- --ignored --nocapture`
/// (the fixture was exported from the HLTV records of `manifest.json.pre-w5`;
/// with the full archive the HLTV columns differ by the newer records).
#[tokio::test]
#[ignore = "needs the research archive"]
async fn the_backfilled_archive_reproduces_the_parity_fixture() {
    let Ok(dir) = std::env::var("FEATURE_STORE_ARCHIVE") else {
        return;
    };
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    let Fixture { cases, .. } = serde_json::from_slice(&json).unwrap();
    // FEATURE_STORE_DB keeps the backfilled file for inspection.
    let (_db, store) = match std::env::var("FEATURE_STORE_DB") {
        Ok(path) => (
            None,
            SqliteFeatureStore::open(Path::new(&path)).await.unwrap(),
        ),
        Err(_) => {
            let (dir, store) = open().await;
            (Some(dir), store)
        }
    };
    // FEATURE_STORE_HLTV_MANIFEST: import only the HLTV records an older
    // manifest lists (the fixture was exported before the last HLTV wave).
    let only: Option<std::collections::BTreeSet<i64>> =
        std::env::var("FEATURE_STORE_HLTV_MANIFEST")
            .ok()
            .map(|path| {
                let m: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                m["matches"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(|k| k.parse().unwrap())
                    .collect()
            });
    let report = kallbet_ai::adapters::feature_store::backfill::backfill_only(
        &store,
        Path::new(&dir),
        1,
        only.as_ref(),
    )
    .await
    .unwrap();
    println!("{report}");
    if std::env::var("FEATURE_STORE_BACKFILL_ONLY").is_ok() {
        return;
    }
    let mut wrong: HashMap<&str, usize> = HashMap::new();
    let mut checked = 0;
    for case in cases.iter().filter(|c| c.request.match_id.is_some()) {
        let actual = compute_all(&store, &case.request).await.unwrap();
        checked += 1;
        for ((e, a), column) in case.expected.iter().zip(&actual).zip(P3_ALL.iter()) {
            let same = match e {
                Some(e) => (e - a).abs() <= 1e-9,
                None => a.is_nan(),
            };
            if !same {
                *wrong.entry(column).or_default() += 1;
            }
        }
    }
    let mut wrong: Vec<_> = wrong.into_iter().collect();
    wrong.sort();
    println!("{checked} Matches; columns that differ (column, Matches): {wrong:?}");
    assert!(wrong.is_empty());
}

// ------------------------------------------------------------------ the batch read (#74)

/// `feature_batch` reads the history once for requests sharing a cutoff and
/// gives each request's own rows: equal to `feature_rows` of each, split. All
/// cases re-asked at one cutoff after the fixture; every 25th also against
/// the whole `feature_rows` (each copies the whole history).
#[tokio::test]
async fn the_batch_read_equals_the_per_request_read() {
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice()).read_to_end(&mut json).unwrap();
    let Fixture { history, cases, .. } = serde_json::from_slice(&json).unwrap();
    let (_dir, store) = open().await;
    load_fixture(&store, &history, &cases).await;
    let cutoff = history.results.iter().map(|r| r.finished_at).max().unwrap() + DAY;
    let requests: Vec<_> = cases
        .iter()
        .map(|c| FeatureRequest { cutoff, ..c.request.clone() })
        .collect();
    let batch = store.feature_batch(&requests).await.unwrap();
    assert_eq!(batch.own.len(), requests.len());
    let mut own_rows = 0;
    for (i, request) in requests.iter().enumerate() {
        let alone = store.feature_own_rows(request).await.unwrap();
        assert_eq!(serde_json::to_value(&alone).unwrap(), serde_json::to_value(&batch.own[i]).unwrap(), "case {i}");
        own_rows += batch.own[i].market.len() + batch.own[i].vrs.len() + batch.own[i].pages.len();
        if i % 25 == 0 {
            let (history_i, own_i) = store.feature_rows(request).await.unwrap().split();
            assert_eq!(serde_json::to_value(&own_i).unwrap(), serde_json::to_value(&batch.own[i]).unwrap(), "case {i}");
            assert_eq!(serde_json::to_value(&history_i).unwrap(), serde_json::to_value(&batch.history).unwrap(), "case {i}");
        }
    }
    assert!(own_rows > 0);
    assert!(!batch.history.results.is_empty() && !batch.history.hltv.is_empty());
    // One cutoff per batch.
    let mut mixed = requests[..2].to_vec();
    mixed[1].cutoff -= 1;
    assert!(store.feature_batch(&mixed).await.is_err());
}
