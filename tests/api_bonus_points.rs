//! Seam 1: Exact Score Points and MVP Pick Points (ADR-0007, operator
//! decision 2026-12-02).
//!
//! Each League chooses what a correct Exact Score and a correct MVP Pick
//! earn (0 to 10, default 1 each). The Stage's Points multiply the winner
//! pick only. Points are computed on read, so a change recalculates every
//! Match at once. The setting is gated like the Stage Points.

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use kallbet::domain::{MatchFormat, MatchId, StageKind, TeamId, UserId};
use kallbet::poller;
use kallbet::ports::{Clock, Lineup, LineupPlayer, NotificationKind};
use kallbet::testing::{EventSnapshotBuilder, TestApp, TestClient, TestResponse};
use serde_json::{Value, json};

const EVENT: i64 = 7148;
/// Bo3 on the Swiss Stage 1.
const NAVI_FAZE: i64 = 101;
/// Bo3 on the Playoffs Stage 2.
const VITALITY_G2: i64 = 201;
// Teams are numbered in order of appearance.
const NAVI: i64 = 1;
const FAZE: i64 = 2;
const VITALITY: i64 = 3;
const G2: i64 = 4;
/// Each team's five players start at these ids.
const NAVI_PLAYER: i64 = 10;
const FAZE_PLAYER: i64 = 20;
const VITALITY_PLAYER: i64 = 30;
const G2_PLAYER: i64 = 40;

struct Setup {
    app: TestApp,
    /// The League's creator.
    alice: TestClient,
    bob: TestClient,
    league: i64,
    /// Scheduled Start of NAVI vs FaZe; Vitality vs G2 starts 2 hours later.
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

/// A League of alice (creator) and bob over NAVI vs FaZe (Swiss) and
/// Vitality vs G2 (Playoffs; the final when `final_match`), both Bo3 and
/// both with announced lineups.
async fn setup_with(final_match: bool) -> Setup {
    let app = TestApp::new().await;
    let now = app.clock.now();
    let start = now + Duration::hours(4);
    let playoffs_round = if final_match { 0 } else { 1 };
    app.source.put_event(
        EventSnapshotBuilder::new(EVENT, "Test Major")
            .format(MatchFormat::Bo3)
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(NAVI_FAZE, (1, 0, 0), "NAVI", "FaZe", start)
            .stage(StageKind::Playoffs, "Playoffs")
            .playoff_match(
                VITALITY_G2,
                (playoffs_round, 0),
                "Vitality",
                "G2",
                start + Duration::hours(2),
            )
            .build(now),
    );
    let alice = app.user("alice").await;
    let bob = app.user("bob").await;
    let res = alice
        .post(
            "/api/leagues",
            &json!({ "event_id": EVENT, "name": "Friends" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let league = res.json()["id"].as_i64().unwrap();
    let token = res.json()["invite_token"].as_str().unwrap().to_string();
    let res = bob.post_empty(&format!("/api/invites/{token}/join")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    poller::tick(&app.state).await;
    app.source.put_lineups(
        MatchId(NAVI_FAZE),
        vec![lineup(NAVI, NAVI_PLAYER), lineup(FAZE, FAZE_PLAYER)],
    );
    app.source.put_lineups(
        MatchId(VITALITY_G2),
        vec![lineup(VITALITY, VITALITY_PLAYER), lineup(G2, G2_PLAYER)],
    );
    app.clock.advance(Duration::minutes(30));
    poller::tick(&app.state).await;
    Setup {
        app,
        alice,
        bob,
        league,
        start,
    }
}

async fn setup() -> Setup {
    setup_with(false).await
}

fn score(a: u8, b: u8) -> Value {
    json!({ "team_a": a, "team_b": b })
}

impl Setup {
    fn path(&self, what: &str) -> String {
        format!("/api/leagues/{}/{what}", self.league)
    }

    async fn put_bonus(&self, client: &TestClient, body: Value) -> TestResponse {
        client.put(&self.path("bonus-points"), &body).await
    }

    async fn set_bonus(&self, exact_score_points: u32, mvp_points: u32) {
        let res = self
            .put_bonus(
                &self.alice,
                json!({ "exact_score_points": exact_score_points, "mvp_points": mvp_points }),
            )
            .await;
        assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
    }

    async fn set_stage_points(&self, points: u32) {
        let res = self
            .alice
            .put(
                &self.path("stage-points"),
                &json!([{ "stage": 1, "points": points }, { "stage": 2, "points": points }]),
            )
            .await;
        assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
    }

    async fn league_json(&self, client: &TestClient) -> Value {
        let res = client.get(&format!("/api/leagues/{}", self.league)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()
    }

    async fn predict(&self, client: &TestClient, game: i64, body: Value) {
        let res = client
            .put(&self.path(&format!("matches/{game}/prediction")), &body)
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    }

    /// alice predicts both Matches fully right (winner, Exact Score, MVP);
    /// bob only the winners, with a wrong score and a wrong MVP.
    async fn predict_both(&self) {
        self.predict(
            &self.alice,
            NAVI_FAZE,
            json!({ "team_id": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER }),
        )
        .await;
        self.predict(
            &self.alice,
            VITALITY_G2,
            json!({ "team_id": VITALITY, "score": score(2, 0), "mvp_player_id": VITALITY_PLAYER }),
        )
        .await;
        self.predict(
            &self.bob,
            NAVI_FAZE,
            json!({ "team_id": NAVI, "score": score(2, 0), "mvp_player_id": FAZE_PLAYER }),
        )
        .await;
        self.predict(
            &self.bob,
            VITALITY_G2,
            json!({ "team_id": VITALITY, "score": score(2, 1), "mvp_player_id": G2_PLAYER }),
        )
        .await;
    }

    /// Both Matches decided by `result` Overrides (winner, map score and
    /// Match MVP: NAVI 2-1 with Player 10, Vitality 2-0 with Player 30),
    /// then one poller pass (which also sends the day's digest).
    async fn decide_both(&self) {
        self.app.clock.set(self.start + Duration::hours(4));
        for (game, body) in [
            (
                NAVI_FAZE,
                json!({ "field": "result", "winner": NAVI, "score": score(2, 1), "mvp_player_id": NAVI_PLAYER }),
            ),
            (
                VITALITY_G2,
                json!({ "field": "result", "winner": VITALITY, "score": score(2, 0), "mvp_player_id": VITALITY_PLAYER }),
            ),
        ] {
            let res = self
                .alice
                .post(&self.path(&format!("matches/{game}/overrides")), &body)
                .await;
            assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
        }
        poller::tick(&self.app.state).await;
    }

    async fn card(&self, client: &TestClient, game: i64) -> Value {
        let res = client.get(&self.path("matches")).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()["stages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["groups"].as_array().unwrap())
            .flat_map(|g| g["matches"].as_array().unwrap())
            .find(|m| m["id"] == game)
            .cloned()
            .unwrap()
    }

    async fn row(&self, nickname: &str) -> Value {
        let res = self.alice.get(&self.path("leaderboard")).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["nickname"] == nickname)
            .cloned()
            .unwrap()
    }

    /// `my_points` of this League in `GET /api/leagues`.
    async fn listed_points(&self, client: &TestClient) -> Value {
        let res = client.get("/api/leagues").await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
        res.json()
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == self.league)
            .unwrap()["my_points"]
            .clone()
    }

    async fn digests_for(&self, client: &TestClient) -> Vec<String> {
        let id = client.get("/api/me").await.json()["id"].as_i64().unwrap();
        self.app
            .notifier
            .sent_to(UserId(id))
            .into_iter()
            .filter(|n| n.kind == NotificationKind::DailyDigest)
            .map(|n| n.text)
            .collect()
    }
}

// --- Defaults -----------------------------------------------------------------------

#[tokio::test]
async fn a_new_league_has_one_exact_score_point_and_one_mvp_pick_point() {
    let s = setup().await;
    for client in [&s.alice, &s.bob] {
        let league = s.league_json(client).await;
        assert_eq!(league["exact_score_points"], 1, "{league}");
        assert_eq!(league["mvp_points"], 1, "{league}");
    }
}

#[tokio::test]
async fn with_default_settings_each_correct_part_is_one_point() {
    let s = setup().await;
    s.predict_both().await;
    s.decide_both().await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_points"], 3, "{card}");
    assert_eq!(s.row("alice").await["points"], 6);
}

// --- Not multiplied by the Stage's Points ---------------------------------------------

#[tokio::test]
async fn a_fully_correct_prediction_with_two_stage_points_is_four_everywhere() {
    let s = setup().await;
    s.set_stage_points(2).await;
    s.predict_both().await;
    s.decide_both().await;

    // The "+6" case of 2026-12-02: 2 for the winner, 1 for the score, 1 for the MVP.
    for game in [NAVI_FAZE, VITALITY_G2] {
        let card = s.card(&s.alice, game).await;
        assert_eq!(card["my_result"], "correct", "{card}");
        assert_eq!(card["my_score_result"], "correct", "{card}");
        assert_eq!(card["my_mvp_result"], "correct", "{card}");
        assert_eq!(card["my_points"], 4, "{card}");
        // bob: the winner only.
        assert_eq!(s.card(&s.bob, game).await["my_points"], 2);
    }

    let alice = s.row("alice").await;
    assert_eq!(alice["points"], 8, "{alice}");
    // The Playoffs Match's 2 + 1 + 1.
    assert_eq!(alice["playoff_points"], 4, "{alice}");
    assert_eq!(alice["exact_scores"], 2);
    assert_eq!(alice["mvps"], 2);
    assert_eq!(alice["percent_correct"], 100);
    let bob = s.row("bob").await;
    assert_eq!(
        (bob["points"].clone(), bob["playoff_points"].clone()),
        (json!(4), json!(2))
    );

    assert_eq!(s.listed_points(&s.alice).await, 8);
    assert_eq!(s.listed_points(&s.bob).await, 4);

    // The daily digest's Points gained (both Matches were on one day).
    let digest = s.digests_for(&s.alice).await;
    assert_eq!(digest.len(), 1, "{digest:?}");
    assert!(
        digest[0].contains("Points today: 8. Place: 1, 8 in total"),
        "{}",
        digest[0]
    );
}

// --- Changing the settings ----------------------------------------------------------

#[tokio::test]
async fn changing_the_settings_recalculates_every_match_at_once() {
    let s = setup().await;
    s.set_stage_points(2).await;
    s.predict_both().await;
    s.decide_both().await;
    assert_eq!(s.row("alice").await["points"], 8);

    s.set_bonus(3, 0).await;

    let league = s.league_json(&s.bob).await;
    assert_eq!(
        (
            league["exact_score_points"].clone(),
            league["mvp_points"].clone()
        ),
        (json!(3), json!(0)),
        "{league}"
    );
    for game in [NAVI_FAZE, VITALITY_G2] {
        let card = s.card(&s.alice, game).await;
        // 2 + 3 + 0; the MVP Pick still shows as correct.
        assert_eq!(card["my_points"], 5, "{card}");
        assert_eq!(card["my_score_result"], "correct", "{card}");
        assert_eq!(card["my_mvp_result"], "correct", "{card}");
    }
    let alice = s.row("alice").await;
    assert_eq!(alice["points"], 10, "{alice}");
    assert_eq!(alice["playoff_points"], 5, "{alice}");
    assert_eq!(
        alice["mvps"], 2,
        "a 0-Point MVP Pick still counts as correct"
    );
    assert_eq!(alice["exact_scores"], 2);
    assert_eq!(s.listed_points(&s.alice).await, 10);
    // bob's wrong parts earn nothing, whatever they are worth.
    assert_eq!(s.row("bob").await["points"], 4);

    // Back to the defaults: back to 4 per Match.
    s.set_bonus(1, 1).await;
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_points"], 4);
}

// --- Validation ---------------------------------------------------------------------

#[tokio::test]
async fn values_outside_zero_to_ten_or_of_the_wrong_type_are_refused() {
    let s = setup().await;
    for body in [
        json!({ "exact_score_points": 11, "mvp_points": 1 }),
        json!({ "exact_score_points": 1, "mvp_points": 11 }),
        json!({ "exact_score_points": -1, "mvp_points": 1 }),
        json!({ "exact_score_points": 1.5, "mvp_points": 1 }),
        json!({ "exact_score_points": "2", "mvp_points": 1 }),
        json!({ "exact_score_points": 1, "mvp_points": null }),
        json!({ "exact_score_points": 1, "mvp_points": true }),
        json!({ "exact_score_points": 1 }),
        json!({ "mvp_points": 1 }),
        json!({}),
        json!([1, 1]),
        json!(2),
    ] {
        let res = s.put_bonus(&s.alice, body.clone()).await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {}",
            res.text()
        );
        assert_eq!(res.error_code(), "bonus_points_invalid", "{body}");
    }
    let league = s.league_json(&s.alice).await;
    assert_eq!(
        (
            league["exact_score_points"].clone(),
            league["mvp_points"].clone()
        ),
        (json!(1), json!(1)),
        "nothing refused was stored"
    );

    // Both bounds are allowed.
    s.set_bonus(0, 10).await;
    let league = s.league_json(&s.alice).await;
    assert_eq!(
        (
            league["exact_score_points"].clone(),
            league["mvp_points"].clone()
        ),
        (json!(0), json!(10))
    );
}

// --- Who may change them: as for the Stage Points -------------------------------------

#[tokio::test]
async fn only_the_creator_may_change_them_as_for_the_stage_points() {
    let s = setup().await;
    let body = json!({ "exact_score_points": 2, "mvp_points": 2 });
    let stages = json!([{ "stage": 1, "points": 2 }]);

    // A Member who is not the creator, then the same Member as League Admin.
    let bob_id = s.bob.get("/api/me").await.json()["id"].as_i64().unwrap();
    for promote in [false, true] {
        if promote {
            let res = s
                .alice
                .put(
                    &s.path(&format!("members/{bob_id}/role")),
                    &json!({ "role": "admin" }),
                )
                .await;
            assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
        }
        let stage_res = s.bob.put(&s.path("stage-points"), &stages).await;
        let bonus_res = s.put_bonus(&s.bob, body.clone()).await;
        assert_eq!(stage_res.status, StatusCode::FORBIDDEN);
        assert_eq!(
            bonus_res.status,
            StatusCode::FORBIDDEN,
            "{}",
            bonus_res.text()
        );
        assert_eq!(bonus_res.error_code(), stage_res.error_code());
    }

    // Not a Member: the same 404 as for a League that does not exist.
    let carol = s.app.user("carol").await;
    let stage_res = carol.put(&s.path("stage-points"), &stages).await;
    let bonus_res = s.put_bonus(&carol, body.clone()).await;
    assert_eq!(stage_res.status, StatusCode::NOT_FOUND);
    assert_eq!(bonus_res.status, StatusCode::NOT_FOUND);
    assert_eq!(bonus_res.error_code(), "not_found");
    let missing = carol.put("/api/leagues/999999/bonus-points", &body).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // Signed out.
    let res = s.put_bonus(&s.app.anonymous(), body.clone()).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    // The gate comes before the body: a non-creator with a bad body is 403.
    let res = s
        .put_bonus(&s.bob, json!({ "exact_score_points": 99, "mvp_points": 1 }))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let league = s.league_json(&s.alice).await;
    assert_eq!(league["exact_score_points"], 1, "nothing was changed");
}

#[tokio::test]
async fn an_archived_league_treats_them_as_it_treats_the_stage_points() {
    let s = setup_with(true).await;
    s.predict_both().await;
    s.decide_both().await;
    let league = s.league_json(&s.alice).await;
    assert!(!league["archived_at"].is_null(), "the final archived it");

    // The Stage Points stay changeable after archiving (no read-only guard),
    // and so do Exact Score Points and MVP Pick Points.
    let stage_res = s
        .alice
        .put(
            &s.path("stage-points"),
            &json!([{ "stage": 2, "points": 2 }]),
        )
        .await;
    assert_eq!(
        stage_res.status,
        StatusCode::NO_CONTENT,
        "{}",
        stage_res.text()
    );
    let bonus_res = s
        .put_bonus(
            &s.alice,
            json!({ "exact_score_points": 2, "mvp_points": 0 }),
        )
        .await;
    assert_eq!(
        bonus_res.status,
        StatusCode::NO_CONTENT,
        "{}",
        bonus_res.text()
    );
    // The final: 2 (winner) + 2 (score) + 0 (MVP).
    assert_eq!(s.card(&s.alice, VITALITY_G2).await["my_points"], 4);
}

// --- League deletion ----------------------------------------------------------------

#[tokio::test]
async fn deleting_a_league_with_bonus_points_set_works() {
    let s = setup().await;
    s.set_bonus(3, 2).await;
    let res = s
        .alice
        .post(&s.path("delete"), &json!({ "confirm_name": "Friends" }))
        .await;
    assert!(res.status.is_success(), "{}", res.text());
    let res = s.alice.get(&format!("/api/leagues/{}", s.league)).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}
