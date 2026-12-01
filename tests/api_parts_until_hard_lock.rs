//! Seam 1: the optional parts of a Prediction (Exact Score, MVP Pick) stay
//! open until the Match's Hard Lock, and hidden until then (ADR-0006,
//! operator decision of 2026-12-01).
//!
//! The winner pick keeps its Lock: an early Reveal (or the end of the final
//! edit window) Locks it for the humans. After that, and until the Hard Lock,
//! a human Member with a winner pick may still set, change or clear the
//! parts by sending the same winner pick. Other Members' parts are hidden
//! from every viewer until the Hard Lock, even after the early Reveal.

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use kallbet::domain::{EventId, MatchId, StageKind, TeamId};
use kallbet::poller;
use kallbet::ports::{Clock, Lineup, LineupPlayer};
use kallbet::testing::{EventSnapshotBuilder, TestApp, TestClient, TestResponse};
use serde_json::{Value, json};

const EVENT: i64 = 7148;
/// Bo3, Swiss Stage 1.
const NAVI_FAZE: i64 = 101;
const NAVI: i64 = 1;
const FAZE: i64 = 2;
/// NAVI's players are 10..=14, FaZe's 20..=24.
const NAVI_PLAYER: i64 = 10;
const FAZE_PLAYER: i64 = 20;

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

fn lineup(team: i64, first: i64) -> Lineup {
    Lineup {
        team_id: TeamId(team),
        players: (first..first + 5)
            .map(|id| LineupPlayer {
                id,
                nickname: format!("Player {id}"),
            })
            .collect(),
    }
}

fn score(a: u8, b: u8) -> Value {
    json!({ "team_a": a, "team_b": b })
}

/// A League of alice (creator), bob and the Bot User Oracle. NAVI vs FaZe
/// (Bo3) four hours from now, with its lineups announced.
async fn setup() -> Setup {
    let app = TestApp::new().await;
    let now = app.clock.now();
    let start = now + Duration::hours(4);
    app.source.put_event(
        EventSnapshotBuilder::new(EVENT, "Test Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(NAVI_FAZE, (1, 0, 0), "NAVI", "FaZe", start)
            .build(now),
    );
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let oracle = app.bot("oracle", "Oracle").await;
    let res = alice
        .post(
            "/api/leagues",
            &json!({ "event_id": EVENT, "name": "Friends" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let league = res.json()["id"].as_i64().unwrap();
    let token = res.json()["invite_token"].as_str().unwrap().to_string();
    for client in [&bob, &oracle] {
        let res = client
            .post_empty(&format!("/api/invites/{token}/join"))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    }
    poller::tick(&app.state).await;
    app.source.put_lineups(
        MatchId(NAVI_FAZE),
        vec![lineup(NAVI, NAVI_PLAYER), lineup(FAZE, FAZE_PLAYER)],
    );
    app.clock.advance(Duration::minutes(30));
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

impl Setup {
    async fn try_predict(&self, client: &TestClient, body: Value) -> TestResponse {
        client
            .put(
                &format!(
                    "/api/leagues/{}/matches/{NAVI_FAZE}/prediction",
                    self.league
                ),
                &body,
            )
            .await
    }

    async fn predict(&self, client: &TestClient, body: Value) -> Value {
        let res = self.try_predict(client, body).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()
    }

    async fn refused(&self, client: &TestClient, body: Value) {
        let res = self.try_predict(client, body).await;
        assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
        assert_eq!(res.error_code(), "match_locked");
    }

    async fn matches_text(&self, client: &TestClient) -> String {
        let res = client
            .get(&format!("/api/leagues/{}/matches", self.league))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.text()
    }

    async fn card(&self, client: &TestClient) -> Value {
        let view: Value = serde_json::from_str(&self.matches_text(client).await).unwrap();
        view["stages"][0]["groups"][0]["matches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == NAVI_FAZE)
            .unwrap()
            .clone()
    }

    fn minutes_before_start(&self, minutes: i64) {
        self.app.clock.set(self.start - Duration::minutes(minutes));
    }

    /// alice picks NAVI, bob FaZe (both without parts unless given), and the
    /// final edit window runs out: the humans' early Reveal Locks the Match.
    async fn early_reveal(&self, alice: Value, bob: Value) {
        self.predict(&self.alice, alice).await;
        self.predict(&self.bob, bob).await;
        self.app.clock.advance(Duration::minutes(5));
        let card = self.card(&self.alice).await;
        assert_eq!(card["lock"]["locked"], true, "{card}");
        assert!(!card["predictions"]["revealed"].is_null(), "{card}");
    }
}

/// The revealed Prediction of the Member with this Nickname, if shown.
fn pick_of<'a>(card: &'a Value, nickname: &str) -> Option<&'a Value> {
    card["predictions"]["revealed"]
        .as_array()?
        .iter()
        .find(|p| p["nickname"] == nickname)
}

// --- Writing after the humans' Lock ---------------------------------------------------

#[tokio::test]
async fn after_the_early_reveal_a_member_sets_and_changes_score_and_mvp_with_the_same_winner() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    let lock = s.card(&s.alice).await["lock"].clone();
    assert_eq!(lock["can_predict"], false, "{lock}");
    assert_eq!(lock["can_edit_parts"], true, "{lock}");
    let hard_lock =
        (s.start - Duration::minutes(15)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    assert_eq!(lock["hard_locks_at"], hard_lock.as_str(), "{lock}");

    // Add both parts with the same winner.
    let saved = s
        .predict(
            &s.alice,
            json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER + 2 }),
        )
        .await;
    assert_eq!(saved["team_id"], NAVI, "{saved}");
    assert_eq!(saved["score"], score(2, 1));
    assert_eq!(saved["mvp_player_id"], NAVI_PLAYER + 2);
    let card = s.card(&s.alice).await;
    assert_eq!(card["my_prediction"], NAVI);
    assert_eq!(card["my_score"], score(2, 1));
    assert_eq!(card["my_mvp_player_id"], NAVI_PLAYER + 2);

    // Change both (an MVP from the other team is fine), then clear the score.
    s.predict(
        &s.alice,
        json!({ "team_id": NAVI, "score": score(2, 0), "mvp_player_id": FAZE_PLAYER }),
    )
    .await;
    let card = s.card(&s.alice).await;
    assert_eq!(card["my_score"], score(2, 0));
    assert_eq!(card["my_mvp_player_id"], FAZE_PLAYER);
    s.predict(
        &s.alice,
        json!({ "team_id": NAVI, "mvp_player_id": FAZE_PLAYER }),
    )
    .await;
    assert_eq!(s.card(&s.alice).await["my_score"], Value::Null);

    // The usual validation applies.
    let res = s
        .try_predict(&s.alice, json!({ "team_id": NAVI, "score": score(1, 2) }))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.error_code(), "score_invalid");
    let res = s
        .try_predict(&s.alice, json!({ "team_id": NAVI, "mvp_player_id": 99 }))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.error_code(), "player_not_in_match");

    // Bob, the other side, may do the same.
    s.predict(&s.bob, json!({ "team_id": FAZE, "score": score(1, 2) }))
        .await;
    assert_eq!(s.card(&s.bob).await["my_score"], score(1, 2));
    // Just before the Hard Lock it is still open.
    s.minutes_before_start(16);
    s.predict(
        &s.alice,
        json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER }),
    )
    .await;

    let card = s.card(&s.alice).await;
    assert_eq!(
        (
            card["my_prediction"].clone(),
            card["my_score"].clone(),
            card["my_mvp_player_id"].clone()
        ),
        (json!(NAVI), score(2, 1), json!(NAVI_PLAYER)),
    );
}

#[tokio::test]
async fn after_the_early_reveal_a_changed_winner_or_a_missing_pick_is_refused() {
    let s = setup().await;
    s.early_reveal(
        json!({ "team_id": NAVI, "score": score(2, 1) }),
        json!({ "team_id": FAZE }),
    )
    .await;

    // A changed winner, with or without parts.
    s.refused(&s.alice, json!({ "team_id": FAZE })).await;
    s.refused(&s.alice, json!({ "team_id": FAZE, "score": score(0, 2) }))
        .await;
    let card = s.card(&s.alice).await;
    assert_eq!(card["my_prediction"], NAVI, "{card}");
    assert_eq!(card["my_score"], score(2, 1), "{card}");

    // A Member with no Prediction: carol joins after the Reveal.
    let carol = s.app.user("carol").await;
    let res = carol
        .post_empty(&format!("/api/invites/{}/join", s.token))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    s.refused(&carol, json!({ "team_id": NAVI })).await;
    s.refused(&carol, json!({ "team_id": NAVI, "score": score(2, 0) }))
        .await;
    let card = s.card(&carol).await;
    assert_eq!(card["my_prediction"], Value::Null, "{card}");
    assert_eq!(card["lock"]["can_edit_parts"], false, "{card}");
}

#[tokio::test]
async fn at_hard_lock_every_write_is_refused() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    s.minutes_before_start(15);
    assert_eq!(s.card(&s.alice).await["lock"]["can_edit_parts"], false);
    for body in [
        json!({ "team_id": NAVI, "score": score(2, 1) }),
        json!({ "team_id": NAVI, "mvp_player_id": NAVI_PLAYER }),
        json!({ "team_id": NAVI }),
        json!({ "team_id": FAZE }),
    ] {
        s.refused(&s.alice, body).await;
    }
    let card = s.card(&s.alice).await;
    assert_eq!(card["my_score"], Value::Null, "{card}");
    assert_eq!(card["my_mvp_player_id"], Value::Null, "{card}");
    // The Bot User, as before, is Locked too.
    let res = s
        .try_predict(&s.oracle, json!({ "team_id": NAVI, "score": score(2, 1) }))
        .await;
    assert_eq!(res.error_code(), "match_locked");
}

#[tokio::test]
async fn an_actual_start_before_the_scheduled_one_closes_the_parts() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    s.minutes_before_start(60);
    s.app
        .source
        .start(EventId(EVENT), MatchId(NAVI_FAZE), s.app.clock.now());
    poller::tick(&s.app.state).await;
    s.refused(&s.alice, json!({ "team_id": NAVI, "score": score(2, 1) }))
        .await;
}

#[tokio::test]
async fn the_late_write_keeps_the_lock_and_reveal_stamps_and_opens_no_edit_window() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    let before = s.card(&s.bob).await;
    s.app.clock.advance(Duration::minutes(10));

    s.predict(
        &s.alice,
        json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER }),
    )
    .await;

    for client in [&s.alice, &s.bob] {
        let card = s.card(client).await;
        assert_eq!(card["lock"]["locked"], true, "{card}");
        assert_eq!(card["lock"]["locked_at"], before["lock"]["locked_at"]);
        assert_eq!(card["lock"]["locks_at"], before["lock"]["locks_at"]);
        assert_eq!(card["lock"]["edit_window"], false, "{card}");
        assert_eq!(card["lock"]["can_predict"], false, "{card}");
        assert_eq!(
            card["predictions"]["revealed_at"],
            before["predictions"]["revealed_at"]
        );
        assert_eq!(card["predictions"]["count"], 2);
    }
    // Bob is not held back by any window of alice's: he can still change
    // his parts, and not his winner.
    s.predict(&s.bob, json!({ "team_id": FAZE, "score": score(0, 2) }))
        .await;
    s.refused(&s.bob, json!({ "team_id": NAVI })).await;
    // Nor is alice's winner reopened by her own late write.
    s.refused(&s.alice, json!({ "team_id": FAZE })).await;
}

#[tokio::test]
async fn a_bot_user_still_writes_until_hard_lock_as_before() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    // A Bot User may still change its winner pick after the humans' Lock.
    s.predict(&s.oracle, json!({ "team_id": FAZE, "score": score(1, 2) }))
        .await;
    s.predict(
        &s.oracle,
        json!({ "team_id": NAVI, "score": score(2, 0), "mvp_player_id": NAVI_PLAYER }),
    )
    .await;
    let card = s.card(&s.oracle).await;
    assert_eq!(card["my_prediction"], NAVI, "{card}");
    assert_eq!(card["lock"]["can_edit_parts"], true, "{card}");
    s.minutes_before_start(15);
    s.refused(&s.oracle, json!({ "team_id": NAVI })).await;
}

// --- Visibility ---------------------------------------------------------------------

/// A Rationale carrying the two numbers that reveal the parts.
fn rationale_with_parts() -> Value {
    json!({
        "p_win": 0.6,
        "p_score": 0.35,
        "mvp_form": 1.21,
        "summary": { "en": "NAVI are in form." },
    })
}

#[tokio::test]
async fn others_parts_are_hidden_from_humans_until_hard_lock_and_own_parts_always_shown() {
    let s = setup().await;
    s.predict(
        &s.oracle,
        json!({
            "team_id": NAVI,
            "score": score(2, 0),
            "mvp_player_id": NAVI_PLAYER + 4,
            "rationale": rationale_with_parts(),
        }),
    )
    .await;
    s.early_reveal(
        json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER + 2 }),
        json!({ "team_id": FAZE, "score": score(1, 2), "mvp_player_id": FAZE_PLAYER + 3 }),
    )
    .await;

    for minutes in [120, 16] {
        s.minutes_before_start(minutes);
        let body = s.matches_text(&s.bob).await;
        // Neither alice's nor the Bot User's parts, nor the numbers of the
        // Rationale that give them away.
        for leak in [
            "\"mvp_player_id\":12",
            "\"mvp_player_id\":14",
            "\"team_a\":2,\"team_b\":1",
            "\"team_a\":2,\"team_b\":0",
            "p_score",
            "mvp_form",
        ] {
            assert!(
                !body.contains(leak),
                "{leak} leaked before Hard Lock: {body}"
            );
        }
        let card = s.card(&s.bob).await;
        // The winner picks are revealed as before.
        for (nickname, team) in [("alice", NAVI), ("Oracle", NAVI), ("bob", FAZE)] {
            assert_eq!(pick_of(&card, nickname).unwrap()["team_id"], team, "{card}");
        }
        for nickname in ["alice", "Oracle"] {
            let pick = pick_of(&card, nickname).unwrap();
            assert_eq!(pick["parts_hidden"], true, "{pick}");
            for field in [
                "score",
                "score_result",
                "mvp_player_id",
                "mvp_nickname",
                "mvp_result",
            ] {
                assert_eq!(pick[field], Value::Null, "{field} of {nickname}: {pick}");
            }
        }
        // The Rationale's text still shows with the Bot User's pick.
        let oracle = pick_of(&card, "Oracle").unwrap();
        assert_eq!(oracle["rationale"]["summary"]["en"], "NAVI are in form.");
        // Bob's own parts are always his to see, in the list and on the card.
        let own = pick_of(&card, "bob").unwrap();
        assert_eq!(own["parts_hidden"], false, "{own}");
        assert_eq!(own["score"], score(1, 2));
        assert_eq!(own["score_result"], "pending");
        assert_eq!(own["mvp_player_id"], FAZE_PLAYER + 3);
        assert_eq!(own["mvp_nickname"], "Player 23");
        assert_eq!(own["mvp_result"], "pending");
        assert_eq!(card["my_score"], score(1, 2));
        assert_eq!(card["my_mvp_player_id"], FAZE_PLAYER + 3);
    }

    // From the Hard Lock on everything shows.
    s.minutes_before_start(15);
    let card = s.card(&s.bob).await;
    let alice = pick_of(&card, "alice").unwrap();
    assert_eq!(alice["parts_hidden"], false, "{alice}");
    assert_eq!(alice["score"], score(2, 1));
    assert_eq!(alice["score_result"], "pending");
    assert_eq!(alice["mvp_player_id"], NAVI_PLAYER + 2);
    assert_eq!(alice["mvp_nickname"], "Player 12");
    assert_eq!(alice["mvp_result"], "pending");
    let oracle = pick_of(&card, "Oracle").unwrap();
    assert_eq!(oracle["score"], score(2, 0));
    assert_eq!(oracle["mvp_player_id"], NAVI_PLAYER + 4);
    assert_eq!(oracle["rationale"]["p_score"], 0.35, "{oracle}");
    assert_eq!(oracle["rationale"]["mvp_form"], 1.21, "{oracle}");
}

#[tokio::test]
async fn a_bot_user_viewer_sees_nothing_until_hard_lock_then_everything() {
    let s = setup().await;
    s.early_reveal(
        json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER + 2 }),
        json!({ "team_id": FAZE }),
    )
    .await;
    s.predict(
        &s.oracle,
        json!({ "team_id": FAZE, "score": score(1, 2), "mvp_player_id": FAZE_PLAYER }),
    )
    .await;
    for minutes in [120, 16] {
        s.minutes_before_start(minutes);
        let card = s.card(&s.oracle).await;
        assert_eq!(card["predictions"]["revealed"], Value::Null, "{card}");
        assert_eq!(card["predictions"]["revealed_at"], Value::Null, "{card}");
        // Its own parts, as always.
        assert_eq!(card["my_score"], score(1, 2));
        assert_eq!(card["my_mvp_player_id"], FAZE_PLAYER);
        let body = s.matches_text(&s.oracle).await;
        assert!(!body.contains("\"mvp_player_id\":12"), "{body}");
    }
    s.minutes_before_start(15);
    let card = s.card(&s.oracle).await;
    let alice = pick_of(&card, "alice").unwrap();
    assert_eq!(alice["parts_hidden"], false, "{alice}");
    assert_eq!(alice["score"], score(2, 1));
    assert_eq!(alice["mvp_player_id"], NAVI_PLAYER + 2);
    assert_eq!(pick_of(&card, "Oracle").unwrap()["score"], score(1, 2));
}

#[tokio::test]
async fn a_late_change_is_hidden_from_others_until_hard_lock() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    s.predict(
        &s.alice,
        json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER + 1 }),
    )
    .await;
    let body = s.matches_text(&s.bob).await;
    assert!(!body.contains("\"mvp_player_id\":11"), "{body}");
    assert!(!body.contains("\"team_a\":2,\"team_b\":1"), "{body}");
    s.minutes_before_start(15);
    let card = s.card(&s.bob).await;
    assert_eq!(pick_of(&card, "alice").unwrap()["score"], score(2, 1));
    assert_eq!(
        pick_of(&card, "alice").unwrap()["mvp_player_id"],
        NAVI_PLAYER + 1
    );
}

// --- Scoring ------------------------------------------------------------------------

#[tokio::test]
async fn a_late_score_and_mvp_pick_score_as_usual() {
    let s = setup().await;
    s.early_reveal(json!({ "team_id": NAVI }), json!({ "team_id": FAZE }))
        .await;
    s.predict(
        &s.alice,
        json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER }),
    )
    .await;
    s.predict(
        &s.bob,
        json!({ "team_id": FAZE, "score": score(1, 2), "mvp_player_id": NAVI_PLAYER + 1 }),
    )
    .await;

    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    s.app.clock.set(s.start + Duration::hours(3));
    poller::tick(&s.app.state).await;
    let res = s
        .alice
        .post(
            &format!("/api/leagues/{}/matches/{NAVI_FAZE}/overrides", s.league),
            &json!({
                "field": "result",
                "winner": NAVI,
                "score": score(2, 1),
                "mvp_player_id": NAVI_PLAYER,
            }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());

    let card = s.card(&s.alice).await;
    assert_eq!(card["my_result"], "correct", "{card}");
    assert_eq!(card["my_score_result"], "correct", "{card}");
    assert_eq!(card["my_mvp_result"], "correct", "{card}");
    assert_eq!(card["my_points"], 3, "{card}");
    let card = s.card(&s.bob).await;
    assert_eq!(card["my_points"], 0, "{card}");
    assert_eq!(card["my_score_result"], "wrong", "{card}");
    assert_eq!(card["my_mvp_result"], "wrong", "{card}");
    // Bob sees how alice's parts scored.
    let alice = pick_of(&card, "alice").unwrap();
    assert_eq!(alice["score_result"], "correct", "{alice}");
    assert_eq!(alice["mvp_result"], "correct", "{alice}");

    let res = s
        .alice
        .get(&format!("/api/leagues/{}/leaderboard", s.league))
        .await;
    let rows = res.json()["rows"].clone();
    let alice = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["nickname"] == "alice")
        .unwrap()
        .clone();
    assert_eq!(alice["points"], 3, "{rows}");
    assert_eq!(alice["exact_scores"], 1, "{rows}");
}
