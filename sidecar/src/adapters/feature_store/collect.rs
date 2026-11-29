//! Incremental collectors of the feature store.
//!
//! - `collect_finished`: PandaScore finished Matches of every tier, newest
//!   first, until a page reaches the stored watermark (less an overlap for
//!   late corrections).
//! - `collect_hltv`: through an `HltvPageSource` (the shared impersonating
//!   client of ticket #68 in production, saved pages in tests): the weekly
//!   world ranking, the `/matches` listing (targets), pre-match views of
//!   upcoming Matches, and records of finished ones. The first challenge,
//!   403 or 429 stops all HLTV collection and the stop is persisted until
//!   the operator clears it (`clear_hltv_stop`). No retry, no evasion, and
//!   no odds are read from any page.
use super::hltv_pages::{
    linked_match_ids, listed_match_ids, parse_page, parse_ranking, started_at,
};
use super::records::{badges, end_of_day, finished_match, stored_record, week_entries};
use super::store::{SqliteFeatureStore, StoreError, StoredPage, Upsert};
use crate::adapters::hltv_research::parse::{is_cloudflare_challenge, parse_match_page};
use crate::forecaster_features::store::Timestamp;
use crate::team_names::team_key;
use serde_json::Value;
use tracing::{info, warn};

const HOUR: i64 = 3_600_000_000;
const DAY: i64 = 24 * HOUR;

#[derive(Debug, thiserror::Error)]
pub enum CollectError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("PandaScore: {0}")]
    PandaScore(String),
}

// ------------------------------------------------------------------ state

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectorState {
    pub last_run_at: Option<Timestamp>,
    pub watermark: Option<Timestamp>,
    pub stopped_at: Option<Timestamp>,
    pub stop_reason: Option<String>,
}

pub async fn state(
    store: &SqliteFeatureStore,
    collector: &str,
) -> Result<CollectorState, StoreError> {
    type Row = (Option<i64>, Option<i64>, Option<i64>, Option<String>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT last_run_at, watermark, stopped_at, stop_reason FROM fs_collector_state WHERE collector = ?",
    )
    .bind(collector)
    .fetch_optional(store.pool())
    .await?;
    Ok(
        row.map_or_else(CollectorState::default, |(l, w, s, r)| CollectorState {
            last_run_at: l,
            watermark: w,
            stopped_at: s,
            stop_reason: r,
        }),
    )
}

async fn save_state(
    store: &SqliteFeatureStore,
    collector: &str,
    s: &CollectorState,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO fs_collector_state(collector, last_run_at, watermark, stopped_at, stop_reason)
         VALUES(?,?,?,?,?) ON CONFLICT(collector) DO UPDATE SET last_run_at=excluded.last_run_at,
         watermark=excluded.watermark, stopped_at=excluded.stopped_at, stop_reason=excluded.stop_reason",
    )
    .bind(collector)
    .bind(s.last_run_at)
    .bind(s.watermark)
    .bind(s.stopped_at)
    .bind(&s.stop_reason)
    .execute(store.pool())
    .await?;
    Ok(())
}

// ------------------------------------------------------------------ PandaScore

/// Pages of PandaScore's finished CS2 Matches, newest finish first.
#[async_trait::async_trait]
pub trait PandaScoreSource: Send + Sync {
    /// Page `page` (from 1) of `/csgo/matches/past?sort=-end_at`.
    async fn past_matches(&self, page: u32) -> Result<Vec<Value>, CollectError>;
}

/// The PandaScore REST API. The token is only sent, never logged.
pub struct PandaScoreHttp {
    client: reqwest::Client,
    base: String,
    token: String,
    per_page: u32,
}
impl PandaScoreHttp {
    pub fn new(token: String) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("build reqwest client"),
            base: "https://api.pandascore.co".into(),
            token,
            per_page: 100,
        }
    }
}
#[async_trait::async_trait]
impl PandaScoreSource for PandaScoreHttp {
    async fn past_matches(&self, page: u32) -> Result<Vec<Value>, CollectError> {
        let response = self
            .client
            .get(format!(
                "{}/csgo/matches/past?sort=-end_at&page={page}&per_page={}",
                self.base, self.per_page
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|e| CollectError::PandaScore(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(CollectError::PandaScore(format!("HTTP {status}")));
        }
        response
            .json()
            .await
            .map_err(|e| CollectError::PandaScore(e.without_url().to_string()))
    }
}

#[derive(Debug, Clone)]
pub struct FinishedSettings {
    /// Minimum time between two runs.
    pub interval: Timestamp,
    /// How far behind the watermark a run still reads (late corrections).
    pub overlap: Timestamp,
    /// Page cap per run (a first run without watermark reads this many).
    pub max_pages: u32,
}
impl Default for FinishedSettings {
    fn default() -> Self {
        Self {
            interval: HOUR,
            overlap: 2 * DAY,
            max_pages: 20,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FinishedReport {
    pub skipped_not_due: bool,
    pub pages: u32,
    pub matches: Upsert,
    pub linked: u64,
}

pub const PANDASCORE: &str = "pandascore-finished";

pub async fn collect_finished(
    store: &SqliteFeatureStore,
    source: &dyn PandaScoreSource,
    now: Timestamp,
    settings: &FinishedSettings,
) -> Result<FinishedReport, CollectError> {
    let mut state = state(store, PANDASCORE).await?;
    let mut report = FinishedReport::default();
    if state
        .last_run_at
        .is_some_and(|last| now - last < settings.interval)
    {
        report.skipped_not_due = true;
        return Ok(report);
    }
    let floor = state.watermark.map(|w| w - settings.overlap);
    let mut newest = state.watermark;
    for page in 1..=settings.max_pages {
        let rows = source.past_matches(page).await?;
        report.pages += 1;
        if rows.is_empty() {
            break;
        }
        let parsed: Vec<_> = rows.iter().filter_map(finished_match).collect();
        newest = parsed
            .iter()
            .filter_map(|m| m.finished_at)
            .chain(newest)
            .max();
        report
            .matches
            .add_all(store.upsert_matches(&parsed, now).await?);
        let oldest = rows
            .iter()
            .filter_map(|r| r["end_at"].as_str()?.parse::<crate::Instant>().ok())
            .map(super::store::micros)
            .min();
        if floor.is_some_and(|f| oldest.is_none_or(|o| o < f)) {
            break;
        }
    }
    report.linked = store.link().await?;
    state.last_run_at = Some(now);
    state.watermark = newest;
    save_state(store, PANDASCORE, &state).await?;
    info!(
        pages = report.pages,
        new = report.matches.inserted,
        "PandaScore finished Matches collected"
    );
    Ok(report)
}

// ------------------------------------------------------------------ HLTV

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HltvFetchError {
    /// A challenge, 403 or 429: stop all HLTV requests.
    #[error("HLTV refused the request: {0}")]
    Stopped(String),
    /// The client's daily budget is spent: try again another day.
    #[error("HLTV request budget spent")]
    Budget,
    #[error("HLTV page not found")]
    NotFound,
    #[error("HLTV transport: {0}")]
    Transport(String),
}

/// HLTV pages by path (`/matches`, `/matches/<id>/<slug>`, `/ranking/teams`).
/// Production: the shared impersonating client of ticket #68 (budget,
/// concurrency and its own stop rule). Tests: saved pages.
#[async_trait::async_trait]
pub trait HltvPageSource: Send + Sync {
    async fn get(&self, path: &str) -> Result<String, HltvFetchError>;
}

#[derive(Debug, Clone)]
pub struct HltvSettings {
    /// Requests per run, at most.
    pub max_requests: u32,
    /// Minimum time between two listing reads.
    pub listing_interval: Timestamp,
    /// A ranking is read when the newest stored week is older than this,
    /// at most once per `ranking_retry`.
    pub ranking_age: Timestamp,
    pub ranking_retry: Timestamp,
    /// A pre-match view is refreshed this long before the start.
    pub pre_lead: Timestamp,
    /// A finished record is first tried this long after the start.
    pub record_delay: Timestamp,
    /// Tries of a page that is not finished yet before giving it up.
    pub max_attempts: i64,
}
impl Default for HltvSettings {
    fn default() -> Self {
        Self {
            max_requests: 40,
            listing_interval: 6 * HOUR,
            ranking_age: 7 * DAY,
            ranking_retry: DAY,
            pre_lead: 2 * HOUR,
            record_delay: 3 * HOUR,
            max_attempts: 8,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HltvReport {
    pub requests: u32,
    pub ranking_weeks: u32,
    pub targets_added: u64,
    pub pre_pages: u32,
    pub records: u32,
    pub abandoned: u32,
    /// Set when this run hit (or found) the stop rule.
    pub stopped: Option<String>,
    pub budget_spent: bool,
}

pub const HLTV: &str = "hltv";
const RANKING: &str = "hltv-ranking";
const LISTING: &str = "hltv-listing";

/// Clears a persisted HLTV stop (operator action).
pub async fn clear_hltv_stop(store: &SqliteFeatureStore) -> Result<bool, StoreError> {
    let mut s = state(store, HLTV).await?;
    let was = s.stopped_at.is_some();
    s.stopped_at = None;
    s.stop_reason = None;
    save_state(store, HLTV, &s).await?;
    Ok(was)
}

struct Guarded<'a> {
    source: &'a dyn HltvPageSource,
    store: &'a SqliteFeatureStore,
    now: Timestamp,
    report: &'a mut HltvReport,
    max: u32,
}
enum Fetch {
    Page(String),
    NotFound,
    Failed,
    /// Stop rule or budget: end the run.
    Halt,
}
impl Guarded<'_> {
    async fn get(&mut self, path: &str) -> Result<Fetch, StoreError> {
        if self.report.requests >= self.max {
            return Ok(Fetch::Halt);
        }
        if !(path == "/matches" || path.starts_with("/matches/") || path == "/ranking/teams") {
            warn!(
                path,
                "refusing an HLTV path outside /matches and /ranking/teams"
            );
            return Ok(Fetch::Failed);
        }
        self.report.requests += 1;
        let stop = match self.source.get(path).await {
            Ok(body) if is_cloudflare_challenge(200, None, &body) => "challenge page".to_owned(),
            Ok(body) => return Ok(Fetch::Page(body)),
            Err(HltvFetchError::Stopped(reason)) => reason,
            Err(HltvFetchError::Budget) => {
                self.report.budget_spent = true;
                return Ok(Fetch::Halt);
            }
            Err(HltvFetchError::NotFound) => return Ok(Fetch::NotFound),
            Err(e @ HltvFetchError::Transport(_)) => {
                warn!(path, error = %e, "HLTV page not read");
                return Ok(Fetch::Failed);
            }
        };
        let mut s = state(self.store, HLTV).await?;
        s.stopped_at = Some(self.now);
        s.stop_reason = Some(format!("{path}: {stop}"));
        save_state(self.store, HLTV, &s).await?;
        tracing::error!(path, reason = %stop, "HLTV stop rule: all HLTV collection stopped until the operator clears it");
        self.report.stopped = s.stop_reason;
        Ok(Fetch::Halt)
    }
}

fn lan_of(pre: &Value) -> Option<bool> {
    let format = pre["notes"]["format"].as_str()?.to_ascii_lowercase();
    if format.contains("(lan)") {
        Some(true)
    } else if format.contains("(online)") {
        Some(false)
    } else {
        None
    }
}

async fn add_targets(
    store: &SqliteFeatureStore,
    ids: &[i64],
    source: &str,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let mut added = 0;
    let mut tx = store.pool().begin().await?;
    for id in ids {
        let done = sqlx::query(
            "INSERT INTO fs_hltv_targets(hltv_match_id, source, discovered_at, due_at)
             SELECT ?1, ?2, ?3, ?3 WHERE NOT EXISTS (SELECT 1 FROM fs_hltv_records WHERE hltv_match_id = ?1)
             ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(source)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        added += done.rows_affected();
    }
    tx.commit().await?;
    Ok(added)
}

pub async fn collect_hltv(
    store: &SqliteFeatureStore,
    source: &dyn HltvPageSource,
    now: Timestamp,
    settings: &HltvSettings,
) -> Result<HltvReport, CollectError> {
    let mut report = HltvReport::default();
    let stop = state(store, HLTV).await?;
    if let Some(reason) = stop.stop_reason.filter(|_| stop.stopped_at.is_some()) {
        warn!(%reason, "HLTV collection is stopped; clear the stop to resume");
        report.stopped = Some(reason);
        return Ok(report);
    }
    let mut http = Guarded {
        source,
        store,
        now,
        report: &mut report,
        max: settings.max_requests,
    };

    // The weekly world ranking.
    let newest: Option<i64> =
        sqlx::query_scalar("SELECT max(finished_at) FROM fs_hltv_ranking_weeks")
            .fetch_one(store.pool())
            .await
            .map_err(StoreError::from)?;
    let mut ranking = state(store, RANKING).await?;
    if newest.is_none_or(|w| now - w > settings.ranking_age)
        && ranking
            .last_run_at
            .is_none_or(|l| now - l >= settings.ranking_retry)
    {
        match http.get("/ranking/teams").await? {
            Fetch::Halt => return Ok(report),
            Fetch::Page(html) => match parse_ranking(&html) {
                Ok(page) => {
                    if let Some(known) = end_of_day(&page.date) {
                        store
                            .upsert_ranking_week(&page.date, known, &week_entries(&page), now)
                            .await?;
                        http.report.ranking_weeks += 1;
                    }
                }
                Err(e) => warn!(error = %e, "HLTV ranking page not parsed"),
            },
            Fetch::NotFound | Fetch::Failed => {}
        }
        ranking.last_run_at = Some(now);
        save_state(store, RANKING, &ranking).await?;
    }

    // Targets from the listing.
    let mut listing = state(store, LISTING).await?;
    if listing
        .last_run_at
        .is_none_or(|l| now - l >= settings.listing_interval)
    {
        match http.get("/matches").await? {
            Fetch::Halt => return Ok(report),
            Fetch::Page(html) => {
                http.report.targets_added +=
                    add_targets(store, &listed_match_ids(&html), "listing", now).await?;
            }
            Fetch::NotFound | Fetch::Failed => {}
        }
        listing.last_run_at = Some(now);
        save_state(store, LISTING, &listing).await?;
    }

    // Due targets: a pre-match view before the start, the record after it.
    let due: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT hltv_match_id, attempts FROM fs_hltv_targets
         WHERE done_at IS NULL AND due_at <= ? ORDER BY due_at, hltv_match_id",
    )
    .bind(now)
    .fetch_all(store.pool())
    .await
    .map_err(StoreError::from)?;
    for (hid, attempts) in due {
        let path = format!("/matches/{hid}/match");
        let html = match http.get(&path).await? {
            Fetch::Halt => break,
            Fetch::Page(html) => html,
            Fetch::NotFound => {
                finish_target(store, hid, now).await?;
                continue;
            }
            Fetch::Failed => {
                retry_target(store, hid, now + HOUR, attempts + 1).await?;
                continue;
            }
        };
        let page = parse_page(&html);
        let start = started_at(&html);
        let fetched = chrono::DateTime::from_timestamp_micros(now).unwrap_or_default();
        match parse_match_page(hid, &format!("https://www.hltv.org{path}"), fetched, &html) {
            Ok(rec) => {
                let record = stored_record(&rec, Some(&page));
                store.upsert_records(&[(record.clone(), now)]).await?;
                store.link().await?;
                if let Some(keys) = store.linked_keys(hid).await? {
                    store
                        .upsert_badges(&badges(&record, Some(&page), &keys), now)
                        .await?;
                }
                http.report.targets_added +=
                    add_targets(store, &linked_match_ids(&page["pre"]), "linked", now).await?;
                finish_target(store, hid, now).await?;
                http.report.records += 1;
            }
            Err(_) if start.is_some_and(|s| now < s) => {
                // Upcoming: keep this pre-match view, observable from now.
                let pre = &page["pre"];
                let teams = pre["teams"].as_array().filter(|t| t.len() == 2);
                if let Some(teams) = teams {
                    let side =
                        |i: usize| teams[i]["name"].as_str().map(team_key).unwrap_or_default();
                    let view = StoredPage {
                        hltv_match_id: hid,
                        finished_at: now,
                        match_id: None,
                        team_keys: [side(0), side(1)],
                        team_ids: [teams[0]["id"].as_i64(), teams[1]["id"].as_i64()],
                        started_at: start,
                        lan: lan_of(pre),
                        details: Some(pre.clone()),
                        projected: false,
                    };
                    store.upsert_pages(&[view], now).await?;
                    http.report.pre_pages += 1;
                }
                let s = start.unwrap_or(now);
                let next = if s - settings.pre_lead > now {
                    s - settings.pre_lead
                } else {
                    s + settings.record_delay
                };
                sqlx::query("UPDATE fs_hltv_targets SET pre_fetched_at = ?, due_at = ? WHERE hltv_match_id = ?")
                    .bind(now)
                    .bind(next)
                    .bind(hid)
                    .execute(store.pool())
                    .await
                    .map_err(StoreError::from)?;
            }
            Err(_) if attempts + 1 >= settings.max_attempts => {
                finish_target(store, hid, now).await?;
                http.report.abandoned += 1;
            }
            Err(_) => retry_target(store, hid, now + settings.record_delay, attempts + 1).await?,
        }
    }
    store.link().await?;
    Ok(report)
}

async fn finish_target(
    store: &SqliteFeatureStore,
    hid: i64,
    now: Timestamp,
) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE fs_hltv_targets SET done_at = ?, attempts = attempts + 1 WHERE hltv_match_id = ?",
    )
    .bind(now)
    .bind(hid)
    .execute(store.pool())
    .await?;
    Ok(())
}

async fn retry_target(
    store: &SqliteFeatureStore,
    hid: i64,
    due: Timestamp,
    attempts: i64,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE fs_hltv_targets SET due_at = ?, attempts = ? WHERE hltv_match_id = ?")
        .bind(due)
        .bind(attempts)
        .bind(hid)
        .execute(store.pool())
        .await?;
    Ok(())
}
