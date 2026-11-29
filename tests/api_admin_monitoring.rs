//! Ticket #75 (spec #67, item 9): the operator's monitoring endpoint. The
//! sidecar pushes its report with the Bot secret; only the Users listed in
//! `KALLBET_OPERATOR_USER_IDS` read it.

use axum::http::StatusCode;
use kallbet::testing::{TEST_BOT_SECRET, TestApp};
use serde_json::json;

async fn app_with_operator() -> (TestApp, kallbet::testing::TestClient) {
    // The first User created gets id 1.
    let app = TestApp::builder()
        .config(|c| c.operator_user_ids = vec![1])
        .build()
        .await;
    let operator = app.user("operator").await;
    assert_eq!(operator.get("/api/me").await.json()["id"], 1);
    (app, operator)
}

fn report() -> serde_json::Value {
    json!({
        "generated_at": "2026-11-29T12:00:00Z",
        "forecaster": {"rolling_30d": [], "all_time": []},
        "health": {"hltv": {"state": "active"}, "collectors": [], "feature_store": []},
    })
}

#[tokio::test]
async fn the_operator_sees_the_latest_report_the_sidecar_pushed() {
    let (app, operator) = app_with_operator().await;

    let empty = operator.get("/api/admin/monitoring").await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.json(), json!({"received_at": null, "report": null}));

    let sidecar = app.bearer(TEST_BOT_SECRET);
    let pushed = sidecar.put("/api/ops/monitoring", &report()).await;
    assert_eq!(pushed.status, StatusCode::NO_CONTENT);

    let seen = operator.get("/api/admin/monitoring").await.json();
    assert_eq!(seen["report"], report());
    assert!(seen["received_at"].is_string());

    // A newer push replaces the report.
    let newer = json!({"generated_at": "2026-11-29T12:10:00Z"});
    sidecar.put("/api/ops/monitoring", &newer).await;
    assert_eq!(operator.get("/api/admin/monitoring").await.json()["report"], newer);
}

#[tokio::test]
async fn nobody_but_an_operator_reads_it() {
    let (app, _operator) = app_with_operator().await;
    app.bearer(TEST_BOT_SECRET).put("/api/ops/monitoring", &report()).await;

    let member = app.user("member").await;
    let res = member.get("/api/admin/monitoring").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.error_code(), "forbidden");
    assert!(!res.text().contains("collectors"));

    let anonymous = app.anonymous().get("/api/admin/monitoring").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    // Even a Bot User, which can be on no list unless its id is put there.
    let bot = app.bot("some-bot", "Some Bot").await;
    assert_eq!(bot.get("/api/admin/monitoring").await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn without_operators_configured_nobody_can_open_it() {
    let app = TestApp::new().await;
    let alice = app.user("alice").await;
    assert_eq!(alice.get("/api/admin/monitoring").await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn only_the_sidecar_with_the_bot_secret_can_push() {
    let (app, operator) = app_with_operator().await;

    let anonymous = app.anonymous().put("/api/ops/monitoring", &report()).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let wrong = app.bearer("not-the-secret").put("/api/ops/monitoring", &report()).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    // Not even an operator's session or a Bot User's token.
    let session = operator.put("/api/ops/monitoring", &report()).await;
    assert_eq!(session.status, StatusCode::UNAUTHORIZED);
    let bot = app.bot("some-bot", "Some Bot").await;
    assert_eq!(bot.put("/api/ops/monitoring", &report()).await.status, StatusCode::UNAUTHORIZED);

    let sidecar = app.bearer(TEST_BOT_SECRET);
    assert_eq!(
        sidecar.put("/api/ops/monitoring", &json!([1, 2])).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        operator.get("/api/admin/monitoring").await.json(),
        json!({"received_at": null, "report": null}),
        "nothing was stored by the refused pushes"
    );
}

#[tokio::test]
async fn pushing_is_unavailable_without_a_configured_secret() {
    let app = TestApp::builder().config(|c| c.bot_secret = None).build().await;
    let res = app.bearer(TEST_BOT_SECRET).put("/api/ops/monitoring", &report()).await;
    assert_eq!(res.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(res.error_code(), "bot_auth_unavailable");
}
