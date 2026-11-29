//! Operator API (ticket #75, spec #67 item 9).
//!
//! - `PUT /api/ops/monitoring`: the sidecar pushes its monitoring report
//!   (`Authorization: Bearer <KALLBET_BOT_SECRET>`). 503 `bot_auth_unavailable`
//!   without a configured secret, 401 `unauthorized` for a wrong one, 400
//!   `invalid_body` unless the body is a JSON object.
//! - `GET /api/admin/monitoring`: the latest report for an operator, a User
//!   listed in `KALLBET_OPERATOR_USER_IDS`: `{received_at, report}` (both
//!   `null` before the first push). 401 without a session, 403 `forbidden` for
//!   any other User. The report is aggregates: models, Matches, collectors.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::auth::{CurrentUser, bot};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::store::ops;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ops/monitoring", put(push_monitoring))
        .route("/admin/monitoring", get(monitoring))
}

async fn push_monitoring(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let secret = state.config.bot_secret.as_deref().ok_or(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "bot_auth_unavailable",
    ))?;
    if !bot::bearer(&headers).is_some_and(|presented| bot::is_secret(presented, secret)) {
        return Err(ApiError::unauthorized());
    }
    let report = std::str::from_utf8(&body)
        .ok()
        .filter(|text| text.trim_start().starts_with('{'))
        .filter(|text| serde_json::from_str::<serde_json::Value>(text).is_ok())
        .ok_or(ApiError::bad_request("invalid_body"))?;
    ops::save_monitoring(&state.db, report, state.clock.now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct Monitoring {
    received_at: Option<DateTime<Utc>>,
    report: Option<serde_json::Value>,
}

async fn monitoring(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
) -> ApiResult<Json<Monitoring>> {
    if !state.config.operator_user_ids.contains(&user.id.0) {
        return Err(ApiError::forbidden());
    }
    let latest = ops::monitoring(&state.db).await?;
    Ok(Json(match latest {
        Some((report, received_at)) => Monitoring {
            received_at: Some(received_at),
            report: Some(serde_json::from_str(&report).map_err(ApiError::internal)?),
        },
        None => Monitoring {
            received_at: None,
            report: None,
        },
    }))
}
