//! Seam 1: the Exact Score part of a Prediction (spec #77, ticket #79).
//!
//! After picking the winner of a Bo3 or Bo5 Match a Member may add the series
//! map score in that team's favour. It is replaced with the Prediction, does
//! not hold up the early Reveal, stays open and hidden until the Hard Lock
//! (ADR-0006; see tests/api_parts_until_hard_lock.rs), and once the Match is
//! decided earns one more Point when right.

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use kallbet::domain::{
    DataSourceKind, EventId, MatchFormat, MatchId, MatchStatus, StageKind, TeamId,
};
use kallbet::poller;
use kallbet::ports::{Clock, SourceError};
use kallbet::sources::fallback::{FallbackSettings, FallbackSource};
use kallbet::testing::{
    EventSnapshotBuilder, ExternalFake, ScriptedSource, TestApp, TestClient, TestResponse,
};
use serde_json::{Value, json};

const EVENT: i64 = 7148;
/// Bo3, Swiss Stage 1.
const NAVI_FAZE: i64 = 101;
/// Bo1, Swiss Stage 1.
const VITALITY_G2: i64 = 102;
/// Bo5, a Playoffs semifinal (Stage 2).
const SEMI: i64 = 201;
// Teams are numbered in order of appearance.
const NAVI: i64 = 1;
const FAZE: i64 = 2;
const VITALITY: i64 = 3;

struct Setup {
    app: TestApp,
    alice: TestClient,
    bob: TestClient,
    /// The Bot User "Oracle", a Member.
    oracle: TestClient,
    league: i64,
    token: String,
    /// Scheduled Start of NAVI vs FaZe.
    start: DateTime<Utc>,
}

/// A League of alice (creator), bob and the Bot User Oracle. NAVI vs FaZe
/// (Bo3) four hours from now, Vitality vs G2 (Bo1) a day later, and a Bo5
/// Playoffs semifinal NAVI vs FaZe two days later; polled.
async fn setup() -> Setup {
    let app = TestApp::new().await;
    let now = app.clock.now();
    let start = now + Duration::hours(4);
    app.source.put_event(
        EventSnapshotBuilder::new(EVENT, "Test Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(NAVI_FAZE, (1, 0, 0), "NAVI", "FaZe", start)
            .format(MatchFormat::Bo1)
            .swiss_match(
                VITALITY_G2,
                (1, 0, 0),
                "Vitality",
                "G2",
                start + Duration::days(1),
            )
            .stage(StageKind::Playoffs, "Playoffs")
            .format(MatchFormat::Bo5)
            .playoff_match(SEMI, (1, 0), "NAVI", "FaZe", start + Duration::days(2))
            .build(now),
    );
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let oracle = app.bot("oracle", "Oracle").await;
    let (league, token) = create_league(&alice, "Friends").await;
    join(&bob, &token).await;
    join(&oracle, &token).await;
    poller::tick(&app.state).await;
    Setup {
        app,
        alice,
        bob,
        oracle,
        league,
        token,
        start,
    }
}

async fn create_league(client: &TestClient, name: &str) -> (i64, String) {
    let res = client
        .post("/api/leagues", &json!({ "event_id": EVENT, "name": name }))
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let league = res.json();
    (
        league["id"].as_i64().unwrap(),
        league["invite_token"].as_str().unwrap().to_string(),
    )
}

async fn join(client: &TestClient, token: &str) {
    let res = client
        .post_empty(&format!("/api/invites/{token}/join"))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
}

async fn put_prediction(client: &TestClient, league: i64, game: i64, body: &Value) -> TestResponse {
    client
        .put(
            &format!("/api/leagues/{league}/matches/{game}/prediction"),
            body,
        )
        .await
}

async fn matches_text(client: &TestClient, league: i64) -> String {
    let res = client.get(&format!("/api/leagues/{league}/matches")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    res.text()
}

async fn card_in(client: &TestClient, league: i64, game: i64) -> Option<Value> {
    let view: Value = serde_json::from_str(&matches_text(client, league).await).unwrap();
    view["stages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["groups"].as_array().unwrap())
        .flat_map(|g| g["matches"].as_array().unwrap())
        .find(|m| m["id"] == game)
        .cloned()
}

/// The revealed Prediction of the Member with this Nickname, if shown.
fn pick_of<'a>(card: &'a Value, nickname: &str) -> Option<&'a Value> {
    card["predictions"]["revealed"]
        .as_array()?
        .iter()
        .find(|p| p["nickname"] == nickname)
}

fn score(a: u8, b: u8) -> Value {
    json!({ "team_a": a, "team_b": b })
}

impl Setup {
    async fn try_predict(&self, client: &TestClient, game: i64, body: Value) -> TestResponse {
        put_prediction(client, self.league, game, &body).await
    }

    async fn predict(&self, client: &TestClient, game: i64, body: Value) -> Value {
        let res = self.try_predict(client, game, body).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()
    }

    async fn card(&self, client: &TestClient, game: i64) -> Value {
        card_in(client, self.league, game).await.unwrap()
    }

    fn minutes_before_start(&self, minutes: i64) {
        self.app.clock.set(self.start - Duration::minutes(minutes));
    }

    async fn leaderboard_row(&self, client: &TestClient, nickname: &str) -> Value {
        let res = client
            .get(&format!("/api/leagues/{}/leaderboard", self.league))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["nickname"] == nickname)
            .unwrap()
            .clone()
    }

    async fn override_result(&self, game: i64, body: Value) -> TestResponse {
        let mut body = body;
        body["field"] = json!("result");
        self.alice
            .post(
                &format!("/api/leagues/{}/matches/{game}/overrides", self.league),
                &body,
            )
            .await
    }

    /// The Data Source reports the Match Finished with `winner` and no map
    /// score; polled.
    async fn finish_without_score(&self, game: i64, winner: i64) {
        self.app
            .source
            .update_match(EventId(EVENT), MatchId(game), |m| {
                m.status = MatchStatus::Finished;
                m.winner = Some(TeamId(winner));
                m.score = None;
            });
        poller::tick(&self.app.state).await;
    }
}

// --- Making, changing and clearing ---------------------------------------------

#[tokio::test]
async fn a_member_sets_changes_and_clears_an_exact_score_until_lock() {
    let s = setup().await;
    let saved = s
        .predict(
            &s.alice,
            NAVI_FAZE,
            json!({ "team_id": NAVI, "score": score(2, 1) }),
        )
        .await;
    assert_eq!(saved["score"], score(2, 1), "{saved}");
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], score(2, 1));

    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], score(2, 0));

    // The Prediction is replaced as a whole: no score clears it.
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], Value::Null);
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": null }),
    )
    .await;
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], Value::Null);

    // Changing the winner without a score clears it; with one, sets it for
    // the new winner.
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        (card["my_prediction"].clone(), card["my_score"].clone()),
        (json!(FAZE), Value::Null)
    );
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": FAZE, "score": score(1, 2) }),
    )
    .await;
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], score(1, 2));

    // A Bo5 offers 3-0, 3-1 and 3-2.
    s.predict(
        &s.alice,
        SEMI,
        json!({ "team_id": FAZE, "score": score(2, 3) }),
    )
    .await;
    assert_eq!(s.card(&s.alice, SEMI).await["my_score"], score(2, 3));

    // At Lock the score is as final as the pick.
    s.minutes_before_start(15);
    let res = s
        .try_predict(
            &s.alice,
            NAVI_FAZE,
            json!({ "team_id": FAZE, "score": score(0, 2) }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.error_code(), "match_locked");
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], score(1, 2));
}

#[tokio::test]
async fn a_bot_user_changes_its_exact_score_until_hard_lock() {
    let s = setup().await;
    s.predict(
        &s.oracle,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    // The humans Reveal early.
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    s.predict(&s.bob, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    s.app.clock.advance(Duration::minutes(5));
    // alice may no longer change her winner pick (her score she may, until
    // Hard Lock: ADR-0006, tests/api_parts_until_hard_lock.rs).
    let res = s
        .try_predict(
            &s.alice,
            NAVI_FAZE,
            json!({ "team_id": FAZE, "score": score(0, 2) }),
        )
        .await;
    assert_eq!(res.error_code(), "match_locked");

    s.minutes_before_start(16);
    s.predict(
        &s.oracle,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    assert_eq!(s.card(&s.oracle, NAVI_FAZE).await["my_score"], score(2, 0));
    // The humans see the Bot User's score only from Hard Lock on.
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "Oracle").unwrap()["score"],
        Value::Null,
        "{card}"
    );

    s.minutes_before_start(15);
    let res = s
        .try_predict(
            &s.oracle,
            NAVI_FAZE,
            json!({ "team_id": NAVI, "score": score(2, 1) }),
        )
        .await;
    assert_eq!(res.error_code(), "match_locked");
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(pick_of(&card, "Oracle").unwrap()["score"], score(2, 0));
}

// --- Validation ------------------------------------------------------------------

#[tokio::test]
async fn bo1_impossible_contradictory_and_malformed_scores_are_refused() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    for client in [&s.alice, &s.oracle] {
        let res = s
            .try_predict(
                client,
                VITALITY_G2,
                json!({ "team_id": VITALITY, "score": score(1, 0) }),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(res.error_code(), "score_not_available");

        for bad in [
            score(0, 2), // FaZe's favour, NAVI picked
            score(1, 2),
            score(3, 0), // impossible in a Bo3
            score(2, 2),
            score(1, 0),
            score(0, 0),
            json!("2-1"),
            json!({ "team_a": -1, "team_b": 2 }),
            json!({ "team_a": 2 }),
            json!({ "team_a": 2, "team_b": 1, "mvp": 7 }),
            json!([2, 1]),
        ] {
            let res = s
                .try_predict(client, NAVI_FAZE, json!({ "team_id": NAVI, "score": bad }))
                .await;
            assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
            assert_eq!(res.error_code(), "score_invalid", "{bad}");
        }
        // Bo3 scores in a Bo5.
        let res = s
            .try_predict(
                client,
                SEMI,
                json!({ "team_id": NAVI, "score": score(2, 1) }),
            )
            .await;
        assert_eq!(res.error_code(), "score_invalid");
    }
    // A refused write changes nothing.
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_score"], score(2, 1));
    // A Bo1 Prediction without a score is fine, and has no score part.
    s.predict(&s.alice, VITALITY_G2, json!({ "team_id": VITALITY }))
        .await;
    let card = s.card(&s.alice, VITALITY_G2).await;
    assert_eq!(card["my_score_result"], Value::Null, "{card}");
}

// --- Reveal and non-leakage ------------------------------------------------------

#[tokio::test]
async fn the_early_reveal_does_not_wait_for_exact_scores() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.predict(&s.bob, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    s.app.clock.advance(Duration::minutes(5));

    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert!(card["lock"]["locked"].as_bool().unwrap(), "{card}");
    // ADR-0006: alice's score stays hidden from bob until Hard Lock.
    assert_eq!(pick_of(&card, "alice").unwrap()["score"], Value::Null);
    assert_eq!(pick_of(&card, "alice").unwrap()["parts_hidden"], true);
    assert_eq!(pick_of(&card, "bob").unwrap()["score"], Value::Null);
    s.minutes_before_start(15);
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "alice").unwrap()["score"],
        score(2, 1),
        "{card}"
    );
    assert_eq!(pick_of(&card, "alice").unwrap()["score_result"], "pending");
}

#[tokio::test]
async fn exact_scores_stay_hidden_until_reveal_and_from_a_bot_user_until_hard_lock() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    // Nothing but alice's own card carries her score.
    for client in [&s.bob, &s.oracle] {
        let body = matches_text(client, s.league).await;
        assert!(
            !body.contains("\"score\":{"),
            "leaked before Reveal: {body}"
        );
    }
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": FAZE, "score": score(0, 2) }),
    )
    .await;
    s.app.clock.advance(Duration::minutes(5));
    // Until Hard Lock nobody sees another Member's score (ADR-0006): bob
    // only his own, the Bot User none.
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(pick_of(&card, "alice").unwrap()["score"], Value::Null);
    assert_eq!(pick_of(&card, "bob").unwrap()["score"], score(0, 2));
    for minutes in [60, 16] {
        s.minutes_before_start(minutes);
        let body = matches_text(&s.oracle, s.league).await;
        assert!(
            !body.contains("\"score\":{"),
            "leaked to a Bot User: {body}"
        );
    }
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(pick_of(&card, "bob").unwrap()["score"], Value::Null);
    s.minutes_before_start(15);
    let card = s.card(&s.oracle, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "bob").unwrap()["score"],
        score(0, 2),
        "{card}"
    );
}

// --- Verdicts and Points ------------------------------------------------------------

#[tokio::test]
async fn each_verdict_shows_on_the_match_card() {
    let s = setup().await;
    let carol = s.app.user("carol").await;
    let dave = s.app.user("dave").await;
    join(&carol, &s.token).await;
    join(&dave, &s.token).await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    s.predict(
        &carol,
        NAVI_FAZE,
        json!({ "team_id": FAZE, "score": score(0, 2) }),
    )
    .await;
    s.predict(&dave, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_score_result"], "pending", "{card}");

    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    s.app.clock.advance(Duration::hours(4));
    poller::tick(&s.app.state).await;

    for (client, winner, part, points) in [
        (&s.alice, "correct", "correct", 2),
        (&s.bob, "correct", "wrong", 1),
        (&carol, "wrong", "wrong", 0),
        (&dave, "correct", "missing", 1),
        (&s.oracle, "missing", "missing", 0),
    ] {
        let card = s.card(client, NAVI_FAZE).await;
        assert_eq!(card["my_result"], winner, "{card}");
        assert_eq!(card["my_score_result"], part, "{card}");
        assert_eq!(card["my_points"], points, "{card}");
    }
    // Everyone's per-part result, next to their pick.
    let card = s.card(&s.bob, NAVI_FAZE).await;
    for (nickname, part) in [
        ("alice", "correct"),
        ("bob", "wrong"),
        ("carol", "wrong"),
        ("dave", "missing"),
    ] {
        assert_eq!(
            pick_of(&card, nickname).unwrap()["score_result"],
            part,
            "{nickname}: {card}"
        );
    }
}

#[tokio::test]
async fn a_void_match_makes_the_exact_score_void() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.app.source.cancel(EventId(EVENT), MatchId(NAVI_FAZE));
    s.app.clock.advance(Duration::minutes(5));
    poller::tick(&s.app.state).await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        (card["my_result"].clone(), card["my_score_result"].clone()),
        (json!("void"), json!("void"))
    );
    assert_eq!(card["my_points"], 0);
}

#[tokio::test]
async fn without_a_map_score_the_exact_score_is_pending_then_void_after_24_hours() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    s.app.clock.set(s.start + Duration::hours(2));
    s.finish_without_score(NAVI_FAZE, NAVI).await;

    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_result"], "correct", "{card}");
    assert_eq!(card["my_score_result"], "pending");
    assert_eq!(card["my_points"], 1);
    s.app.clock.advance(Duration::hours(23));
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_score_result"],
        "pending"
    );
    s.app.clock.advance(Duration::hours(1));
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_score_result"], "void", "{card}");
    assert_eq!(card["my_points"], 1);
    assert_eq!(pick_of(&card, "bob").unwrap()["score_result"], "void");
}

#[tokio::test]
async fn a_map_score_arriving_within_24_hours_decides_the_exact_score() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.app.clock.set(s.start + Duration::hours(2));
    s.finish_without_score(NAVI_FAZE, NAVI).await;
    s.app.clock.advance(Duration::hours(20));
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    poller::tick(&s.app.state).await;
    s.app.clock.advance(Duration::hours(10));
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_score_result"], "correct", "{card}");
    assert_eq!(card["my_points"], 2);
}

#[tokio::test]
async fn the_bonus_point_is_not_multiplied_by_the_stage_and_counts_in_playoff_points() {
    let s = setup().await;
    let res = s
        .alice
        .put(
            &format!("/api/leagues/{}/stage-points", s.league),
            &json!([{ "stage": 2, "points": 3 }]),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    s.predict(
        &s.alice,
        SEMI,
        json!({ "team_id": NAVI, "score": score(3, 1) }),
    )
    .await;
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.predict(&s.bob, SEMI, json!({ "team_id": NAVI })).await;

    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    s.app
        .source
        .finish(EventId(EVENT), MatchId(SEMI), "NAVI", (3, 1));
    s.app.clock.set(s.start + Duration::days(3));
    poller::tick(&s.app.state).await;

    // ADR-0007: the Stage's Points multiply the winner pick only.
    assert_eq!(s.card(&s.alice, SEMI).await["my_points"], 4);
    let alice = s.leaderboard_row(&s.alice, "alice").await;
    // Swiss: 1 (winner); Playoffs: 1 x 3 + 1.
    assert_eq!(alice["points"], 5, "{alice}");
    assert_eq!(alice["playoff_points"], 4);
    assert_eq!(alice["exact_scores"], 1);
    assert_eq!(alice["percent_correct"], 100, "winner picks only");
    let bob = s.leaderboard_row(&s.alice, "bob").await;
    // Swiss: 1 + 1; Playoffs: 1 x 3.
    assert_eq!(bob["points"], 5, "{bob}");
    assert_eq!(bob["playoff_points"], 3);
    assert_eq!(bob["exact_scores"], 1);
    assert_eq!(
        s.leaderboard_row(&s.alice, "Oracle").await["exact_scores"],
        0
    );
}

// --- Overrides ----------------------------------------------------------------------

#[tokio::test]
async fn a_result_override_sets_the_map_score_until_it_is_removed() {
    let s = setup().await;
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.app.clock.set(s.start + Duration::hours(2));
    s.finish_without_score(NAVI_FAZE, NAVI).await;
    assert_eq!(
        s.card(&s.bob, NAVI_FAZE).await["my_score_result"],
        "pending"
    );

    let res = s
        .override_result(NAVI_FAZE, json!({ "winner": NAVI, "score": score(2, 1) }))
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(res.json()["score"], score(2, 1));
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(card["score"], score(2, 1), "{card}");
    assert_eq!(card["my_score_result"], "correct");
    assert_eq!(card["my_points"], 2);

    // The history keeps the score set, and who set it.
    let history = s
        .bob
        .get(&format!("/api/leagues/{}/overrides", s.league))
        .await
        .json();
    let entry = &history["entries"][0];
    assert_eq!(
        (entry["field"].clone(), entry["score"].clone()),
        (json!("result"), score(2, 1))
    );
    assert_eq!(entry["author"]["nickname"], "alice");

    // A later Override replaces it.
    s.override_result(NAVI_FAZE, json!({ "winner": NAVI, "score": score(2, 0) }))
        .await;
    assert_eq!(s.card(&s.bob, NAVI_FAZE).await["my_score_result"], "wrong");

    // Removing it brings the Data Source's result back: no score yet.
    let res = s
        .alice
        .delete(&format!(
            "/api/leagues/{}/matches/{NAVI_FAZE}/overrides/result",
            s.league
        ))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(card["score"], Value::Null, "{card}");
    assert_eq!(card["my_score_result"], "pending");
}

/// Spec #77, ticket #80: the score of a `result` Override decides the Exact
/// Scores and the Leaderboard of its own League only, and removing it brings
/// the Data Source's score back.
#[tokio::test]
async fn a_result_override_score_applies_in_its_league_only_and_its_removal_restores_the_source() {
    let s = setup().await;
    // A second League on the same Event, where bob makes the same Prediction.
    let (other, token) = create_league(&s.bob, "Rivals").await;
    join(&s.alice, &token).await;
    for league in [s.league, other] {
        let body = json!({ "team_id": NAVI, "score": score(2, 1) });
        let res = put_prediction(&s.bob, league, NAVI_FAZE, &body).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    }
    // The Data Source says NAVI won 2-0: bob's 2-1 is wrong.
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 0));
    s.app.clock.set(s.start + Duration::hours(2));
    poller::tick(&s.app.state).await;
    let bob = &s.bob;
    let bob_in = |league: i64| async move {
        let card = card_in(bob, league, NAVI_FAZE).await.unwrap();
        let res = bob.get(&format!("/api/leagues/{league}/leaderboard")).await;
        let row = res.json()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["nickname"] == "bob")
            .unwrap()
            .clone();
        (
            card["score"].clone(),
            card["my_score_result"].clone(),
            row["points"].clone(),
            row["exact_scores"].clone(),
        )
    };
    let source = (score(2, 0), json!("wrong"), json!(1), json!(0));
    assert_eq!(bob_in(s.league).await, source);

    // alice's League says it was 2-1.
    let res = s
        .override_result(NAVI_FAZE, json!({ "winner": NAVI, "score": score(2, 1) }))
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(
        bob_in(s.league).await,
        (score(2, 1), json!("correct"), json!(2), json!(1))
    );
    // The other League keeps the Data Source's score.
    assert_eq!(bob_in(other).await, source);

    // Removed: back to the Data Source's score.
    let res = s
        .alice
        .delete(&format!(
            "/api/leagues/{}/matches/{NAVI_FAZE}/overrides/result",
            s.league
        ))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(bob_in(s.league).await, source);
}

#[tokio::test]
async fn a_void_result_override_has_no_score() {
    let s = setup().await;
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    s.app.clock.set(s.start + Duration::hours(2));
    poller::tick(&s.app.state).await;
    let res = s.override_result(NAVI_FAZE, json!({ "void": true })).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let entry = res.json();
    assert_eq!(
        (entry["void"].clone(), entry["score"].clone()),
        (json!(true), Value::Null)
    );
    let card = s.card(&s.bob, NAVI_FAZE).await;
    // The Data Source's score no longer applies: the Match counts for nothing.
    assert_eq!(card["score"], Value::Null, "{card}");
    assert_eq!(card["my_score_result"], "void");
    assert_eq!(card["my_points"], 0);
}

#[tokio::test]
async fn a_result_override_with_an_impossible_or_contradicting_score_is_refused() {
    let s = setup().await;
    for (game, body) in [
        (NAVI_FAZE, json!({ "winner": NAVI, "score": score(1, 2) })),
        (NAVI_FAZE, json!({ "winner": NAVI, "score": score(3, 0) })),
        (NAVI_FAZE, json!({ "winner": NAVI, "score": score(2, 2) })),
        (NAVI_FAZE, json!({ "void": true, "score": score(2, 0) })),
        (NAVI_FAZE, json!({ "winner": NAVI, "score": "2-0" })),
        (
            VITALITY_G2,
            json!({ "winner": VITALITY, "score": score(1, 0) }),
        ),
        (SEMI, json!({ "winner": FAZE, "score": score(3, 2) })),
    ] {
        let res = s.override_result(game, body.clone()).await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "override_invalid", "{body}");
    }
    let history = s
        .alice
        .get(&format!("/api/leagues/{}/overrides", s.league))
        .await
        .json();
    assert_eq!(history["entries"], json!([]));
}

#[tokio::test]
async fn a_result_override_without_a_score_keeps_an_agreeing_source_score() {
    let s = setup().await;
    s.predict(
        &s.bob,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    s.app.clock.set(s.start + Duration::hours(2));
    poller::tick(&s.app.state).await;
    s.override_result(NAVI_FAZE, json!({ "winner": NAVI }))
        .await;
    assert_eq!(
        s.card(&s.bob, NAVI_FAZE).await["my_score_result"],
        "correct"
    );
    // Overturned: the source's score no longer applies, and nobody's
    // score can be right with the winner wrong.
    s.override_result(NAVI_FAZE, json!({ "winner": FAZE }))
        .await;
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(
        (card["my_result"].clone(), card["my_score_result"].clone()),
        (json!("wrong"), json!("wrong"))
    );
}

// --- Archive, deletion, re-keying ---------------------------------------------------

#[tokio::test]
async fn an_archived_league_keeps_its_exact_scores_read_only() {
    let app = TestApp::new().await;
    let now = app.clock.now();
    app.source.put_event(
        EventSnapshotBuilder::new(EVENT, "Test Major")
            .stage(StageKind::Playoffs, "Playoffs")
            .playoff_match(301, (0, 0), "NAVI", "FaZe", now + Duration::hours(2))
            .build(now),
    );
    let alice = app.user("alice").await;
    let (league, _) = create_league(&alice, "Friends").await;
    poller::tick(&app.state).await;
    let res = put_prediction(
        &alice,
        league,
        301,
        &json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    app.source
        .finish(EventId(EVENT), MatchId(301), "NAVI", (2, 1));
    app.clock.advance(Duration::hours(5));
    poller::tick(&app.state).await;

    let res = put_prediction(
        &alice,
        league,
        301,
        &json!({ "team_id": NAVI, "score": score(2, 0) }),
    )
    .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "league_archived");
    let card = card_in(&alice, league, 301).await.unwrap();
    assert_eq!(card["my_score"], score(2, 1), "{card}");
    assert_eq!(card["my_score_result"], "correct");
}

#[tokio::test]
async fn deleting_a_league_deletes_its_exact_scores() {
    let s = setup().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    let res = s
        .alice
        .post(
            &format!("/api/leagues/{}/delete", s.league),
            &json!({ "confirm_name": "Friends" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
    let (league, _) = create_league(&s.alice, "Friends again").await;
    let card = card_in(&s.alice, league, NAVI_FAZE).await.unwrap();
    assert_eq!(card["my_prediction"], Value::Null);
    assert_eq!(card["my_score"], Value::Null);
}

#[tokio::test]
async fn an_exact_score_on_a_local_match_follows_it_when_hltv_adopts_it() {
    // HLTV, then a PandaScore fallback that knows a Match HLTV does not.
    let hltv = Arc::new(ScriptedSource::new());
    let panda = Arc::new(ScriptedSource::of(DataSourceKind::PandaScore));
    let liquipedia = Arc::new(ScriptedSource::of(DataSourceKind::Liquipedia));
    liquipedia.fail_with(SourceError::NotConfigured);
    let (h, p, l) = (hltv.clone(), panda.clone(), liquipedia.clone());
    let app = TestApp::builder()
        .source_with(move |db, clock| {
            Arc::new(
                FallbackSource::new(db, clock, FallbackSettings::default())
                    .with_primary(h)
                    .with_fallback(Arc::new(ExternalFake::new(p)))
                    .with_fallback(Arc::new(ExternalFake::new(l))),
            )
        })
        .build()
        .await;
    let now = app.clock.now();
    let hltv_major = || {
        EventSnapshotBuilder::new(EVENT, "Test Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(101, (1, 0, 0), "NAVI", "FaZe", now + Duration::hours(2))
            .swiss_match(102, (1, 0, 0), "Vitality", "G2", now + Duration::hours(3))
    };
    let panda_major = || {
        EventSnapshotBuilder::new(555, "Test Major 2026")
            .stage(StageKind::Swiss, "Swiss Stage")
            .swiss_match(
                9101,
                (1, 0, 0),
                "FaZe Clan",
                "Natus Vincere",
                now + Duration::minutes(150),
            )
            .swiss_match(
                9102,
                (1, 0, 0),
                "Team Vitality",
                "G2 Esports",
                now + Duration::minutes(210),
            )
    };
    hltv.put_event(hltv_major().build(now));
    panda.put_event(panda_major().build(now));
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let (league, token) = create_league(&alice, "Friends").await;
    join(&bob, &token).await;
    poller::tick(&app.state).await;

    // HLTV goes down; only PandaScore knows round 2: NAVI vs Vitality.
    hltv.fail_with(SourceError::Unavailable("cloudflare".into()));
    panda.put_event(
        panda_major()
            .swiss_match(
                9201,
                (2, 1, 0),
                "Natus Vincere",
                "Team Vitality",
                now + Duration::hours(26),
            )
            .build(now),
    );
    app.clock.advance(Duration::minutes(5));
    poller::tick(&app.state).await;
    let view: Value = serde_json::from_str(&matches_text(&alice, league).await).unwrap();
    let local = view["stages"][0]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["matches"].as_array().unwrap())
        .find(|m| m["id"].as_i64().unwrap() < 0)
        .expect("a local Match")["id"]
        .as_i64()
        .unwrap();
    // NAVI is team A of the local Match.
    let res = put_prediction(
        &alice,
        league,
        local,
        &json!({ "team_id": NAVI, "score": score(2, 1) }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    // HLTV comes back and lists round 2 as Match 201, Vitality first.
    hltv.recover();
    hltv.update_event(EventId(EVENT), |snapshot| {
        let round2 = hltv_major()
            .swiss_match(
                201,
                (2, 1, 0),
                "Vitality",
                "NAVI",
                now + Duration::hours(25),
            )
            .build(now);
        snapshot.matches = round2.matches;
        snapshot.teams = round2.teams;
    });
    app.clock.advance(Duration::minutes(5));
    poller::tick(&app.state).await;

    assert!(card_in(&alice, league, local).await.is_none(), "re-keyed");
    let card = card_in(&alice, league, 201).await.expect("Match 201");
    assert_eq!(card["my_prediction"], NAVI, "{card}");
    // Still NAVI's 2-1, now on side B.
    assert_eq!(card["my_score"], score(1, 2), "{card}");
}
