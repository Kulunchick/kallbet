use axum::http::StatusCode;
use chrono::Duration;
use kallbet::domain::{DataSourceKind, EventId, MatchId, StageKind, TeamId};
use kallbet::poller;
use kallbet::ports::{Clock, Lineup, LineupPlayer, MatchSource, SeriesPlayerTotal, SourceError};
use kallbet::sources::fallback::{FallbackSettings, FallbackSource};
use kallbet::testing::{EventSnapshotBuilder, ExternalFake, ScriptedSource, TestApp, TestClient};
use serde_json::{Value, json};

const EVENT: EventId = EventId(7148);
const GAME: MatchId = MatchId(101);

async fn card(client: &TestClient, league: i64, id: MatchId) -> Value {
    let response = client.get(&format!("/api/leagues/{league}/matches")).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.json()["stages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|stage| stage["groups"].as_array().unwrap())
        .flat_map(|group| group["matches"].as_array().unwrap())
        .find(|card| card["id"] == id.0)
        .unwrap()
        .clone()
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

async fn league(app: &TestApp, until: Duration) -> (TestClient, i64) {
    let now = app.clock.now();
    let mut snapshot = EventSnapshotBuilder::new(EVENT.0, "Test Major")
        .stage(StageKind::Swiss, "Stage 1")
        .swiss_match(GAME.0, (1, 0, 0), "NAVI", "FaZe", now + until)
        .swiss_match(102, (1, 0, 0), "NAVI", "FaZe", now + until)
        .swiss_match(103, (1, 0, 0), "NAVI", "FaZe", now + until)
        .build(now);
    snapshot.matches[1].team_b = None;
    snapshot.matches[2].id = MatchId(-1);
    app.source.put_event(snapshot);
    let member = app.user("alice").await;
    let response = member
        .post(
            "/api/leagues",
            &json!({ "event_id": EVENT.0, "name": "Friends" }),
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    (member, response.json()["id"].as_i64().unwrap())
}

#[tokio::test]
async fn lineups_follow_the_match_details_cadence() {
    let app = TestApp::new().await;
    let (member, league) = league(&app, Duration::hours(24) + Duration::minutes(1)).await;
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 0);

    app.clock.advance(Duration::minutes(1));
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 1);
    assert_eq!(
        card(&member, league, GAME).await.get("lineups"),
        Some(&Value::Null)
    );
    assert_eq!(app.source.fetch_match_details_calls(MatchId(102)), 0);
    assert_eq!(app.source.fetch_match_details_calls(MatchId(-1)), 0);

    app.source
        .put_lineups(GAME, vec![lineup(2, 20), lineup(1, 10)]);
    app.clock.advance(Duration::hours(4) - Duration::minutes(1));
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 1);
    app.clock.advance(Duration::minutes(1));
    poller::tick(&app.state).await;
    let lineups = &card(&member, league, GAME).await["lineups"];
    assert_eq!(
        lineups["team_a"][0],
        json!({"id": 10, "nickname": "Player 10"})
    );
    assert_eq!(lineups["team_b"].as_array().unwrap().len(), 5);

    assert_eq!(app.source.fetch_match_details_calls(GAME), 2);
    app.clock
        .advance(Duration::hours(18) + Duration::minutes(44));
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 2);
    app.clock.advance(Duration::minutes(1));
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 3);
    app.source
        .put_lineups(GAME, vec![lineup(1, 30), lineup(2, 20)]);
    app.clock.advance(Duration::hours(1));
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 4);
    assert_eq!(
        card(&member, league, GAME).await["lineups"]["team_a"][0]["id"],
        30
    );
    app.clock.advance(Duration::hours(1));
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 4);
}

#[tokio::test]
async fn stopped_details_leave_event_polling_running_and_resume_when_cleared() {
    let app = TestApp::new().await;
    let (member, league) = league(&app, Duration::hours(2)).await;
    app.source
        .fail_match_details_with(SourceError::Stopped("challenge".into()));
    let now = app.clock.now();
    app.source.put_event(
        EventSnapshotBuilder::new(EVENT.0, "Test Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(GAME.0, (1, 0, 0), "NAVI", "FaZe", now + Duration::hours(2))
            .swiss_match(104, (1, 0, 0), "NAVI", "G2", now + Duration::hours(3))
            .build(now),
    );
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_match_details_calls(GAME), 1);
    assert_eq!(app.source.fetch_match_details_calls(MatchId(104)), 0);
    assert!(card(&member, league, GAME).await["lineups"].is_null());

    app.clock.advance(Duration::minutes(5));
    let calls = app.source.fetch_event_calls(EVENT);
    poller::tick(&app.state).await;
    assert_eq!(app.source.fetch_event_calls(EVENT), calls + 1);
    assert_eq!(app.source.fetch_match_details_calls(MatchId(104)), 0);
    assert!(card(&member, league, GAME).await["lineups"].is_null());

    app.source.recover_match_details();
    app.source
        .put_lineups(GAME, vec![lineup(1, 10), lineup(2, 20)]);
    poller::tick(&app.state).await;
    assert_eq!(
        card(&member, league, GAME).await["lineups"]["team_a"][0]["id"],
        10
    );
}

#[tokio::test]
async fn lineup_rows_follow_a_rekeyed_match_and_team() {
    let app = TestApp::new().await;
    let (member, league) = league(&app, Duration::hours(2)).await;
    poller::tick(&app.state).await;
    // The collector skips local Matches. Seed via the store to exercise adoption.
    let local = MatchId(-1);
    let adopted = MatchId(200);
    let mut tx = app.state.db.begin().await.unwrap();
    kallbet::store::match_details::replace_lineups(&mut tx, local, &[lineup(1, 10), lineup(2, 20)])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        card(&member, league, local).await["lineups"]["team_a"][0]["id"],
        10
    );
    kallbet::store::external_ids::rekey_match(&app.state.db, local, adopted)
        .await
        .unwrap();
    kallbet::store::external_ids::rekey_team(&app.state.db, TeamId(1), TeamId(100))
        .await
        .unwrap();
    let card = card(&member, league, adopted).await;
    assert_eq!(card["team_a"]["id"], 100);
    assert_eq!(card["lineups"]["team_a"][0]["id"], 10);
    assert_eq!(card["lineups"]["team_b"][0]["id"], 20);
}

#[tokio::test]
async fn fallback_chain_returns_only_hltv_details() {
    use std::sync::Arc;

    let app = TestApp::new().await;
    let hltv = Arc::new(ScriptedSource::new());
    let panda = Arc::new(ScriptedSource::of(DataSourceKind::PandaScore));
    panda.put_lineups(GAME, vec![lineup(1, 50), lineup(2, 60)]);
    assert_eq!(
        panda.fetch_match_details(GAME).await,
        Err(SourceError::NotConfigured)
    );
    let chain = FallbackSource::new(
        app.state.db.clone(),
        app.clock.clone(),
        FallbackSettings::default(),
    )
    .with_fallback(Arc::new(ExternalFake::new(panda)));
    assert_eq!(
        chain.fetch_match_details(GAME).await,
        Err(SourceError::NotConfigured)
    );
    let chain = chain.with_primary(hltv.clone());
    let lineups = vec![lineup(1, 10), lineup(2, 20)];
    let stats = vec![SeriesPlayerTotal {
        team_id: TeamId(1),
        player_id: 10,
        nickname: "Player 10".into(),
        rating: 1.50,
        rating_version: "3.0".into(),
        maps_played: 2,
    }];
    hltv.put_lineups(GAME, lineups.clone());
    hltv.put_player_stats(GAME, Some(stats.clone()));
    let details = chain.fetch_match_details(GAME).await.unwrap();
    assert_eq!(details.lineups, lineups);
    assert_eq!(details.player_stats, Some(stats));
    hltv.fail_match_details_with(SourceError::Stopped("challenge".into()));
    assert!(matches!(
        chain.fetch_match_details(GAME).await,
        Err(SourceError::Stopped(_))
    ));
}

#[tokio::test]
async fn detail_passes_skip_old_finishes_and_prioritize_four_due_pages() {
    let app = TestApp::new().await;
    let now = app.clock.now();
    let mut event =
        EventSnapshotBuilder::new(EVENT.0, "Test Major").stage(StageKind::Swiss, "Stage 1");
    for id in 101..=173 {
        event = event.swiss_match(id, (1, 0, 0), "NAVI", "FaZe", now + Duration::hours(2));
    }
    let snapshot = event.build(now);
    app.source.put_event(snapshot.clone());
    let member = app.user("alice").await;
    let response = member
        .post(
            "/api/leagues",
            &json!({"event_id": EVENT.0, "name": "Friends"}),
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    let db = &app.state.db;
    {
        let mut conn = db.acquire().await.unwrap();
        kallbet::store::events::save_snapshot(&mut conn, &snapshot, now)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE matches SET status = 'finished', finished_at = ?, scheduled_start = ? WHERE id >= 108")
        .bind(now)
        .bind(now - Duration::hours(37))
        .execute(db).await.unwrap();
    // Actual Start takes precedence even if the Scheduled Start is recent.
    sqlx::query("UPDATE matches SET scheduled_start = ?, actual_start = ? WHERE id = 108")
        .bind(now)
        .bind(now - Duration::hours(37))
        .execute(db)
        .await
        .unwrap();
    sqlx::query("UPDATE matches SET status = 'finished', finished_at = ?, scheduled_start = ? WHERE id IN (101, 102)")
        .bind(now - Duration::hours(1))
        .bind(now - Duration::hours(3))
        .execute(db).await.unwrap();
    sqlx::query("INSERT INTO match_detail_polls (match_id, lineups_polled_at, lineups_polled_after_lock) VALUES (101, ?, 1), (102, ?, 1)")
        .bind(now).bind(now).execute(db).await.unwrap();
    for (id, minutes) in [(105, 0), (106, 45), (107, 46)] {
        sqlx::query("UPDATE matches SET scheduled_start = ? WHERE id = ?")
            .bind(now + Duration::minutes(minutes))
            .bind(id)
            .execute(db)
            .await
            .unwrap();
    }

    let counts = || {
        (101..=173)
            .filter(|&id| app.source.fetch_match_details_calls(MatchId(id)) != 0)
            .collect::<Vec<_>>()
    };
    poller::match_details::step(&app.state).await.unwrap();
    assert_eq!(counts(), [103, 105, 106, 107]);
    poller::match_details::step(&app.state).await.unwrap();
    assert_eq!(counts(), [101, 102, 103, 104, 105, 106, 107]);
    for id in 101..=107 {
        assert_eq!(app.source.fetch_match_details_calls(MatchId(id)), 1);
    }
}
