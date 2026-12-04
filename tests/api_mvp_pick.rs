//! Seam 1: the MVP Pick part of a Prediction (spec #77, ticket #82).
//!
//! A Member may pick one of the ten players of the Match's announced
//! lineups, from either team, as the Match MVP. It is replaced with the
//! Prediction, does not hold up the early Reveal, stays open and hidden until
//! the Hard Lock (ADR-0006; see tests/api_parts_until_hard_lock.rs), and is
//! kept (with a warning on the card) when the player leaves the lineup.

use axum::http::StatusCode;
use chrono::{DateTime, Duration, Utc};
use kallbet::domain::model::ListedMatch;
use kallbet::domain::{EventId, MatchFormat, MatchId, StageKind, TeamId};
use kallbet::poller;
use kallbet::ports::{Clock, Lineup, LineupPlayer, MatchSource, SeriesPlayerTotal, SourceError};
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
/// (Bo3) four hours from now and Vitality vs G2 (Bo1) five. No lineups
/// have been announced yet.
async fn setup() -> Setup {
    setup_with_final(false).await
}

async fn setup_with_final(final_match: bool) -> Setup {
    let app = TestApp::new().await;
    let now = app.clock.now();
    let start = now + Duration::hours(4);
    let builder = EventSnapshotBuilder::new(EVENT, "Test Major");
    let builder = if final_match {
        builder
            .stage(StageKind::Playoffs, "Playoffs")
            .playoff_match(NAVI_FAZE, (0, 0), "NAVI", "FaZe", start)
            .stage(StageKind::Swiss, "Stage 1")
    } else {
        builder.stage(StageKind::Swiss, "Stage 1").swiss_match(
            NAVI_FAZE,
            (1, 0, 0),
            "NAVI",
            "FaZe",
            start,
        )
    };
    let snapshot = builder
        .format(MatchFormat::Bo1)
        .swiss_match(
            VITALITY_G2,
            (1, 0, 0),
            "Vitality",
            "G2",
            start + Duration::hours(1),
        )
        .build(now);
    app.source.put_event(snapshot.clone());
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
    {
        let mut db = app.state.db.acquire().await.unwrap();
        kallbet::store::events::save_snapshot(&mut db, &snapshot, now)
            .await.unwrap();
    }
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
    async fn announce_navi_faze(&self) {
        self.app.source.put_lineups(
            MatchId(NAVI_FAZE),
            vec![lineup(NAVI, 10), lineup(FAZE, 20)],
        );
        self.app.clock.advance(Duration::minutes(30));
        poller::tick(&self.app.state).await;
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

    async fn override_result(&self, game: i64, mut body: Value) -> TestResponse {
        body["field"] = json!("result");
        self.alice
            .post(
                &format!("/api/leagues/{}/matches/{game}/overrides", self.league),
                &body,
            )
            .await
    }

    async fn delete_result_override(&self, game: i64) -> TestResponse {
        self.alice
            .delete(&format!(
                "/api/leagues/{}/matches/{game}/overrides/result",
                self.league
            ))
            .await
    }
}

async fn leaderboard_row_in(client: &TestClient, league: i64, nickname: &str) -> Value {
    let res = client
        .get(&format!("/api/leagues/{league}/leaderboard"))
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

async fn listing_setup() -> (Setup, kallbet::domain::EventSnapshot, ListedMatch) {
    let setup = setup().await;
    let mut snapshot = setup.app.source.fetch_event(EventId(EVENT)).await.unwrap();
    snapshot.matches.retain(|game| game.id != MatchId(NAVI_FAZE));
    assert!(
        kallbet::store::external_ids::rekey_match(
            &setup.app.state.db,
            MatchId(NAVI_FAZE),
            MatchId(-1),
        )
        .await
        .unwrap()
    );
    let listed = ListedMatch {
        id: MatchId(NAVI_FAZE),
        teams: ["faze".into(), "NAVI".into()],
        scheduled_start: setup.start,
        event_id: Some(EventId(EVENT)),
    };
    (setup, snapshot, listed)
}

#[tokio::test]
async fn listing_adoption_preserves_the_members_prediction_and_enables_mvp_pick() {
    let (s, mut snapshot, listed) = listing_setup().await;
    {
        let mut db = s.app.state.db.acquire().await.unwrap();
        kallbet::store::match_details::replace_lineups(
            &mut db,
            MatchId(-1),
            &[lineup(NAVI, 10), lineup(FAZE, 20)],
        )
        .await
        .unwrap();
    }
    s.predict(&s.bob, -1, json!({"team_id": NAVI})).await;
    let before = s.card(&s.bob, -1).await;

    snapshot.listed_matches.push(listed);
    s.app.source.put_event(snapshot);
    poller::tick(&s.app.state).await;

    assert!(card_in(&s.bob, s.league, -1).await.is_none());
    let after = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(after["my_prediction"], NAVI);
    assert!(!before["lineups"].is_null());
    assert_eq!(after["lineups"], before["lineups"]);
    let saved = s.predict(&s.bob, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    assert_eq!(saved["mvp_player_id"], NAVI_PLAYER);
}

#[tokio::test]
async fn listing_adoption_leaves_local_matches_when_the_id_cannot_be_claimed() {
    for reason in ["different teams", "ambiguous", "outside window", "hand-added", "id taken"] {
        let (s, mut snapshot, mut listed) = listing_setup().await;
        match reason {
            "different teams" => listed.teams[0] = "Other team".into(),
            "ambiguous" => snapshot.listed_matches.push(ListedMatch {
                id: MatchId(555),
                ..listed.clone()
            }),
            "outside window" => listed.scheduled_start += Duration::hours(7),
            "hand-added" => {
                sqlx::query("UPDATE matches SET league_id = ?, source = 'manual' WHERE id = -1")
                    .bind(s.league)
                    .execute(&s.app.state.db)
                    .await
                    .unwrap();
            }
            "id taken" => listed.id = MatchId(VITALITY_G2),
            _ => unreachable!(),
        }
        snapshot.listed_matches.push(listed);
        s.app.source.put_event(snapshot);
        poller::tick(&s.app.state).await;
        let local: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM matches WHERE id = -1)")
            .fetch_one(&s.app.state.db)
            .await
            .unwrap();
        assert!(local, "{reason}");
    }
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
    // The humans Reveal early and their winner picks are Locked.
    s.predict(&s.alice, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    s.predict(&s.bob, NAVI_FAZE, json!({ "team_id": FAZE }))
        .await;
    s.app.clock.advance(Duration::minutes(5));
    let res = s
        .try_predict(&s.alice, NAVI_FAZE, mvp(FAZE, NAVI_PLAYER))
        .await;
    assert_eq!(res.error_code(), "match_locked");

    s.minutes_before_start(16);
    s.predict(&s.oracle, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 1))
        .await;
    assert_eq!(
        s.card(&s.oracle, NAVI_FAZE).await["my_mvp_player_id"],
        NAVI_PLAYER + 1
    );
    // The humans see the Bot User's MVP Pick only from Hard Lock on.
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "Oracle").unwrap()["mvp_player_id"],
        Value::Null,
        "{card}"
    );

    s.minutes_before_start(15);
    let res = s
        .try_predict(&s.oracle, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 2))
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.text());
    assert_eq!(res.error_code(), "match_locked");
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        pick_of(&card, "Oracle").unwrap()["mvp_player_id"],
        NAVI_PLAYER + 1,
        "{card}"
    );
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
    s.app.source.put_lineups(
        MatchId(VITALITY_G2),
        vec![lineup(VITALITY, 30), lineup(G2, 40)],
    );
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
    s.app.source.put_lineups(MatchId(NAVI_FAZE), vec![standin, lineup(FAZE, 20)]);
    s.minutes_before_start(60);
    poller::tick(&s.app.state).await;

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
    // Seed the returned lineup while picks are still editable.
    let mut db = s.app.state.db.acquire().await.unwrap();
    kallbet::store::match_details::replace_lineups(
        &mut db,
        MatchId(NAVI_FAZE),
        &[lineup(NAVI, 10), lineup(FAZE, 20)],
    )
    .await
    .unwrap();
    drop(db);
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
    // ADR-0006: alice's MVP Pick stays hidden from bob until Hard Lock.
    assert_eq!(pick_of(&card, "alice").unwrap()["parts_hidden"], true);
    assert_eq!(pick_of(&card, "bob").unwrap()["mvp_player_id"], Value::Null);
    s.minutes_before_start(15);
    let card = s.card(&s.bob, NAVI_FAZE).await;
    let alice = pick_of(&card, "alice").unwrap();
    assert_eq!(alice["mvp_player_id"], NAVI_PLAYER + 4, "{card}");
    assert_eq!(alice["mvp_nickname"], "Player 14");
    assert_eq!(alice["mvp_result"], "pending");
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
    // Until Hard Lock nobody sees another Member's MVP Pick (ADR-0006), the
    // Bot User not even the revealed winner picks.
    for minutes in [60, 16] {
        s.minutes_before_start(minutes);
        for client in [&s.bob, &s.oracle] {
            let body = matches_text(client, s.league).await;
            assert!(
                !body.contains("\"mvp_player_id\":14"),
                "leaked before Hard Lock: {body}"
            );
        }
        let body = matches_text(&s.oracle, s.league).await;
        assert!(
            !body.contains("\"mvp_player_id\":21"),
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

// --- Scoring -----------------------------------------------------------------------

#[tokio::test]
async fn a_stopped_source_leaves_the_mvp_pending_until_the_collection_window_ends() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(
        &s.alice,
        NAVI_FAZE,
        json!({
            "team_id": NAVI, "mvp_player_id": NAVI_PLAYER, "score": {"team_a": 2, "team_b": 0}
        }),
    )
    .await;
    s.predict(&s.bob, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 1))
        .await;
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 0));
    s.app.clock.advance(Duration::hours(6));
    s.app
        .source
        .fail_match_details_with(SourceError::Stopped("test stop".into()));
    poller::tick(&s.app.state).await;

    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_result"], "correct", "{card}");
    assert_eq!(card["my_mvp_result"], "pending");
    assert_eq!(card["my_score_result"], "correct");
    assert_eq!(card["my_points"], 2);
    let revealed = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(pick_of(&revealed, "bob").unwrap()["mvp_result"], "pending");

    s.app
        .clock
        .advance(Duration::hours(24) - Duration::seconds(1));
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_result"],
        "pending"
    );
    s.app.clock.advance(Duration::seconds(1));
    s.app.source.recover_match_details();
    let id = MatchId(NAVI_FAZE);
    let attempts = s.app.source.fetch_match_details_calls(id);
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts);
    assert_eq!(s.card(&s.alice, NAVI_FAZE).await["my_mvp_result"], "void");
}

#[tokio::test]
async fn finished_series_stats_are_retried_and_both_top_players_score() {
    let s = setup_with_final(true).await;
    let res = s
        .alice
        .put(
            &format!("/api/leagues/{}/stage-points", s.league),
            &json!([{ "stage": 1, "points": 3 }]),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.text());
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    s.predict(&s.bob, NAVI_FAZE, mvp(FAZE, FAZE_PLAYER)).await;
    s.predict(&s.oracle, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER + 1))
        .await;
    s.minutes_before_start(15);
    poller::tick(&s.app.state).await;
    let id = MatchId(NAVI_FAZE);
    let attempts = s.app.source.fetch_match_details_calls(id);
    s.app.source.finish(EventId(EVENT), id, "NAVI", (2, 0));
    s.app.clock.advance(Duration::hours(2));
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts);
    s.app.clock.advance(Duration::minutes(29));
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts);
    s.app.clock.advance(Duration::minutes(1));
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts + 1);
    s.app.source.put_player_stats(
        id,
        Some(
            [
                (NAVI, NAVI_PLAYER, 1.25),
                (FAZE, FAZE_PLAYER, 1.25),
                (NAVI, NAVI_PLAYER + 1, 1.24),
            ]
            .into_iter()
            .map(|(team, player_id, rating)| SeriesPlayerTotal {
                team_id: TeamId(team),
                player_id,
                nickname: format!("Player {player_id}"),
                rating,
                rating_version: "3.0".into(),
                maps_played: 2,
            })
            .collect(),
        ),
    );
    s.app.clock.advance(Duration::minutes(59));
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts + 1);
    s.app.clock.advance(Duration::minutes(1));
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts + 2);
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        card["mvp"],
        json!([
            {"id": NAVI_PLAYER, "nickname": "Player 10", "rating": 1.25},
            {"id": FAZE_PLAYER, "nickname": "Player 20", "rating": 1.25}
        ])
    );
    assert_eq!(card["my_mvp_result"], "correct");
    assert_eq!(pick_of(&card, "bob").unwrap()["mvp_result"], "correct");
    assert_eq!(pick_of(&card, "Oracle").unwrap()["mvp_result"], "wrong");
    let board = s
        .alice
        .get(&format!("/api/leagues/{}/leaderboard", s.league))
        .await
        .json();
    let bob = board["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["nickname"] == "bob")
        .unwrap();
    assert_eq!(bob["mvps"], 1);
    // ADR-0007: the MVP Pick's Point is not multiplied by the Stage's 3.
    assert_eq!(bob["points"], 1);
    assert_eq!(bob["playoff_points"], 1);
    assert_eq!(bob["percent_correct"], 0);
    assert_eq!(card["my_points"], 4);
    s.app.clock.advance(Duration::hours(1));
    poller::tick(&s.app.state).await;
    assert_eq!(s.app.source.fetch_match_details_calls(id), attempts + 2);
}

#[tokio::test]
async fn a_picked_player_absent_from_the_series_totals_is_void() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    let id = MatchId(NAVI_FAZE);
    s.app.source.put_player_stats(
        id,
        Some(vec![SeriesPlayerTotal {
            team_id: TeamId(NAVI),
            player_id: NAVI_PLAYER + 1,
            nickname: "Stand-in".into(),
            rating: 1.30,
            rating_version: "3.0".into(),
            maps_played: 2,
        }]),
    );
    s.app.source.finish(EventId(EVENT), id, "NAVI", (2, 0));
    s.app.clock.advance(Duration::hours(6));
    poller::tick(&s.app.state).await;
    s.app.clock.advance(Duration::minutes(30));
    poller::tick(&s.app.state).await;
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["my_mvp_result"], "void");
    assert_eq!(card["my_points"], 1);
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

// --- Overrides (#84) ----------------------------------------------------------------

#[tokio::test]
async fn a_result_override_sets_the_match_mvp_until_it_is_removed() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    s.predict(&s.bob, NAVI_FAZE, mvp(NAVI, FAZE_PLAYER)).await;
    s.predict(&s.oracle, NAVI_FAZE, json!({ "team_id": NAVI }))
        .await;
    // Match finishes on HLTV without series stats yet: MVP Picks stay pending.
    s.app
        .source
        .finish(EventId(EVENT), MatchId(NAVI_FAZE), "NAVI", (2, 1));
    s.app.clock.advance(Duration::hours(6));
    poller::tick(&s.app.state).await;
    assert_eq!(
        s.card(&s.alice, NAVI_FAZE).await["my_mvp_result"],
        "pending"
    );

    // League Admin sets the Match MVP (and score) through a `result` Override.
    let res = s
        .override_result(
            NAVI_FAZE,
            json!({
                "winner": NAVI,
                "score": { "team_a": 2, "team_b": 1 },
                "mvp_player_id": NAVI_PLAYER,
            }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let created = res.json();
    assert_eq!(created["mvp_player_id"], NAVI_PLAYER, "{created}");
    assert_eq!(created["mvp_nickname"], "Player 10", "{created}");

    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        card["mvp"],
        json!([{ "id": NAVI_PLAYER, "nickname": "Player 10", "rating": null }]),
        "{card}"
    );
    assert_eq!(card["my_mvp_result"], "correct");
    assert_eq!(card["my_points"], 2);
    assert_eq!(pick_of(&card, "bob").unwrap()["mvp_result"], "wrong");
    assert_eq!(pick_of(&card, "Oracle").unwrap()["mvp_result"], "missing");

    let alice_row = leaderboard_row_in(&s.alice, s.league, "alice").await;
    assert_eq!((alice_row["points"].clone(), alice_row["mvps"].clone()), (json!(2), json!(1)));
    let bob_row = leaderboard_row_in(&s.alice, s.league, "bob").await;
    assert_eq!((bob_row["points"].clone(), bob_row["mvps"].clone()), (json!(1), json!(0)));

    // History returns the MVP player and nickname.
    let history = s
        .bob
        .get(&format!("/api/leagues/{}/overrides", s.league))
        .await
        .json();
    let entry = &history["entries"][0];
    assert_eq!(entry["field"], "result", "{entry}");
    assert_eq!(entry["mvp_player_id"], NAVI_PLAYER, "{entry}");
    assert_eq!(entry["mvp_nickname"], "Player 10", "{entry}");
    assert_eq!(entry["author"]["nickname"], "alice");

    // Replacing the Override with a player from the losing side updates verdicts at once.
    let res = s
        .override_result(
            NAVI_FAZE,
            json!({ "winner": NAVI, "mvp_player_id": FAZE_PLAYER }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(res.json()["mvp_player_id"], FAZE_PLAYER);
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(
        card["mvp"],
        json!([{ "id": FAZE_PLAYER, "nickname": "Player 20", "rating": null }])
    );
    assert_eq!(card["my_mvp_result"], "wrong");
    assert_eq!(pick_of(&card, "bob").unwrap()["mvp_result"], "correct");
    assert_eq!(leaderboard_row_in(&s.alice, s.league, "bob").await["mvps"], 1);
    assert_eq!(leaderboard_row_in(&s.alice, s.league, "alice").await["mvps"], 0);

    // Removing the Override brings back HLTV's state (no stats yet -> pending).
    let res = s.delete_result_override(NAVI_FAZE).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(res.json()["mvp_player_id"], Value::Null);
    let card = s.card(&s.alice, NAVI_FAZE).await;
    assert_eq!(card["mvp"], Value::Null, "{card}");
    assert_eq!(card["my_mvp_result"], "pending");
    assert_eq!(leaderboard_row_in(&s.alice, s.league, "bob").await["mvps"], 0);
}

#[tokio::test]
async fn a_result_override_mvp_applies_in_its_league_only_and_its_removal_restores_hltv() {
    let s = setup().await;
    let res = s
        .bob
        .post(
            "/api/leagues",
            &json!({ "event_id": EVENT, "name": "Rivals" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let other = res.json()["id"].as_i64().unwrap();
    let token = res.json()["invite_token"].as_str().unwrap().to_string();
    let res = s
        .alice
        .post_empty(&format!("/api/invites/{token}/join"))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());

    s.announce_navi_faze().await;
    for league in [s.league, other] {
        let res = put_prediction(&s.bob, league, NAVI_FAZE, &mvp(NAVI, NAVI_PLAYER)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    }
    // HLTV finishes with Player 20 as MVP: bob's MVP Pick (Player 10) is wrong.
    let id = MatchId(NAVI_FAZE);
    s.app.source.put_player_stats(
        id,
        Some(vec![
            SeriesPlayerTotal {
                team_id: TeamId(NAVI),
                player_id: NAVI_PLAYER,
                nickname: "Player 10".into(),
                rating: 1.10,
                rating_version: "3.0".into(),
                maps_played: 2,
            },
            SeriesPlayerTotal {
                team_id: TeamId(FAZE),
                player_id: FAZE_PLAYER,
                nickname: "Player 20".into(),
                rating: 1.35,
                rating_version: "3.0".into(),
                maps_played: 2,
            },
        ]),
    );
    s.app.source.finish(EventId(EVENT), id, "NAVI", (2, 0));
    s.app.clock.advance(Duration::hours(6));
    poller::tick(&s.app.state).await;
    s.app.clock.advance(Duration::minutes(30));
    poller::tick(&s.app.state).await;

    let bob = &s.bob;
    let bob_in = |league: i64| async move {
        let card = card_in(bob, league, NAVI_FAZE).await.unwrap();
        let row = leaderboard_row_in(bob, league, "bob").await;
        (
            card["mvp"].clone(),
            card["my_mvp_result"].clone(),
            row["points"].clone(),
            row["mvps"].clone(),
        )
    };
    let hltv = (
        json!([{ "id": FAZE_PLAYER, "nickname": "Player 20", "rating": 1.35 }]),
        json!("wrong"),
        json!(1),
        json!(0),
    );
    assert_eq!(bob_in(s.league).await, hltv);
    assert_eq!(bob_in(other).await, hltv);

    // alice's League overrides Match MVP to Player 10.
    let res = s
        .override_result(
            NAVI_FAZE,
            json!({ "winner": NAVI, "mvp_player_id": NAVI_PLAYER }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(
        bob_in(s.league).await,
        (
            json!([{ "id": NAVI_PLAYER, "nickname": "Player 10", "rating": null }]),
            json!("correct"),
            json!(2),
            json!(1),
        )
    );
    // The other League still uses HLTV's result.
    assert_eq!(bob_in(other).await, hltv);

    // Removing the Override brings HLTV's MVP and Points back.
    let res = s.delete_result_override(NAVI_FAZE).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(bob_in(s.league).await, hltv);
}

#[tokio::test]
async fn a_void_result_override_has_no_mvp() {
    let s = setup().await;
    s.announce_navi_faze().await;
    s.predict(&s.bob, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;
    let id = MatchId(NAVI_FAZE);
    s.app.source.put_player_stats(
        id,
        Some(vec![SeriesPlayerTotal {
            team_id: TeamId(NAVI),
            player_id: NAVI_PLAYER,
            nickname: "Player 10".into(),
            rating: 1.35,
            rating_version: "3.0".into(),
            maps_played: 2,
        }]),
    );
    s.app.source.finish(EventId(EVENT), id, "NAVI", (2, 0));
    s.app.clock.advance(Duration::hours(6));
    poller::tick(&s.app.state).await;
    s.app.clock.advance(Duration::minutes(30));
    poller::tick(&s.app.state).await;
    assert_eq!(s.card(&s.bob, NAVI_FAZE).await["my_mvp_result"], "correct");

    let res = s.override_result(NAVI_FAZE, json!({ "void": true })).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    let entry = res.json();
    assert_eq!(entry["void"], true);
    assert_eq!(entry["mvp_player_id"], Value::Null);
    assert_eq!(entry["mvp_nickname"], Value::Null);
    let card = s.card(&s.bob, NAVI_FAZE).await;
    assert_eq!(card["mvp"], Value::Null, "{card}");
    assert_eq!(card["my_mvp_result"], "void");
    assert_eq!(card["my_points"], 0);
    let row = leaderboard_row_in(&s.bob, s.league, "bob").await;
    assert_eq!((row["points"].clone(), row["mvps"].clone()), (json!(0), json!(0)));

    // Removing the Void Override restores HLTV's MVP and Points.
    let res = s.delete_result_override(NAVI_FAZE).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.text());
    assert_eq!(s.card(&s.bob, NAVI_FAZE).await["my_mvp_result"], "correct");
    assert_eq!(leaderboard_row_in(&s.bob, s.league, "bob").await["mvps"], 1);
}

#[tokio::test]
async fn a_result_override_with_an_mvp_outside_the_lineups_or_on_void_is_refused() {
    let s = setup().await;
    // Before lineups are announced, any MVP player is refused.
    let res = s
        .override_result(
            NAVI_FAZE,
            json!({ "winner": NAVI, "mvp_player_id": NAVI_PLAYER }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.text());
    assert_eq!(res.error_code(), "override_invalid");

    s.app.source.put_lineups(
        MatchId(VITALITY_G2),
        vec![lineup(VITALITY, 30), lineup(G2, 40)],
    );
    s.announce_navi_faze().await;

    for body in [
        json!({ "winner": NAVI, "mvp_player_id": 999 }),
        json!({ "winner": NAVI, "mvp_player_id": 30 }),
        json!({ "winner": NAVI, "mvp_player_id": 0 }),
        json!({ "winner": NAVI, "mvp_player_id": -10 }),
        json!({ "winner": NAVI, "mvp_player_id": "10" }),
        json!({ "winner": NAVI, "mvp_player_id": 10.5 }),
        json!({ "winner": NAVI, "mvp_player_id": true }),
        json!({ "void": true, "mvp_player_id": NAVI_PLAYER }),
    ] {
        let res = s.override_result(NAVI_FAZE, body.clone()).await;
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

    // A Bo1 Match with announced lineups accepts an MVP Override.
    let res = s
        .override_result(
            VITALITY_G2,
            json!({ "winner": VITALITY, "mvp_player_id": 41 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());
    assert_eq!(res.json()["mvp_player_id"], 41);
    assert_eq!(res.json()["mvp_nickname"], "Player 41");
}

#[tokio::test]
async fn a_result_override_with_mvp_settles_and_archives_at_the_final() {
    let s = setup_with_final(true).await;
    s.announce_navi_faze().await;
    s.predict(&s.alice, NAVI_FAZE, mvp(NAVI, NAVI_PLAYER)).await;

    // HLTV has no stats: overriding the final with winner + MVP settles the
    // MVP Pick and archives the League at once.
    let res = s
        .override_result(
            NAVI_FAZE,
            json!({ "winner": NAVI, "mvp_player_id": NAVI_PLAYER }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.text());

    let league = s
        .alice
        .get(&format!("/api/leagues/{}", s.league))
        .await
        .json();
    assert!(league["archived_at"].is_string(), "{league}");
    let row = leaderboard_row_in(&s.alice, s.league, "alice").await;
    assert_eq!(
        (row["points"].clone(), row["playoff_points"].clone(), row["mvps"].clone()),
        (json!(2), json!(2), json!(1))
    );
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

    let card = card_in(&alice, league, 301).await.unwrap();
    assert_eq!(card["my_mvp_result"], "pending");
    app.clock.advance(Duration::hours(24));
    poller::tick(&app.state).await;

    let res = put_prediction(&alice, league, 301, &mvp(NAVI, NAVI_PLAYER + 1)).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.error_code(), "league_archived");
    let card = card_in(&alice, league, 301).await.unwrap();
    assert_eq!(card["my_mvp_player_id"], NAVI_PLAYER, "{card}");
    assert_eq!(card["my_mvp_result"], "void");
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
