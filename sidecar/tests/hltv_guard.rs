//! Ticket #68: the sidecar's HLTV scheduler over the shared `hltv-client`:
//! settings, the stop and budget persisted in the SQLite file across restarts,
//! the operator's clear command, and the scheduler end to end on a scripted
//! transport. No network.

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use hltv_client::{
    GuardError, GuardStore, HltvHttp, HttpResponse, IosVersion, Page, PageSink, Pause,
    StopAlert, StopRecord, TransportError,
};
use kallbet_ai::{
    Clock, Instant,
    adapters::hltv::{
        HltvScheduler, HltvSettings, SqliteGuardStore,
        cli::{self, Action, Options},
    },
};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

struct FixedClock(Mutex<Instant>);
impl Clock for FixedClock {
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
}
fn clock() -> Arc<FixedClock> {
    Arc::new(FixedClock(Mutex::new(
        Utc.with_ymd_and_hms(2026, 11, 29, 12, 0, 0).unwrap(),
    )))
}

struct NoPause;
#[async_trait]
impl Pause for NoPause {
    async fn sleep(&self, _: Duration) {}
}

/// 200 for every URL except the scripted ones.
#[derive(Default)]
struct Scripted {
    statuses: HashMap<String, u16>,
    calls: Mutex<Vec<String>>,
}
#[async_trait]
impl HltvHttp for Scripted {
    async fn get(&self, url: &str, _ua: &str) -> Result<HttpResponse, TransportError> {
        self.calls.lock().unwrap().push(url.into());
        Ok(HttpResponse {
            status: self.statuses.get(url).copied().unwrap_or(200),
            cf_mitigated: None,
            location: None,
            body: "<html>ok</html>".into(),
        })
    }
}

#[derive(Default)]
struct Alerts(Mutex<Vec<StopRecord>>);
#[async_trait]
impl StopAlert for Alerts {
    async fn stopped(&self, stop: &StopRecord) {
        self.0.lock().unwrap().push(stop.clone());
    }
}

#[derive(Default)]
struct Pages(Mutex<Vec<String>>);
#[async_trait]
impl PageSink<u32> for Pages {
    async fn page(&self, _: &u32, page: Page) {
        self.0.lock().unwrap().push(page.final_url);
    }
}

fn settings(budget: u32) -> HltvSettings {
    HltvSettings {
        enabled: true,
        daily_budget: budget,
        ..HltvSettings::default()
    }
}

fn scheduler(
    settings: &HltvSettings,
    http: Arc<Scripted>,
    store: SqliteGuardStore,
    alerts: Arc<Alerts>,
    clock: Arc<FixedClock>,
) -> HltvScheduler {
    HltvScheduler::new(
        settings,
        IosVersion { major: 17, minor: 2, patch: 1 },
        http,
        Arc::new(store),
        alerts,
        clock,
        Arc::new(NoPause),
    )
    .unwrap()
}

fn url(i: u32) -> String {
    format!("https://www.hltv.org/matches/{i}/x")
}
fn jobs(n: u32) -> Vec<(String, u32)> {
    (1..=n).map(|i| (url(i), i)).collect()
}

async fn cli_run(db: &Path, action: Action, clock: &FixedClock) -> String {
    let store = SqliteGuardStore::open(db).await.unwrap();
    cli::run_with(
        &Options {
            action,
            db: Some(db.into()),
        },
        &store,
        &settings(400),
        clock,
    )
    .await
    .unwrap()
}

#[test]
fn settings_default_off_and_bounded() {
    let none = |_: &str| None;
    let s = HltvSettings::from_lookup(&none).unwrap();
    assert_eq!(s, HltvSettings::default());
    assert!(!s.enabled);
    assert_eq!((s.daily_budget, s.concurrency, s.min_interval.as_secs()), (400, 1, 9));

    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    };
    let s = HltvSettings::from_lookup(&env(&[
        ("SIDECAR_HLTV_ENABLED", "true"),
        ("SIDECAR_HLTV_DAILY_BUDGET", "250"),
        ("SIDECAR_HLTV_CONCURRENCY", "2"),
        ("SIDECAR_HLTV_MIN_INTERVAL_SECONDS", "12"),
        ("SIDECAR_HLTV_IOS_VERSION", "16.4.2"),
    ]))
    .unwrap();
    assert!(s.enabled);
    assert_eq!((s.daily_budget, s.concurrency, s.min_interval.as_secs()), (250, 2, 12));
    assert_eq!(s.ios_version, Some(IosVersion { major: 16, minor: 4, patch: 2 }));

    for bad in [
        &[("SIDECAR_HLTV_MIN_INTERVAL_SECONDS", "3")][..],
        &[("SIDECAR_HLTV_CONCURRENCY", "0")],
        &[("SIDECAR_HLTV_CONCURRENCY", "5")],
        &[("SIDECAR_HLTV_DAILY_BUDGET", "-1")],
        &[("SIDECAR_HLTV_ENABLED", "yes")],
        &[("SIDECAR_HLTV_IOS_VERSION", "18.0.0")],
    ] {
        assert!(HltvSettings::from_lookup(&env(bad)).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn the_stop_survives_a_restart_until_the_operator_clears_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sidecar.db");
    let clock = clock();
    let alerts = Arc::new(Alerts::default());

    // First process: the third page answers 403.
    let http = Arc::new(Scripted {
        statuses: HashMap::from([(url(3), 403)]),
        ..Default::default()
    });
    let first = scheduler(
        &settings(400),
        http.clone(),
        SqliteGuardStore::open(&db).await.unwrap(),
        alerts.clone(),
        clock.clone(),
    );
    let pages = Arc::new(Pages::default());
    let report = first.run(jobs(5), pages.clone()).await;
    assert_eq!(pages.0.lock().unwrap().clone(), vec![url(1), url(2)]);
    let stop = report.stopped.expect("stopped");
    assert_eq!((stop.status, stop.url.as_str()), (403, url(3).as_str()));
    assert_eq!(alerts.0.lock().unwrap().len(), 1);
    drop(first);

    // Restart: a new store over the same file, a fresh transport. Nothing is sent.
    let http2 = Arc::new(Scripted::default());
    let second = scheduler(
        &settings(400),
        http2.clone(),
        SqliteGuardStore::open(&db).await.unwrap(),
        alerts.clone(),
        clock.clone(),
    );
    match second.client().fetch(&url(4)).await {
        Err(GuardError::Stopped(s)) => assert_eq!(s, stop),
        other => panic!("expected the persisted stop, got {other:?}"),
    }
    assert!(http2.calls.lock().unwrap().is_empty());
    assert_eq!(second.status().await.unwrap().stop, Some(stop.clone()));
    let status = cli_run(&db, Action::Status, &clock).await;
    assert!(status.contains("STOPPED") && status.contains("HTTP 403"), "{status}");
    assert!(status.contains("kallbet-ai hltv clear-stop"), "{status}");
    assert!(status.contains("requests 2026-11-29: 3/400"), "{status}");

    // The operator clears it; the running scheduler resumes.
    let cleared = cli_run(
        &db,
        Action::ClearStop {
            note: "checked access".into(),
        },
        &clock,
    )
    .await;
    assert!(cleared.contains("cleared 1 stop"), "{cleared}");
    assert_eq!(second.client().fetch(&url(4)).await.unwrap().status, 200);
    assert_eq!(cli_run(&db, Action::Status, &clock).await.lines().next(), Some("hltv: not stopped"));
    let history = cli_run(&db, Action::Stops, &clock).await;
    assert!(history.contains("#1 HLTV collection stopped") && history.contains("(checked access)"), "{history}");
    assert_eq!(
        cli_run(&db, Action::ClearStop { note: "again".into() }, &clock).await,
        "hltv: no open stop"
    );
    assert_eq!(alerts.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn the_budget_is_persisted_and_atomic() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sidecar.db");
    let store = SqliteGuardStore::open(&db).await.unwrap();
    assert!(store.try_charge("2026-11-29", 2).await.unwrap());
    assert!(store.try_charge("2026-11-29", 2).await.unwrap());
    assert!(!store.try_charge("2026-11-29", 2).await.unwrap());
    assert!(!store.try_charge("2026-11-30", 0).await.unwrap());
    drop(store);

    let reopened = SqliteGuardStore::open(&db).await.unwrap();
    assert_eq!(reopened.spent("2026-11-29").await.unwrap(), 2);
    assert_eq!(reopened.spent("2026-11-30").await.unwrap(), 0);

    // Concurrent charges never exceed the limit.
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let s = reopened.clone();
            tokio::spawn(async move { s.try_charge("2026-12-01", 7).await.unwrap() })
        })
        .collect();
    let mut granted = 0;
    for t in tasks {
        granted += usize::from(t.await.unwrap());
    }
    assert_eq!(granted, 7);
    assert_eq!(reopened.spent("2026-12-01").await.unwrap(), 7);
}

#[tokio::test]
async fn a_spent_budget_ends_the_batch_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sidecar.db");
    let clock = clock();
    let http = Arc::new(Scripted::default());
    let s = scheduler(
        &settings(3),
        http.clone(),
        SqliteGuardStore::open(&db).await.unwrap(),
        Arc::new(Alerts::default()),
        clock.clone(),
    );
    let report = s.run(jobs(5), Arc::new(Pages::default())).await;
    assert!(report.budget_exhausted);
    assert_eq!(report.fetched, 3);

    let again = scheduler(
        &settings(3),
        http.clone(),
        SqliteGuardStore::open(&db).await.unwrap(),
        Arc::new(Alerts::default()),
        clock.clone(),
    );
    assert!(matches!(
        again.client().fetch(&url(9)).await,
        Err(GuardError::BudgetExhausted { spent: 3, budget: 3, .. })
    ));
    assert_eq!(http.calls.lock().unwrap().len(), 3);
}

#[test]
fn cli_parses() {
    let a = |v: &[&str]| cli::parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(a(&["status"]).unwrap().action, Action::Status);
    assert_eq!(a(&["stops", "--db", "x.db"]).unwrap().db, Some("x.db".into()));
    assert_eq!(
        a(&["clear-stop", "--note", "ok now"]).unwrap().action,
        Action::ClearStop { note: "ok now".into() }
    );
    assert!(a(&[]).is_err());
    assert!(a(&["status", "--note", "x"]).is_err());
    assert!(a(&["resume"]).is_err());
}

#[test]
fn production_wiring_needs_the_impersonating_build() {
    if hltv_client::impersonation_available() {
        return;
    }
    let err = hltv_client::build_transport("https://www.hltv.org", 17).err().unwrap();
    assert!(err.to_string().contains("hltv-impersonate"), "{err}");
}
