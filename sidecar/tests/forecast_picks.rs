//! "Where to pick" (`kallbet-ai forecast`): the forecaster's own view of the
//! upcoming Matches, at the seam with the fixture store (the #70 parity
//! fixture loaded into SQLite) and the fixture models
//! (`tests/fixtures/forecaster`). No network.
use chrono::DateTime;
use flate2::read::GzDecoder;
use kallbet_ai::adapters::feature_store::{
    SqliteFeatureStore,
    store::{
        FinishedMatch, NewObservation, ObservationKind, Side, StoredRecord, UpcomingMatch,
        WeekEntry,
    },
};
use kallbet_ai::adapters::picks::{
    self, COIN_FLIP, Window,
    cli::{self, Args},
    mvp::{FormBook, UNLINKED_FINISH},
    score,
};
use kallbet_ai::forecaster::live::{LiveForecaster, Variant};
use kallbet_ai::forecaster_features::store::{
    FeatureRequest, FeatureRows, Observation, VrsEstimate,
};
use kallbet_ai::{Clock, Format, Instant};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, path::Path, path::PathBuf};

const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;
/// "Now" for the fixture: after every stored result (the newest finishes
/// 2026-11-06).
const NOW: i64 = 1_794_000_000_000_000;

fn models() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forecaster")
}

fn instant(micros: i64) -> Instant {
    DateTime::from_timestamp_micros(micros).unwrap()
}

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
}

fn fixture() -> Fixture {
    let bytes = include_bytes!("fixtures/forecaster/features.json.gz");
    let mut json = Vec::new();
    GzDecoder::new(bytes.as_slice())
        .read_to_end(&mut json)
        .unwrap();
    serde_json::from_slice(&json).unwrap()
}

fn side(key: &str) -> Side {
    Side {
        id: None,
        name: key.into(),
        key: key.into(),
    }
}

/// The fixture's history as the collectors would store it, and the dated
/// market / Valve inputs of its hypothetical pairings (match id 0).
async fn load_history(store: &SqliteFeatureStore, rows: &FeatureRows, cases: &[Case]) {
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
                lan: None,
                details: r.details.clone(),
                maps: r.maps.clone(),
                finished_at: Some(r.finished_at),
            };
            (rec, 1)
        })
        .collect();
    store.upsert_records(&records).await.unwrap();
    for week in &rows.ranking_weeks {
        let date = DateTime::from_timestamp_micros(week.observed_at)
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
    for case in cases.iter().filter(|c| c.request.match_id.is_none()) {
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
                match_id: None,
                teams: r.teams.clone(),
                format: r.format,
                observed_at: at,
                value,
                source: "fixture".into(),
            });
        }
    }
    store.record_observations(&observations, 1).await.unwrap();
}

fn upcoming(
    id: i64,
    teams: [&str; 2],
    format: Option<Format>,
    tier: &str,
    at: i64,
) -> UpcomingMatch {
    UpcomingMatch {
        match_id: id,
        tournament_id: None,
        serie_id: Some(7),
        tier: Some(tier.into()),
        teams: teams.map(side),
        format,
        scheduled_at: at,
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: SqliteFeatureStore,
    /// The listed pairings that should be forecast: (PandaScore id, teams, format, tier).
    listed: Vec<(i64, [String; 2], Format, String)>,
}

/// The fixture store with an upcoming list: the fixture's hypothetical
/// pairings 3 h from now, one with a team the store does not know, and rows
/// the forecast must leave out (started, beyond the window, finished).
async fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sidecar.db");
    let store = SqliteFeatureStore::open(&path).await.unwrap();
    let Fixture { history, cases } = fixture();
    load_history(&store, &history, &cases).await;
    let mut rows = vec![];
    let mut listed = vec![];
    for (i, case) in cases
        .iter()
        .filter(|c| c.request.match_id.is_none())
        .enumerate()
    {
        let r = &case.request;
        let tier = r.tier.clone().unwrap_or_else(|| "s".into());
        let id = 900 + i as i64;
        rows.push(upcoming(
            id,
            [r.teams[0].as_str(), r.teams[1].as_str()],
            Some(r.format),
            &tier,
            NOW + 3 * HOUR + i as i64,
        ));
        listed.push((id, r.teams.clone(), r.format, tier));
    }
    // A Bo5 between two known teams, and a team with no history at all.
    rows.push(upcoming(
        950,
        ["spirit", "b8"],
        Some(Format::Bo5),
        "s",
        NOW + 5 * HOUR,
    ));
    listed.push((950, ["spirit".into(), "b8".into()], Format::Bo5, "s".into()));
    rows.push(upcoming(
        951,
        ["spirit", "nobodyknows"],
        Some(Format::Bo3),
        "s",
        NOW + 6 * HOUR,
    ));
    // Left out: already started, beyond the 2-day window, already finished.
    rows.push(upcoming(
        960,
        ["spirit", "astralis"],
        Some(Format::Bo3),
        "s",
        NOW - HOUR,
    ));
    rows.push(upcoming(
        961,
        ["spirit", "astralis"],
        Some(Format::Bo3),
        "s",
        NOW + 3 * DAY,
    ));
    let finished_id = history.results[0].match_id;
    rows.push(upcoming(
        finished_id,
        ["spirit", "astralis"],
        Some(Format::Bo3),
        "s",
        NOW + HOUR,
    ));
    store.upsert_upcoming(&rows, NOW - HOUR).await.unwrap();
    Setup {
        _dir: dir,
        path,
        store,
        listed,
    }
}

// ---------------------------------------------------------------- forecast values

#[tokio::test]
async fn the_forecast_equals_the_pairwise_hook_for_every_variant() {
    let s = setup().await;
    let now = instant(NOW);
    for variant in [Variant::Ensemble, Variant::LgbmExt, Variant::LogregExt] {
        let forecaster = LiveForecaster::load(variant, &models(), "s");
        let report = picks::forecast(&s.store, &forecaster, Window::Days(2), now)
            .await
            .unwrap();
        assert_eq!(report.schema, "kallbet-forecast/1");
        assert_eq!(report.variant, variant.label());
        assert_eq!(report.model, forecaster.identity());
        assert!(report.model_version.is_some());
        let ids: Vec<i64> = report
            .matches
            .iter()
            .map(|m| m.pandascore_match_id)
            .collect();
        let mut expected: Vec<i64> = s.listed.iter().map(|l| l.0).collect();
        expected.push(951);
        assert_eq!(
            ids, expected,
            "{variant:?}: soonest first, started/far/finished left out"
        );
        for (id, teams, format, tier) in &s.listed {
            let m = report
                .matches
                .iter()
                .find(|m| m.pandascore_match_id == *id)
                .unwrap();
            // The Pick'em hook with the Event tier PandaScore lists.
            let hook = LiveForecaster::load(variant, &models(), tier);
            let expected = hook
                .pairwise(
                    &s.store,
                    [teams[0].as_str(), teams[1].as_str()],
                    *format,
                    now,
                )
                .await
                .unwrap_or_else(|e| panic!("{variant:?} {teams:?}: {e}"));
            let p = m.p_team_a.unwrap();
            assert!(
                (p - expected).abs() < 1e-12,
                "{variant:?} {teams:?}: forecast {p}, pairwise {expected}"
            );
            assert_eq!(m.source, "forecaster");
            assert!(m.fallback.is_none());
            assert_eq!(m.tier.as_deref(), Some(tier.as_str()));
            let a = p >= 0.5;
            assert_eq!(
                m.pick.as_deref(),
                Some(teams[if a { 0 } else { 1 }].as_str())
            );
            assert_eq!(m.pick_side, Some(if a { "a" } else { "b" }));
            assert_eq!(m.p_pick, Some(p.max(1.0 - p)));
            assert_eq!(m.near_coin_flip, Some(p.max(1.0 - p) < COIN_FLIP));
            let suggested = score::suggest(p, *format).unwrap();
            let shown = m.score.as_ref().unwrap();
            assert_eq!(
                (shown.team_a, shown.team_b),
                (suggested.team_a, suggested.team_b)
            );
            assert_eq!(shown.probability, suggested.probability);
            let mvp = m.mvp.as_ref().unwrap();
            assert_eq!(Some(&mvp.team), m.pick.as_ref());
        }
    }
}

#[tokio::test]
async fn a_team_without_history_falls_back_to_the_anchor_and_says_why() {
    let s = setup().await;
    let forecaster = LiveForecaster::load(Variant::Ensemble, &models(), "s");
    let report = picks::forecast(&s.store, &forecaster, Window::Days(2), instant(NOW))
        .await
        .unwrap();
    let m = report
        .matches
        .iter()
        .find(|m| m.pandascore_match_id == 951)
        .unwrap();
    let why = m.fallback.as_ref().unwrap();
    assert_eq!(why.kind, "missing_inputs");
    assert!(why.reason.contains("nobodyknows"), "{}", why.reason);
    // Neither a market quote nor a Valve rating for the pair: no pick at all.
    assert_eq!(m.source, "none");
    assert_eq!(m.pick, None);
    assert_eq!(m.mvp, None);
    // No model file: every Match is the anchor's, with the reason.
    let empty = tempfile::tempdir().unwrap();
    let none = LiveForecaster::load(Variant::LgbmExt, empty.path(), "s");
    let report = picks::forecast(&s.store, &none, Window::Days(2), instant(NOW))
        .await
        .unwrap();
    assert!(report.model.ends_with("/unavailable"));
    let spirit = report
        .matches
        .iter()
        .find(|m| m.team_a == "spirit" && m.team_b == "astralis")
        .unwrap();
    assert_eq!(spirit.fallback.as_ref().unwrap().kind, "no_model_file");
    // The fixture's dated market and Valve inputs of that pairing, blended
    // as the live anchor.
    assert_eq!(spirit.source, "anchor");
    assert!(spirit.p_team_a.is_some());
}

#[tokio::test]
async fn an_hltv_event_selects_the_upcoming_matches_of_its_pandascore_serie() {
    let s = setup().await;
    let forecaster = LiveForecaster::load(Variant::LogregExt, &models(), "s");
    // Not linked yet: refused with the way out.
    let err = picks::forecast(&s.store, &forecaster, Window::Event(8040), instant(NOW))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("--days"), "{err}");
    // A finished Match of serie 7 with an HLTV record of event 8040.
    let done = FinishedMatch {
        match_id: 77,
        tournament_id: Some(1),
        serie_id: Some(7),
        event: Some("IEM Test 2026".into()),
        tier: Some("s".into()),
        teams: [side("spirit"), side("astralis")],
        format: Some(Format::Bo3),
        scheduled_at: Some(NOW - 2 * DAY),
        begin_at: Some(NOW - 2 * DAY),
        cutoff: NOW - 2 * DAY - HOUR / 4,
        a_won: true,
        scores: Some([2, 0]),
        finished_at: Some(NOW - 2 * DAY + 2 * HOUR),
    };
    s.store
        .upsert_matches(std::slice::from_ref(&done), 2)
        .await
        .unwrap();
    let mut record = mvp_record(
        5_000,
        ["spirit", "astralis"],
        NOW - 2 * DAY,
        Some(NOW - 2 * DAY + 2 * HOUR),
        [vec![], vec![]],
    );
    record.match_id = Some(77);
    record.event_id = Some(8040);
    s.store.upsert_records(&[(record, 2)]).await.unwrap();
    // One upcoming Match of another serie is not in the event.
    let mut other = upcoming(
        970,
        ["spirit", "b8"],
        Some(Format::Bo3),
        "a",
        NOW + 2 * HOUR,
    );
    other.serie_id = Some(8);
    s.store.upsert_upcoming(&[other], NOW - HOUR).await.unwrap();
    let report = picks::forecast(&s.store, &forecaster, Window::Event(8040), instant(NOW))
        .await
        .unwrap();
    assert_eq!(report.window, json!({"event": 8040, "series": [7]}));
    let ids: Vec<i64> = report
        .matches
        .iter()
        .map(|m| m.pandascore_match_id)
        .collect();
    assert!(!ids.contains(&970));
    // Not bound by the day window: the far Match of the serie is in.
    assert!(ids.contains(&961));
    assert!(
        report
            .matches
            .iter()
            .all(|m| m.event.as_deref() == Some("IEM Test 2026"))
    );
    // No upcoming pass recorded: nothing is marked stale.
    assert_eq!(report.upcoming_listed_at, None);
    assert!(report.matches.iter().all(|m| !m.stale));
}

// ---------------------------------------------------------------- scoreline math

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn the_bo3_suggestion_is_the_favourite_two_nil_with_q_squared() {
    // q = 0.6: p = 0.36 (3 - 1.2) = 0.648; P(2-0) = 0.36, P(2-1) = 2 (0.36)(0.4) = 0.288,
    // P(1-2) = 2 (0.6)(0.16) = 0.192, P(0-2) = 0.16.
    assert!(close(score::map_probability(0.648, Format::Bo3), 0.6));
    let d = score::distribution(0.6, Format::Bo3);
    let got: Vec<(u8, u8, f64)> = d
        .iter()
        .map(|s| (s.team_a, s.team_b, s.probability))
        .collect();
    for ((a, b, p), (ea, eb, ep)) in
        got.iter()
            .zip([(2, 0, 0.36), (2, 1, 0.288), (1, 2, 0.192), (0, 2, 0.16)])
    {
        assert_eq!((*a, *b), (ea, eb));
        assert!(close(*p, ep), "{a}-{b}: {p} vs {ep}");
    }
    let s = score::suggest(0.648, Format::Bo3).unwrap();
    assert_eq!((s.team_a, s.team_b, s.label()), (2, 0, "2-0".to_owned()));
    assert!(close(s.probability, 0.36));
    // Team B the favourite: team B's 2-0, P = 0.36.
    let s = score::suggest(1.0 - 0.648, Format::Bo3).unwrap();
    assert_eq!((s.team_a, s.team_b), (0, 2));
    assert!(close(s.probability, 0.36));
    // An even series: four scorelines at 25%, the tie goes to team A's 2-0.
    let s = score::suggest(0.5, Format::Bo3).unwrap();
    assert_eq!((s.team_a, s.team_b), (2, 0));
    assert!(close(s.probability, 0.25));
    assert!(score::suggest(0.7, Format::Bo1).is_none());
}

#[test]
fn the_bo5_suggestion_is_three_one_below_two_thirds_and_three_nil_above() {
    // q = 0.6: p = 0.216 (10 - 9 + 2.16) = 0.68256; P(3-0) = 0.216,
    // P(3-1) = 3 (0.216)(0.4) = 0.2592, P(3-2) = 6 (0.216)(0.16) = 0.20736.
    let s = score::suggest(0.68256, Format::Bo5).unwrap();
    assert_eq!((s.team_a, s.team_b), (3, 1));
    assert!(close(s.probability, 0.2592), "{}", s.probability);
    let d = score::distribution(0.6, Format::Bo5);
    assert_eq!(d.len(), 6);
    assert!(close(d.iter().map(|s| s.probability).sum::<f64>(), 1.0));
    assert!(close(d[2].probability, 0.20736));
    // q = 0.7: p = 0.343 (10 - 10.5 + 2.94) = 0.83692; P(3-0) = 0.343 > P(3-1) = 0.3087.
    let s = score::suggest(0.83692, Format::Bo5).unwrap();
    assert_eq!((s.team_a, s.team_b), (3, 0));
    assert!(close(s.probability, 0.343));
}

// ---------------------------------------------------------------- MVP

/// A record with full series stats: per team, (player id, nickname, rating, ADR).
fn mvp_record(
    id: i64,
    teams: [&str; 2],
    started: i64,
    finished: Option<i64>,
    players: [Vec<(i64, &str, f64, f64)>; 2],
) -> StoredRecord {
    let overall: Vec<Value> = (0..2)
        .map(|i| {
            json!({
                "team_id": null,
                "team_name": teams[i],
                "players": players[i].iter().map(|(pid, nick, rating, adr)| json!({
                    "player_id": pid, "nickname": nick, "kills": 20, "deaths": 15,
                    "adr": adr, "rating": rating, "rating_version": "3.0",
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    StoredRecord {
        hltv_match_id: id,
        match_id: None,
        teams: teams.map(side),
        event_id: None,
        event_name: None,
        format: Some("bo3".into()),
        started_at: started,
        lan: None,
        details: json!({"started_at": started, "overall": overall, "per_map": [], "veto": [],
            "halves": [], "sides": {}, "lineups": null, "igl": null}),
        maps: vec![],
        finished_at: finished,
    }
}

#[tokio::test]
async fn the_mvp_is_the_best_decayed_rating_of_the_winners_previous_five() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteFeatureStore::open(&dir.path().join("sidecar.db"))
        .await
        .unwrap();
    let c = NOW;
    let five = |ratings: [f64; 5], adrs: [f64; 5]| -> Vec<(i64, &'static str, f64, f64)> {
        let nicks = ["one", "two", "three", "four", "five"];
        (0..5)
            .map(|i| (i as i64 + 1, nicks[i], ratings[i], adrs[i]))
            .collect()
    };
    let foes: Vec<(i64, &str, f64, f64)> = (0..5).map(|i| (100 + i, "foe", 1.0, 70.0)).collect();
    let records = vec![
        // 240 days before the cutoff (weight 0.25): player 1 at 1.10.
        (
            mvp_record(
                1,
                ["alpha", "omega"],
                c - 240 * DAY,
                Some(c - 240 * DAY + 2 * HOUR),
                [
                    five(
                        [1.10, 1.00, 1.00, 1.00, 1.00],
                        [80.0, 70.0, 70.0, 70.0, 70.0],
                    ),
                    foes.clone(),
                ],
            ),
            1,
        ),
        // 120 days before (weight 0.5): the previous five. Players 4 and 5
        // tie on rating, 5 has the higher ADR.
        (
            mvp_record(
                2,
                ["omega", "alpha"],
                c - 120 * DAY,
                Some(c - 120 * DAY + 2 * HOUR),
                [
                    foes.clone(),
                    five(
                        [1.30, 1.50, 0.90, 1.20, 1.20],
                        [85.0, 90.0, 60.0, 70.0, 75.0],
                    ),
                ],
            ),
            1,
        ),
        // Unlinked, started 13 h before: visible 12 h after its start. It
        // lists one beta player: not a five.
        (
            mvp_record(
                3,
                ["beta", "gamma"],
                c - 13 * HOUR,
                None,
                [vec![(50, "b1", 1.0, 70.0)], vec![]],
            ),
            1,
        ),
        // Unlinked, started 1 h before the cutoff: not visible yet.
        (
            mvp_record(
                4,
                ["alpha", "omega"],
                c - HOUR,
                None,
                [
                    (200..205).map(|i| (i, "new", 2.0, 120.0)).collect(),
                    foes.clone(),
                ],
            ),
            1,
        ),
        // Finished after the cutoff: not visible.
        (
            mvp_record(
                5,
                ["alpha", "omega"],
                c - 2 * HOUR,
                Some(c + HOUR),
                [
                    (300..305).map(|i| (i, "late", 2.0, 120.0)).collect(),
                    foes.clone(),
                ],
            ),
            1,
        ),
    ];
    store.upsert_records(&records).await.unwrap();
    let book = FormBook::load(store.pool(), c).await.unwrap();
    // Decayed rating = (sum w x + 2 * 1.0) / (sum w + 2):
    //   player 1: (0.25 * 1.10 + 0.5 * 1.30 + 2) / 2.75 = 2.925 / 2.75
    //   player 2: (0.25 * 1.00 + 0.5 * 1.50 + 2) / 2.75 = 3.0 / 2.75
    //   player 4, 5: (0.25 + 0.6 + 2) / 2.75 = 2.85 / 2.75; ADR 4: (17.5 + 35 + 150) / 2.75,
    //   5: (17.5 + 37.5 + 150) / 2.75: player 5 first.
    let alpha = book.suggest("Alpha");
    assert_eq!(alpha.status, "ok");
    assert_eq!(alpha.lineup_hltv_match_id, Some(2));
    assert_eq!(alpha.lineup_started_at, Some(c - 120 * DAY));
    let ids: Vec<i64> = alpha.top.iter().map(|p| p.player_id).collect();
    assert_eq!(ids, vec![2, 1, 5]);
    assert_eq!(alpha.top[0].nickname, "two");
    assert!(close(alpha.top[0].rating, 3.0 / 2.75));
    assert!(close(alpha.top[1].rating, 2.925 / 2.75));
    assert!(close(alpha.top[2].rating, 2.85 / 2.75));
    assert!(close(alpha.top[2].adr, 205.0 / 2.75));
    assert_eq!(alpha.top[0].series, 2);
    assert_eq!(book.form(4).rating, alpha.top[2].rating);
    assert!(book.form(4).adr < alpha.top[2].adr);
    // A player with no visible series is the prior.
    let nobody = book.form(999);
    assert_eq!((nobody.rating, nobody.adr, nobody.series), (1.0, 75.0, 0));
    // `best_of` restricts to the given lineup and skips unrated players (999)
    // even when rated players are below 1.0, breaking ties by ADR then id.
    assert_eq!(book.best_of(&[999, 1, 2, 4, 5]).unwrap().player_id, 2);
    assert_eq!(book.best_of(&[999, 4, 5]).unwrap().player_id, 5);
    assert_eq!(book.best_of(&[999, 998]), None);
    assert_eq!(book.best_of(&[]), None);
    // Beta's newest record lists one player: no lineup data; delta has none.
    for team in ["beta", "delta"] {
        let s = book.suggest(team);
        assert_eq!(s.status, "no_lineup_data");
        assert!(s.top.is_empty());
    }
    assert_eq!(UNLINKED_FINISH, 12 * HOUR);
    // Later: record 5 once it finished, record 4 from its start + 12 h.
    let later = FormBook::load(store.pool(), c + 10 * HOUR).await.unwrap();
    assert_eq!(later.suggest("alpha").lineup_hltv_match_id, Some(5));
    let after = FormBook::load(store.pool(), c + 12 * HOUR).await.unwrap();
    assert_eq!(after.suggest("alpha").lineup_hltv_match_id, Some(4));
    assert_eq!(after.suggest("alpha").top[0].nickname, "new");
}

// ---------------------------------------------------------------- no Predictions read

#[tokio::test]
async fn the_forecast_reads_no_prediction_of_a_member_or_a_bot() {
    let s = setup().await;
    // Every table that holds a Prediction or a bot decision is gone: the
    // forecast does not notice.
    for drop in [
        "DROP TABLE submitted_predictions",
        "DROP TABLE unadjusted_submissions",
        "DROP TABLE decisions",
        "DROP TABLE dossier_runs",
        "DROP TABLE submitted_pickems",
        "DROP TABLE forecast_log",
    ] {
        sqlx::query(drop)
            .execute(s.store.pool())
            .await
            .unwrap_or_else(|e| panic!("{drop}: {e}"));
    }
    let forecaster = LiveForecaster::load(Variant::Ensemble, &models(), "s");
    let report = picks::forecast(&s.store, &forecaster, Window::Days(2), instant(NOW))
        .await
        .unwrap();
    assert!(!report.matches.is_empty());
    // And its code names none of them, nor the KallBet API.
    let code = [
        include_str!("../src/adapters/picks/mod.rs"),
        include_str!("../src/adapters/picks/cli.rs"),
        include_str!("../src/adapters/picks/mvp.rs"),
        include_str!("../src/adapters/picks/score.rs"),
    ]
    .concat();
    for name in [
        "submitted_predictions",
        "unadjusted_submissions",
        "decisions",
        "dossier_runs",
        "submitted_pickems",
        "forecast_log",
        "/api/",
        "LeaguePlatform",
    ] {
        assert!(!code.contains(name), "the forecast code mentions {name}");
    }
}

// ---------------------------------------------------------------- the command

struct At(i64);
impl Clock for At {
    fn now(&self) -> Instant {
        instant(self.0)
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn the_command_line_is_parsed_and_checked() {
    let a = cli::parse(&strings(&[
        "--event",
        "8040",
        "--variant",
        "lgbm-ext",
        "--json",
    ]))
    .unwrap();
    assert_eq!(
        a,
        Args {
            window: Window::Event(8040),
            variant: Some(Variant::LgbmExt),
            json: true,
            collect: false,
            db: None,
            models: None,
            tier: None,
        }
    );
    assert_eq!(cli::parse(&[]).unwrap().window, Window::Days(2));
    assert_eq!(
        cli::parse(&strings(&["--days", "5", "--collect"]))
            .unwrap()
            .window,
        Window::Days(5)
    );
    for bad in [
        &["--event", "8040", "--days", "2"][..],
        &["--variant", "xgb"],
        &["--days", "0"],
        &["--event", "x"],
        &["--tier", "z"],
        &["--frobnicate"],
    ] {
        assert!(cli::parse(&strings(bad)).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn the_command_prints_stable_json_and_a_table() {
    let s = setup().await;
    let db = s.path.to_str().unwrap().to_owned();
    let dir = models().to_str().unwrap().to_owned();
    let json_out = cli::run_at(
        &strings(&[
            "--db",
            &db,
            "--models",
            &dir,
            "--variant",
            "ensemble",
            "--json",
        ]),
        &At(NOW),
    )
    .await
    .unwrap();
    let v: Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(v["schema"], "kallbet-forecast/1");
    assert_eq!(v["cutoff"], "2026-11-06T21:20:00Z");
    assert_eq!(v["window"], json!({"days": 2}));
    assert_eq!(v["near_coin_flip_threshold"], json!(0.55));
    let first = &v["matches"][0];
    for key in [
        "pandascore_match_id",
        "event",
        "tier",
        "start",
        "format",
        "format_known",
        "team_a",
        "team_b",
        "p_team_a",
        "source",
        "pick",
        "pick_side",
        "p_pick",
        "fallback",
        "near_coin_flip",
        "score",
        "mvp",
        "listed_at",
        "stale",
    ] {
        assert!(first.get(key).is_some(), "missing {key}");
    }
    assert_eq!(first["start"], "2026-11-07T00:20:00Z");
    let table = cli::run_at(&strings(&["--db", &db, "--models", &dir]), &At(NOW))
        .await
        .unwrap();
    assert!(table.contains("Start (UTC)"), "{table}");
    assert!(table.contains("spirit vs astralis"), "{table}");
    assert!(
        table.contains("spirit vs nobodyknows: none decided (missing inputs"),
        "{table}"
    );
    // A missing store is refused, not created.
    let missing = s._dir.path().join("nope.db");
    let err = cli::run_at(
        &strings(&["--db", missing.to_str().unwrap(), "--models", &dir]),
        &At(NOW),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("does not exist"));
    assert!(!missing.exists());
}
