mod support;
use chrono::Duration;
use kallbet::{
    domain::{MatchFormat, StageKind},
    poller,
    ports::Clock,
    testing::EventSnapshotBuilder,
};
use serde_json::{Value, json};
use support::Harness;

#[tokio::test]
async fn restart_reuses_draft_and_prelock_updates_after_human_reveal() {
    let h = Harness::new().await;
    let app = &h.app;
    let now = "2026-11-24T00:00:00Z".parse().unwrap();
    app.clock.set(now);
    let start = now + Duration::hours(4);
    app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", start)
            .build(now),
    );
    let human = app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name":"Friends","event_id":99}))
        .await
        .json();
    let id = league["id"].as_i64().unwrap();
    let invite = format!(
        "{}/join/{}",
        h.base,
        league["invite_token"].as_str().unwrap()
    );
    poller::tick(&app.state).await;
    let mut sidecar = h.sidecar(&invite).await;
    assert_eq!(sidecar.tick().await.unwrap(), 1);
    assert!(h.scripts.llm_calls.lock().unwrap().is_empty());
    drop(sidecar);
    let mut sidecar = h.sidecar(&invite).await;
    assert_eq!(sidecar.tick().await.unwrap(), 0);
    let path = format!("/api/leagues/{id}/matches");
    assert!(
        human
            .put(&format!("{path}/42/prediction"), &json!({"team_id":2}))
            .await
            .status
            .is_success()
    );
    app.clock.advance(Duration::minutes(5));
    let pick = |view: Value| {
        view["stages"][0]["groups"][0]["matches"][0]["predictions"]["revealed"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["is_bot"] == true)
            .unwrap()
            .clone()
    };
    let shown = pick(human.get(&path).await.json());
    assert_eq!(
        shown["score"],
        Value::Null,
        "hidden until Hard Lock (ADR-0006)"
    );
    let draft = support::with_stored_parts(app, id, 42, pick(human.get(&path).await.json())).await;
    assert_eq!(draft["team_id"], 1);
    assert_eq!(draft["score"], json!({"team_a": 2, "team_b": 0}));
    assert!(draft["rationale"]["p_score"].as_f64().unwrap() > 0.0);
    assert_eq!(draft["rationale"]["preliminary"], true);
    app.clock.set(start - Duration::minutes(22));
    assert_eq!(sidecar.tick().await.unwrap(), 1);
    assert_eq!(sidecar.tick().await.unwrap(), 0);
    let cutoff = app.clock.now();
    *h.scripts.market.lock().unwrap() =
        Some(kallbet_ai::AsOf::new(0.6, cutoff, cutoff + Duration::minutes(1)).unwrap());
    assert!(
        sidecar
            .tick()
            .await
            .unwrap_err()
            .is::<kallbet_ai::TemporalLeakError>()
    );
    assert!(h.scripts.llm_calls.lock().unwrap().is_empty());
    let final_pick =
        support::with_stored_parts(app, id, 42, pick(human.get(&path).await.json())).await;
    assert_eq!(final_pick["rationale"]["preliminary"], false);
    assert_eq!(final_pick["score"], json!({"team_a": 2, "team_b": 0}));
    assert!(final_pick["rationale"]["p_score"].as_f64().unwrap() > 0.0);
    assert!(final_pick["rationale"]["p_win"].as_f64().unwrap() > 0.5);
    assert_eq!(sidecar.audit.submissions().await.unwrap().len(), 2);
    assert_eq!(app.clock.now(), start - Duration::minutes(22));
}

#[tokio::test]
async fn bo1_prediction_has_no_score_or_score_probability() {
    let h = Harness::new().await;
    let now = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(now);
    h.app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .format(MatchFormat::Bo1)
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", now + Duration::hours(4))
            .build(now),
    );
    let human = h.app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name":"Friends","event_id":99}))
        .await
        .json();
    let invite = format!(
        "{}/join/{}",
        h.base,
        league["invite_token"].as_str().unwrap()
    );
    poller::tick(&h.app.state).await;
    let mut sidecar = h.sidecar(&invite).await;
    assert_eq!(sidecar.tick().await.unwrap(), 1);
    assert!(h.scripts.llm_calls.lock().unwrap().is_empty());
    let bot = h.app.bot("vrs", "Baseline").await;
    let view: Value = bot
        .get(&format!("/api/leagues/{}/matches", league["id"]))
        .await
        .json();
    let card = &view["stages"][0]["groups"][0]["matches"][0];
    assert!(card["my_score"].is_null());
    human
        .put(
            &format!("/api/leagues/{}/matches/42/prediction", league["id"]),
            &json!({"team_id": 2}),
        )
        .await;
    h.app.clock.advance(Duration::minutes(5));
    let view: Value = human
        .get(&format!("/api/leagues/{}/matches", league["id"]))
        .await
        .json();
    let picks = view["stages"][0]["groups"][0]["matches"][0]["predictions"]["revealed"]
        .as_array()
        .unwrap();
    let pick = picks.iter().find(|p| p["is_bot"] == true).unwrap().clone();
    let league_id = league["id"].as_i64().unwrap();
    let pick = support::with_stored_parts(&h.app, league_id, 42, pick).await;
    assert!(pick["score"].is_null());
    assert!(pick["rationale"]["p_score"].is_null());
}
