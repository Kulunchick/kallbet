use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hltv_client::{
    DEFAULT_DAILY_BUDGET, DEFAULT_MIN_INTERVAL_SECS, GuardConfig, GuardError, GuardStore,
    GuardedClient, IosVersion, LogAlert, PathPolicy, StopRecord, StoreError, TokioPause,
    build_transport, match_page::parse_match_details,
};
use sqlx::SqlitePool;

use crate::domain::{MatchId, TeamId};
use crate::ports::{Clock, Lineup, LineupPlayer, MatchDetails, SeriesPlayerTotal, SourceError};

use super::BASE;

pub(crate) fn production_guard(
    db: SqlitePool,
    clock: Arc<dyn Clock>,
) -> Result<GuardedClient, String> {
    let ios = IosVersion::from_seed(clock.now().timestamp() as u64);
    let transport = build_transport(BASE, ios.major).map_err(|e| e.to_string())?;
    GuardedClient::new(
        GuardConfig {
            daily_budget: DEFAULT_DAILY_BUDGET,
            concurrency: 1,
            min_interval: Duration::from_secs(DEFAULT_MIN_INTERVAL_SECS),
            policy: PathPolicy::MatchesOnly,
            user_agent: ios.user_agent()?,
        },
        transport,
        Arc::new(SqliteGuardStore(db)),
        Arc::new(LogAlert),
        Arc::new(GuardClock(clock)),
        Arc::new(TokioPause),
    )
}

pub(super) async fn fetch(
    client: &GuardedClient,
    id: MatchId,
    clock: &dyn Clock,
) -> Result<MatchDetails, SourceError> {
    let page = client
        .fetch(&format!("{BASE}/matches/{id}/match"))
        .await
        .map_err(|error| match error {
            GuardError::Stopped(stop) => SourceError::Stopped(stop.to_string()),
            other => SourceError::Unavailable(other.to_string()),
        })?;
    match page.status {
        200 => {}
        404 => return Err(SourceError::NotFound),
        status => {
            return Err(SourceError::Unavailable(format!(
                "HLTV Match {id}: HTTP {status}"
            )));
        }
    }
    let expected_path = format!("{BASE}/matches/{id}/");
    if !page.final_url.starts_with(&expected_path) {
        return Err(SourceError::Parse(format!(
            "HLTV redirected Match {id} to a different page"
        )));
    }
    let details = parse_match_details(id.0, &page.final_url, clock.now(), &page.body)
        .map_err(|error| SourceError::Parse(error.to_string()))?;
    Ok(MatchDetails {
        lineups: details
            .lineups
            .into_iter()
            .map(|lineup| Lineup {
                team_id: TeamId(lineup.team_id),
                players: lineup
                    .players
                    .into_iter()
                    .map(|player| LineupPlayer {
                        id: player.player_id,
                        nickname: player.nickname,
                    })
                    .collect(),
            })
            .collect(),
        player_stats: details.series_totals.map(|stats| {
            stats
                .into_iter()
                .map(|player| SeriesPlayerTotal {
                    team_id: TeamId(player.team_id),
                    player_id: player.player_id,
                    nickname: player.nickname,
                    rating: player.rating,
                    rating_version: player.rating_version,
                    maps_played: player.maps_played,
                })
                .collect()
        }),
    })
}

struct GuardClock(Arc<dyn Clock>);

impl hltv_client::Clock for GuardClock {
    fn now(&self) -> DateTime<Utc> {
        self.0.now()
    }
}

struct SqliteGuardStore(SqlitePool);

fn store_error(error: sqlx::Error) -> StoreError {
    StoreError(error.to_string())
}

#[async_trait]
impl GuardStore for SqliteGuardStore {
    async fn open_stop(&self) -> Result<Option<StopRecord>, StoreError> {
        let row: Option<(DateTime<Utc>, String, u16, String, String)> = sqlx::query_as(
            "SELECT stopped_at, url, status, reason, body_sha256 FROM hltv_stops
             WHERE cleared_at IS NULL ORDER BY id LIMIT 1",
        )
        .fetch_optional(&self.0)
        .await
        .map_err(store_error)?;
        Ok(
            row.map(|(at, url, status, reason, body_sha256)| StopRecord {
                at,
                url,
                status,
                reason,
                body_sha256,
            }),
        )
    }

    async fn record_stop(&self, stop: &StopRecord) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO hltv_stops (stopped_at, url, status, reason, body_sha256)
             SELECT ?, ?, ?, ?, ? WHERE NOT EXISTS
                (SELECT 1 FROM hltv_stops WHERE cleared_at IS NULL)",
        )
        .bind(stop.at)
        .bind(&stop.url)
        .bind(stop.status)
        .bind(&stop.reason)
        .bind(&stop.body_sha256)
        .execute(&self.0)
        .await
        .map_err(store_error)?;
        Ok(())
    }

    async fn try_charge(&self, day: &str, limit: u32) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "INSERT INTO hltv_daily_requests (day, spent) SELECT ?, 1 WHERE ? > 0
             ON CONFLICT (day) DO UPDATE SET spent = spent + 1 WHERE spent < ?",
        )
        .bind(day)
        .bind(limit)
        .bind(limit)
        .execute(&self.0)
        .await
        .map_err(store_error)?;
        Ok(result.rows_affected() == 1)
    }

    async fn spent(&self, day: &str) -> Result<u32, StoreError> {
        sqlx::query_scalar("SELECT spent FROM hltv_daily_requests WHERE day = ?")
            .bind(day)
            .fetch_optional(&self.0)
            .await
            .map(|spent| spent.unwrap_or(0))
            .map_err(store_error)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use hltv_client::{HltvHttp, HttpResponse, TransportError};

    use super::*;

    #[derive(Default)]
    struct Blocked(AtomicUsize);

    #[async_trait]
    impl HltvHttp for Blocked {
        async fn get(&self, url: &str, _: &str) -> Result<HttpResponse, TransportError> {
            assert_eq!(url, "https://www.hltv.org/matches/101/match");
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(HttpResponse {
                status: 429,
                cf_mitigated: None,
                location: None,
                body: String::new(),
            })
        }
    }

    #[tokio::test]
    async fn a_guard_stop_is_returned_and_persists_between_clients() {
        let app = crate::testing::TestApp::new().await;
        let http = Arc::new(Blocked::default());
        let make_client = || {
            GuardedClient::new(
                GuardConfig {
                    daily_budget: DEFAULT_DAILY_BUDGET,
                    concurrency: 1,
                    min_interval: Duration::from_secs(DEFAULT_MIN_INTERVAL_SECS),
                    policy: PathPolicy::MatchesOnly,
                    user_agent: "test client".into(),
                },
                http.clone(),
                Arc::new(SqliteGuardStore(app.state.db.clone())),
                Arc::new(LogAlert),
                Arc::new(GuardClock(app.clock.clone())),
                Arc::new(TokioPause),
            )
            .unwrap()
        };
        for _ in 0..2 {
            let result = fetch(&make_client(), MatchId(101), app.clock.as_ref()).await;
            assert!(matches!(result, Err(SourceError::Stopped(_))), "{result:?}");
        }
        assert_eq!(http.0.load(Ordering::Relaxed), 1);
    }
}
