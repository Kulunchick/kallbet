//! Seam 1: Bot Users make an MVP Pick deterministically after the winner
//! decision, refresh at PreLock, re-pick on lineup changes, and leave it empty
//! without lineups or form, with zero LLM calls for the MVP Pick.
mod support;

use async_trait::async_trait;
use chrono::Duration;
use kallbet::{
    domain::{MatchId, StageKind, TeamId},
    poller,
    ports::{Lineup, LineupPlayer},
    testing::EventSnapshotBuilder,
};
use kallbet_ai::{
    adapters::{
        debate::{self, DebateConfig},
        feature_store::{
            SqliteFeatureStore,
            store::{Side, StoredRecord},
        },
        llm::Providers,
    },
    *,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use support::Harness;

fn lineup(team: i64, players: &[(i64, &str)]) -> Lineup {
    Lineup {
        team_id: TeamId(team),
        players: players
            .iter()
            .map(|&(id, nick)| LineupPlayer {
                id,
                nickname: nick.to_owned(),
            })
            .collect(),
    }
}

fn hltv_record(
    hltv_match_id: i64,
    teams: [&str; 2],
    started_at: Instant,
    finished_at: Option<Instant>,
    players: [Vec<(i64, &str, f64, f64)>; 2],
) -> (StoredRecord, i64) {
    let overall: Vec<Value> = (0..2)
        .map(|i| {
            json!({
                "team_id": null,
                "team_name": teams[i],
                "players": players[i]
                    .iter()
                    .map(|(id, nick, rating, adr)| json!({
                        "player_id": id,
                        "nickname": nick,
                        "kills": 20,
                        "deaths": 15,
                        "adr": adr,
                        "rating": rating,
                        "rating_version": "3.0",
                    }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let started = started_at.timestamp_micros();
    (
        StoredRecord {
            hltv_match_id,
            match_id: None,
            teams: teams.map(|t| Side::named(None, t)),
            event_id: None,
            event_name: None,
            format: Some("bo3".into()),
            started_at: started,
            lan: None,
            details: json!({
                "started_at": started,
                "overall": overall,
                "per_map": [],
                "veto": [],
                "halves": [],
                "sides": {},
                "lineups": null,
                "igl": null,
            }),
            maps: vec![],
            finished_at: finished_at.map(|t| t.timestamp_micros()),
        },
        1,
    )
}

fn bot_pick_on(view: &Value) -> Value {
    view["stages"][0]["groups"][0]["matches"][0]["predictions"]["revealed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["is_bot"] == true)
        .unwrap()
        .clone()
}

/// The bot's revealed pick on Match 42 with the parts the human is shown only
/// from Hard Lock on filled in from the stored Prediction (ADR-0006).
async fn bot_pick_with_parts(h: &Harness, league: i64, view: &Value) -> Value {
    support::with_stored_parts(&h.app, league, 42, bot_pick_on(view)).await
}

#[tokio::test]
async fn bot_picks_best_form_mvp_of_winners_lineup_refreshes_at_prelock_and_repicks_on_lineup_change()
 {
    let h = Harness::new().await;
    let now: Instant = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(now);
    let start = now + Duration::hours(4);

    h.app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", start)
            .build(now),
    );
    h.app.source.put_lineups(
        MatchId(42),
        vec![
            lineup(
                1,
                &[
                    (11, "torzsi"),
                    (12, "xertioN"),
                    (13, "Brollan"),
                    (14, "Jimpphat"),
                    (15, "siuhy"),
                ],
            ),
            lineup(
                2,
                &[
                    (21, "ZywOo"),
                    (22, "ropz"),
                    (23, "flameZ"),
                    (24, "mezii"),
                    (25, "apEX"),
                ],
            ),
        ],
    );

    let human = h.app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name": "Friends", "event_id": 99}))
        .await
        .json();
    let id = league["id"].as_i64().unwrap();
    let invite = format!(
        "{}/join/{}",
        h.base,
        league["invite_token"].as_str().unwrap()
    );
    let path = format!("/api/leagues/{id}/matches");
    poller::tick(&h.app.state).await;

    let mut sidecar = h.sidecar(&invite).await;
    let store = SqliteFeatureStore::new(sidecar.audit.pool());
    store
        .upsert_records(&[
            // Past HLTV record visible before `now`: xertioN (12) is MOUZ's best;
            // ZywOo (21) on the opposing team is higher overall, so picking 12 proves
            // restriction to the picked winner's lineup.
            hltv_record(
                1001,
                ["MOUZ", "Vitality"],
                now - Duration::days(10),
                Some(now - Duration::days(10) + Duration::hours(2)),
                [
                    vec![
                        (11, "torzsi", 1.15, 78.0),
                        (12, "xertioN", 1.32, 88.0),
                        (13, "Brollan", 1.05, 74.0),
                        (14, "Jimpphat", 1.08, 75.0),
                        (15, "siuhy", 0.92, 65.0),
                    ],
                    vec![
                        (21, "ZywOo", 1.55, 95.0),
                        (22, "ropz", 1.20, 80.0),
                        (23, "flameZ", 1.12, 77.0),
                        (24, "mezii", 1.01, 70.0),
                        (25, "apEX", 0.90, 64.0),
                    ],
                ],
            ),
            // Future record (not yet finished during the match window): must stay invisible.
            hltv_record(
                1002,
                ["MOUZ", "FaZe"],
                now - Duration::hours(1),
                Some(start + Duration::hours(1)),
                [
                    vec![(14, "Jimpphat", 2.00, 120.0)],
                    vec![(31, "karrigan", 0.85, 60.0)],
                ],
            ),
        ])
        .await
        .unwrap();

    // Draft tick: picks MOUZ (1), 2-0, and xertioN (12) with zero LLM calls.
    assert_eq!(h.tick(&mut sidecar, now).await.unwrap(), 1);
    assert!(h.scripts.llm_calls.lock().unwrap().is_empty());

    // Human predicts -> early Reveal; human sees bot's MVP Pick and mvp_form.
    assert!(
        human
            .put(&format!("{path}/42/prediction"), &json!({"team_id": 2}))
            .await
            .status
            .is_success()
    );
    h.app.clock.advance(Duration::minutes(5));
    let shown = bot_pick_on(&human.get(&path).await.json());
    assert_eq!(shown["team_id"], 1);
    for hidden in ["score", "mvp_player_id", "mvp_nickname"] {
        assert_eq!(
            shown[hidden],
            Value::Null,
            "hidden until Hard Lock: {shown}"
        );
    }
    assert!(shown["rationale"]["mvp_form"].is_null(), "{shown}");
    let draft = bot_pick_with_parts(&h, id, &human.get(&path).await.json()).await;
    assert_eq!(draft["team_id"], 1);
    assert_eq!(draft["score"], json!({"team_a": 2, "team_b": 0}));
    assert_eq!(draft["mvp_player_id"], 12);
    assert_eq!(draft["mvp_nickname"], "xertioN");
    let form = draft["rationale"]["mvp_form"].as_f64().unwrap();
    assert!(form > 1.05 && form < 1.20, "unexpected mvp_form: {form}");
    assert_eq!(draft["rationale"]["preliminary"], true);

    // Lineup changes in Draft window: xertioN (12) leaves and stand-in (16) joins.
    // The server refreshes lineups during the last hour before Hard Lock.
    h.app.source.put_lineups(
        MatchId(42),
        vec![
            lineup(
                1,
                &[
                    (11, "torzsi"),
                    (16, "standin"),
                    (13, "Brollan"),
                    (14, "Jimpphat"),
                    (15, "siuhy"),
                ],
            ),
            lineup(
                2,
                &[
                    (21, "ZywOo"),
                    (22, "ropz"),
                    (23, "flameZ"),
                    (24, "mezii"),
                    (25, "apEX"),
                ],
            ),
        ],
    );
    let repick_at = start - Duration::minutes(60);
    h.app.clock.set(repick_at);
    poller::tick(&h.app.state).await;

    // On the bot's next tick it detects the changed lineup and re-picks torzsi (11).
    assert_eq!(h.tick(&mut sidecar, repick_at).await.unwrap(), 1);
    assert!(h.scripts.llm_calls.lock().unwrap().is_empty());
    let repicked = bot_pick_with_parts(&h, id, &human.get(&path).await.json()).await;
    assert_eq!(repicked["team_id"], 1);
    assert_eq!(repicked["mvp_player_id"], 11);
    assert_eq!(repicked["mvp_nickname"], "torzsi");
    assert!(repicked["rationale"]["mvp_form"].as_f64().unwrap() < form);
    assert_eq!(repicked["rationale"]["preliminary"], true);

    // Next tick with unchanged lineup does nothing.
    assert_eq!(
        h.tick(&mut sidecar, repick_at + Duration::minutes(1))
            .await
            .unwrap(),
        0
    );

    // PreLock refresh at T-22m: updates preliminary=false and keeps the MVP Pick.
    let prelock = start - Duration::minutes(22);
    assert_eq!(h.tick(&mut sidecar, prelock).await.unwrap(), 1);
    assert!(h.scripts.llm_calls.lock().unwrap().is_empty());
    let final_pick = bot_pick_with_parts(&h, id, &human.get(&path).await.json()).await;
    assert_eq!(final_pick["mvp_player_id"], 11);
    assert_eq!(final_pick["mvp_nickname"], "torzsi");
    assert_eq!(final_pick["rationale"]["preliminary"], false);
    assert!(final_pick["rationale"]["mvp_form"].as_f64().is_some());

    // Audit records all three submissions with their mvp_player_id.
    let subs = sidecar.audit.submissions().await.unwrap();
    let mvps: Vec<Option<i64>> = subs.iter().map(|s| s.mvp_player_id).collect();
    assert_eq!(mvps, vec![Some(12), Some(11), Some(11)]);
}

#[tokio::test]
async fn without_lineups_or_form_bot_sends_no_mvp_pick_while_winner_and_score_write() {
    let h = Harness::new().await;
    let now: Instant = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(now);
    let start = now + Duration::hours(4);

    // Match 42: no lineups at all.
    // Match 43: lineups announced, but only Vitality (the loser) has form in the store.
    h.app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", start)
            .swiss_match(
                43,
                (1, 0, 0),
                "MOUZ",
                "Vitality",
                start + Duration::hours(1),
            )
            .build(now),
    );
    h.app.source.put_lineups(
        MatchId(43),
        vec![
            lineup(
                1,
                &[
                    (101, "m1"),
                    (102, "m2"),
                    (103, "m3"),
                    (104, "m4"),
                    (105, "m5"),
                ],
            ),
            lineup(
                2,
                &[
                    (21, "ZywOo"),
                    (22, "ropz"),
                    (23, "flameZ"),
                    (24, "mezii"),
                    (25, "apEX"),
                ],
            ),
        ],
    );

    let human = h.app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name": "Friends", "event_id": 99}))
        .await
        .json();
    let id = league["id"].as_i64().unwrap();
    let invite = format!(
        "{}/join/{}",
        h.base,
        league["invite_token"].as_str().unwrap()
    );
    let path = format!("/api/leagues/{id}/matches");
    poller::tick(&h.app.state).await;

    let mut sidecar = h.sidecar(&invite).await;
    SqliteFeatureStore::new(sidecar.audit.pool())
        .upsert_records(&[hltv_record(
            2001,
            ["Vitality", "FaZe"],
            now - Duration::days(5),
            Some(now - Duration::days(5) + Duration::hours(2)),
            [
                vec![(21, "ZywOo", 1.45, 92.0)],
                vec![(31, "karrigan", 0.90, 62.0)],
            ],
        )])
        .await
        .unwrap();

    assert_eq!(h.tick(&mut sidecar, now).await.unwrap(), 2);
    for m in [42, 43] {
        assert!(
            human
                .put(&format!("{path}/{m}/prediction"), &json!({"team_id": 2}))
                .await
                .status
                .is_success()
        );
    }
    h.app.clock.advance(Duration::minutes(5));
    let view = human.get(&path).await.json();
    for idx in 0..2 {
        let card = &view["stages"][0]["groups"][0]["matches"][idx];
        let pick = card["predictions"]["revealed"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["is_bot"] == true)
            .unwrap()
            .clone();
        let game = card["id"].as_i64().unwrap();
        let pick = support::with_stored_parts(&h.app, id, game, pick).await;
        assert_eq!(pick["team_id"], 1);
        assert_eq!(pick["score"], json!({"team_a": 2, "team_b": 0}));
        assert!(pick["mvp_player_id"].is_null());
        assert!(pick["rationale"]["mvp_form"].is_null());
    }
}

struct CountingLlm(AtomicUsize);

#[async_trait]
impl LlmRuntime for CountingLlm {
    async fn evaluate(
        &self,
        _: &BotProfile,
        _: &Dossier,
        _: Tier,
        _: &RolePrompt,
    ) -> Result<Option<Value>, LlmError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Some(json!({
            "delta": 0,
            "factors": [],
            "summary": {
                "en": "Backing the favourite.",
                "ru": "Ставка на фаворита.",
                "uk": "Ставка на фаворита."
            }
        })))
    }
}

#[tokio::test]
async fn hybrid_anchored_makes_no_llm_call_for_mvp_or_lineup_repick() {
    let h = Harness::new().await;
    let now: Instant = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(now);
    let start = now + Duration::hours(2);

    h.app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", start)
            .build(now),
    );
    h.app.source.put_lineups(
        MatchId(42),
        vec![
            lineup(
                1,
                &[
                    (11, "torzsi"),
                    (12, "xertioN"),
                    (13, "Brollan"),
                    (14, "Jimpphat"),
                    (15, "siuhy"),
                ],
            ),
            lineup(
                2,
                &[
                    (21, "ZywOo"),
                    (22, "ropz"),
                    (23, "flameZ"),
                    (24, "mezii"),
                    (25, "apEX"),
                ],
            ),
        ],
    );

    let human = h.app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name": "Friends", "event_id": 99}))
        .await
        .json();
    let id = league["id"].as_i64().unwrap();
    let invite = format!(
        "{}/join/{}",
        h.base,
        league["invite_token"].as_str().unwrap()
    );
    let path = format!("/api/leagues/{id}/matches");
    poller::tick(&h.app.state).await;

    let mut sidecar = h.sidecar(&invite).await;
    SqliteFeatureStore::new(sidecar.audit.pool())
        .upsert_records(&[hltv_record(
            3001,
            ["MOUZ", "Vitality"],
            now - Duration::days(3),
            Some(now - Duration::days(3) + Duration::hours(2)),
            [
                vec![(11, "torzsi", 1.15, 78.0), (12, "xertioN", 1.35, 90.0)],
                vec![(21, "ZywOo", 1.50, 95.0)],
            ],
        )])
        .await
        .unwrap();

    let calls = Arc::new(CountingLlm(AtomicUsize::new(0)));
    let providers = Arc::new(Providers::from_runtimes(
        [("claude".to_string(), calls.clone() as Arc<dyn LlmRuntime>)],
        Duration::minutes(30),
        sidecar.ports.clock.clone(),
    ));
    let debate_cfg: DebateConfig =
        serde_json::from_value(json!({"bots": {"vrs": {"mode": "never"}}})).unwrap();
    sidecar.bots[0].policy = Policy::HybridAnchored;
    sidecar.bots[0].provider_chain = vec!["claude".into()];
    sidecar.ports.policy = Arc::new(debate::HybridAnchored);
    sidecar.ports.llm = debate::build(&debate_cfg, providers, &sidecar.audit).unwrap();

    // First tick at PreLock (T-24m): 1 LLM call for the winner decision; MVP picked deterministically.
    let t1 = start - Duration::minutes(24);
    assert_eq!(h.tick(&mut sidecar, t1).await.unwrap(), 1);
    assert_eq!(calls.0.load(Ordering::SeqCst), 1);

    // Lineup changes inside PreLock (now >30m after the initial `now` poller tick, so poll updates lineups).
    h.app.source.put_lineups(
        MatchId(42),
        vec![
            lineup(
                1,
                &[
                    (11, "torzsi"),
                    (16, "standin"),
                    (13, "Brollan"),
                    (14, "Jimpphat"),
                    (15, "siuhy"),
                ],
            ),
            lineup(
                2,
                &[
                    (21, "ZywOo"),
                    (22, "ropz"),
                    (23, "flameZ"),
                    (24, "mezii"),
                    (25, "apEX"),
                ],
            ),
        ],
    );
    let t2 = start - Duration::minutes(20);
    h.app.clock.set(t2);
    poller::tick(&h.app.state).await;

    // Next tick re-picks MVP to torzsi (11) with ZERO additional LLM calls!
    assert_eq!(h.tick(&mut sidecar, t2).await.unwrap(), 1);
    assert_eq!(calls.0.load(Ordering::SeqCst), 1);

    // Human reveals after Hard Lock.
    h.app.clock.set(start - Duration::minutes(15));
    let pick = bot_pick_on(&human.get(&path).await.json());
    assert_eq!(pick["mvp_player_id"], 11);
    assert_eq!(pick["mvp_nickname"], "torzsi");
    assert!(pick["rationale"]["mvp_form"].as_f64().is_some());
}
