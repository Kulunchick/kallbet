//! Seam 1: the MVP Pick part of a Prediction (spec #77, ticket #82).
//!
//! A Member may bet on one of the ten players of the Match's announced
//! lineups, from either team, as the Match MVP. It is replaced with the
//! Prediction, Locks with it, does not hold up the early Reveal, is hidden
//! like the pick, and is kept (with a warning on the card) when the player
//! leaves the lineup. Until the scoring ticket (#83) its verdict is pending.

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use kallbet::domain::{EventId, MatchFormat, MatchId, StageKind, TeamId};
use kallbet::poller;
use kallbet::ports::{Clock, Lineup, LineupPlayer};
use kallbet::testing::{EventSnapshotBuilder, TestApp, TestClient, TestResponse};
use serde_json::{Value, json};

const EVENT: i64 = 7148;
/// Bo3, Swiss Stage 1.
const NAVI_FAZE: i64 = 101;
/// Bo1, Swiss Stage 1.
const VITALITY_G2: i64 = 102;
// Teams are numbered in order of appearance.
const NAVI: i64 = 1;
const FAZE: i64 = 2;
const VITALITY: i64 = 3;
const G2: i64 = 4;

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

/// A League of alice (creator), bob and the Bot User Oracle. NAVI vs FaZe
/// (Bo3) four hours from now and Vitality vs G2 (Bo1) five; polled once, so
/// the lineups are not announced yet.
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
                start + Duration::hours(1),
            )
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
    Setup {
        app,
        alice,
        bob,
        oracle,
        league,
        start,
    }
}

impl Setup {
    /// HLTV announces `lineups` for `game`; the poller reads them on its next
    /// 30-minute pass.
    async fn announce(&self, game: i64, lineups: Vec<Lineup>) {
        self.app.source.put_lineups(MatchId(game), lineups);
        self.app.clock.advance(Duration::minutes(30));
        poller::tick(&self.app.state).await;
    }

    async fn announce_navi_faze(&self) {
        self.announce(NAVI_FAZE, vec![lineup(NAVI, 10), lineup(FAZE, 20)])
            .await;
    }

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

fn mvp(team: i64, player: i64) -> Value {
    json!({ "team_id": team, "mvp_player_id": player })
}

// --- Making, changing and clearing ---------------------------------------------

#[tokio::test]
async fn a_member_sets_changes_and_clears_an_mvp_pick_until_lock() {
    let s = setup().await;
    s.announce_navi_faze().await;

    let saved = s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    assert_eq!(saved["mvp_player_id"], NAVI_PLAYER, "{saved}");
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_mvp_player_id"], NAVI_PLAYER, "{card}");
    assert_eq!(card["my_mvp_nickname"], "Player 10");
    assert_eq!(card["my_mvp_left_lineup"], false);
    assert_eq!(card["my_mvp_result"], "pending");

    // Either team's player, whichever team the winner pick backs: FaZe's
    // star while picking NAVI.
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, FAZE_PLAYER + 4))
        .await;
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_player_id"],
        FAZE_PLAYER + 4
    );

    // The Prediction is replaced as a whole: a write without a pick clears it.
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_prediction"], FAZE);
    assert_eq!(card["my_mvp_player_id"], Value::Null, "{card}");
    assert_eq!(card["my_mvp_nickname"], Value::Null);

    s.predict(&s.alice, NAVI_FAZE, mvp(FAZE, FAZE_PLAYER)).await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({ "team_id": FAZE, "mvp_player_id": null }),
    )
    .await;
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_player_id"],
        Value::Null
    );

    // At Lock the pick is as final as the winner.
    s.predict(&s.alice, NAVI_FAZE, mvp(FAZE, FAZE_PLAYER)).await;
    s.minutes_before_start(15);
    let res = s
        .try_predict(&s.alice, NAVI_FAZE, mvp(FAZE, NAVI_PLAYER))
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.error_code(), "match_locked");
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_player_id"],
        FAZE_PLAYER
    );
}

#[tokio::test]
async fn a_bot_user_changes_its_mvp_pick_until_hard_lock() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.oracle, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER))
        .await;
    // The humans Reveal early and are Locked.
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    s.predict(&s.bob, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    s.app.clock.advance(Duration::minutes(5));
    let res = s
        .try_predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER))
        .await;
    assert_eq!(res.error_code(), "match_locked");

    s.minutes_before_start(16);
    s.predict(&s.oracle, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 1))
        .await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "Oracle").unwrap()["mvp_player_id"],
        NAVI_PLAYER + 1,
        "{card}"
    );

    s.minutes_before_start(15);
    let res = s
        .try_predict(&s.oracle, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 2))
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.error_code(), "match_locked");
}

// --- Refusals ---------------------------------------------------------------------

#[tokio::test]
async fn picks_before_lineups_or_outside_them_are_refused() {
    let s = setup().await;
    for client in [&s.alice, &s.oracle] {
        // The lineups are not announced yet.
        let res = s
            .try_predict(client, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER))
            .await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            res.text()
        );
        assert_eq!(res.error_code(), "lineups_not_available");
    }
    s.announce_navi_faze().await;

    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    for client in [&s.alice, &s.oracle] {
        for bad in [
            json!(999),
            json!(9),
            json!(15),
            json!(0),
            json!(-10),
            json!("10"),
            json!(10.5),
            json!([10]),
            json!({ "id": 10 }),
            json!(true),
        ] {
            let res = s
                .try_predict(
                    client,
                    NAVI_FAZE,
                    json!({ "team_id": NAVI, "mvp_player_id": bad }),
                )
                .await;
            assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
            assert_eq!(res.error_code(), "player_not_in_match", "{bad}");
        }
    }
    // A refused write changes nothing.
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_player_id"],
        NAVI_PLAYER
    );

    // Another Match's players are not this Match's.
    s.announce(VITALITY_G2, vec![lineup(VITALITY, 30), lineup(G2, 40)])
        .await;
    let res = s.try_predict(&s.alice, NAVI_FAZE, mvp(NAVI, 30)).await;
    assert_eq!(res.error_code(), "player_not_in_match");
    // A Bo1 offers an MVP Pick like any Match.
    let saved = s.predict(&s.alice, VITALITY_G2, mvp(VITALITY, 41)).await;
    assert_eq!(saved["mvp_player_id"], 41);
}

#[tokio::test]
async fn a_match_added_by_hand_offers_no_mvp_pick() {
    let s = setup().await;
    s.announce_navi_faze().await;
    let res = s
        .alice
        .post(
            &format!("/api/leagues/{}/matches", s.league),
            &json!({ "stage": 1, "team_a": NAVI, "team_b": FAZE,
                     "scheduled_start": s.start, "format": "bo3",
                     "placement": { "kind": "swiss", "round": 1, "wins": 0, "losses": 0 } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let local = res.json()["id"].as_i64().unwrap();
    assert!(local < 0, "a local id: {local}");
    s.app.clock.advance(Duration::minutes(30));
    poller::tick(&s.app.state).await;

    let card = s.card(&s.alice, local).await;
    assert_eq!(card["lineups"], Value::Null, "{card}");
    for client in [&s.alice, &s.oracle] {
        let res = s.try_predict(client, local, mvp(NAVI, NAVI_PLAYER)).await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            res.text()
        );
        assert_eq!(res.error_code(), "lineups_not_available");
    }
    // The winner pick is still fine.
    s.predict(&s.alice, local, json!({ "team_id": NAVI })).await;
}

// --- Lineup changes ---------------------------------------------------------------

#[tokio::test]
async fn a_lineup_change_keeps_the_pick_and_raises_the_warning_until_a_new_pick() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;

    // NAVI's player 10 is replaced by a stand-in, 15; FaZe is unchanged.
    let standin = Lineup {
        team_id: TeamId(NAVI),
        players: [11, 12, 13, 14, 15]
            .into_iter()
            .map(|id| LineupPlayer {
                id,
                nickname: format!("Player {id}"),
            })
            .collect(),
    };
    s.announce(NAVI_FAZE, vec![standin, lineup(FAZE, 20)]).await;

    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_mvp_player_id"], NAVI_PLAYER, "kept: {card}");
    assert_eq!(card["my_mvp_nickname"], "Player 10", "still named");
    assert_eq!(card["my_mvp_left_lineup"], true);
    assert_eq!(card["lineups"]["team_a"][4]["id"], 15);

    // Sending the kept pick again (the card changes the winner or score
    // without touching the pick) is not refused and keeps the warning.
    s.predict(&s.alice, NAVI_FAZE, mvp(FAZE, NAVI_PLAYER)).await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_prediction"], FAZE);
    assert_eq!(card["my_mvp_player_id"], NAVI_PLAYER, "{card}");
    assert_eq!(card["my_mvp_left_lineup"], true);

    // Anyone else who left is refused; a new pick clears the warning.
    let res = s
        .try_predict(&s.bob, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER))
        .await;
    assert_eq!(res.error_code(), "player_not_in_match");
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, 15)).await;
    let res = s
        .try_predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER))
        .await;
    assert_eq!(res.error_code(), "player_not_in_match", "no longer kept");
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_mvp_player_id"], 15);
    assert_eq!(card["my_mvp_left_lineup"], false, "{card}");

    // The old lineup comes back: the new pick left, the warning follows it;
    // clearing the pick clears the warning.
    s.announce(NAVI_FAZE, vec![lineup(NAVI, 10), lineup(FAZE, 20)])
        .await;
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_left_lineup"],
        true
    );
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_mvp_left_lineup"], false, "{card}");
}

// --- Reveal and non-leakage ------------------------------------------------------

#[tokio::test]
async fn the_early_reveal_does_not_wait_for_mvp_picks() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 4))
        .await;
    // Bob makes no MVP Pick: the humans still Reveal at his winner pick.
    s.predict(&s.bob, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    s.app.clock.advance(Duration::minutes(5));

    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert!(card["lock"]["locked"].as_bool().unwrap(), "{card}");
    let alice = pick_of(&card, "alice").unwrap();
    assert_eq!(alice["mvp_player_id"], NAVI_PLAYER + 4, "{card}");
    assert_eq!(alice["mvp_nickname"], "Player 14");
    assert_eq!(alice["mvp_result"], "pending");
    assert_eq!(pick_of(&card, "bob").unwrap()["mvp_player_id"], Value::Null);
}

#[tokio::test]
async fn mvp_picks_stay_hidden_until_reveal_and_from_a_bot_user_until_hard_lock() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 4))
        .await;
    // Only alice's own card carries her pick; for others `my_` is null.
    for client in [&s.bob, &s.oracle] {
        let body = matches_text(client, s.league).await;
        assert!(
            !body.contains("\"mvp_player_id\":14"),
            "leaked before Reveal: {body}"
        );
        assert!(body.contains("\"my_mvp_player_id\":null"), "{body}");
    }
    s.predict(&s.bob, NAVI_FAZE, mvp(FAZE, FAZE_PLAYER + 1))
        .await;
    s.app.clock.advance(Duration::minutes(5));
    // The humans see each other's; the Bot User, until its Hard Lock, none.
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(pick_of(&card, "alice").unwrap()["mvp_player_id"], 14);
    for minutes in [60, 16] {
        s.minutes_before_start(minutes);
        let body = matches_text(&s.oracle, s.league).await;
        assert!(
            !body.contains("\"mvp_player_id\":14") && !body.contains("\"mvp_player_id\":21"),
            "leaked to a Bot User: {body}"
        );
    }
    s.minutes_before_start(15);
    let card = s.card(&s.oracle, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "bob").unwrap()["mvp_player_id"],
        21,
        "{card}"
    );
    assert_eq!(pick_of(&card, "alice").unwrap()["mvp_player_id"], 14);
}

// --- No Points yet ------------------------------------------------------------------

#[tokio::test]
async fn the_mvp_verdict_stays_pending_and_earns_nothing_until_scoring_arrives() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    s.predict(&s.bob, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 1))
        .await;
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 0));
    s.app.clock.advance(Duration::hours(6));
    poller::tick(&s.app.state).await;

    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_result"], "correct", "{card}");
    assert_eq!(card["my_mvp_result"], "pending");
    // One Point for the winner; the MVP part is worth nothing yet.
    assert_eq!(card["my_points"], 1);
    let revealed = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(pick_of(&revealed, "bob").unwrap()["mvp_result"], "pending");
}

#[tokio::test]
async fn a_void_match_makes_the_mvp_pick_void() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    s.app.source.cancel(EventId(EVENT), MatchId(NAVI_FAZE));
    s.app.clock.advance(Duration::hours(1));
    poller::tick(&s.app.state).await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_mvp_result"], "void", "{card}");
}

// --- League lifecycle ------------------------------------------------------------------

#[tokio::test]
async fn an_archived_league_keeps_its_mvp_picks_read_only() {
    let app = TestApp::new().await;
    let now = app.clock.now();
    app.source.put_event(
        EventSnapshotBuilder::new(EVENT, "Test Major")
            .stage(StageKind::Playoffs, "Playoffs")
            .playoff_match(301, (0, 0), "NAVI", "FaZe", now + Duration::hours(2))
            .build(now),
    );
    app.source
        .put_lineups(MatchId(301), vec![lineup(NAVI, 10), lineup(FAZE, 20)]);
    let alice = app.user("alice").await;
    let res = alice
        .post(
            "/api/leagues",
            &json!({ "event_id": EVENT, "name": "Friends" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let league = res.json()["id"].as_i64().unwrap();
    poller::tick(&app.state).await;
    let res = put_prediction(&alice, league, 301, &mvp(NAVI, NAVI_PLAYER)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    app.source
        .finish(EventId(EVENT), MatchId(301), "NAVI", (2, 1));
    app.clock.advance(Duration::hours(5));
    poller::tick(&app.state).await;

    let res = put_prediction(&alice, league, 301, &mvp(NAVI, NAVI_PLAYER + 1)).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "league_archived");
    let card = card_in(&alice, league, 301).await.unwrap();
    assert_eq!(card["my_mvp_player_id"], NAVI_PLAYER, "{card}");
}

#[tokio::test]
async fn deleting_a_league_deletes_its_mvp_picks() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    let res = s
        .alice
        .post(
            &format!("/api/leagues/{}/delete", s.league),
            &json!({ "confirm_name": "Friends" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
    let res = s
        .alice
        .post(
            "/api/leagues",
            &json!({ "event_id": EVENT, "name": "Friends again" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let league = res.json()["id"].as_i64().unwrap();
    let card = card_in(&s.alice, league, NAVI_FAZE).await.unwrap();
    assert_eq!(card["my_prediction"], Value::Null);
    assert_eq!(card["my_mvp_player_id"], Value::Null);
}
