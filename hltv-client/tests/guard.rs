//! The guarded client without network: a scripted transport, a manual clock
//! and a pause that records its waits and moves the clock.

use async_trait::async_trait;
use chrono::{DateTime, Duration as Span, TimeZone, Utc};
use hltv_client::*;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

const M1: &str = "https://www.hltv.org/matches/1/a-vs-b";
const M2: &str = "https://www.hltv.org/matches/2/c-vs-d";
const M3: &str = "https://www.hltv.org/matches/3/e-vs-f";

struct ManualClock(Mutex<DateTime<Utc>>);
impl ManualClock {
    fn at(t: DateTime<Utc>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(t)))
    }
    fn advance(&self, d: Duration) {
        *self.0.lock().unwrap() += Span::from_std(d).unwrap();
    }
}
impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

/// Records every wait and moves the clock by it.
struct RecordingPause {
    clock: Arc<ManualClock>,
    waits: Mutex<Vec<Duration>>,
}
#[async_trait]
impl Pause for RecordingPause {
    async fn sleep(&self, d: Duration) {
        self.waits.lock().unwrap().push(d);
        self.clock.advance(d);
        tokio::task::yield_now().await;
    }
}

#[derive(Clone)]
enum Reply {
    Ok(u16, &'static str),
    Header(u16, &'static str),
    Redirect(&'static str),
    /// Never answers (an in-flight request).
    Hang,
    /// Answers once `gate` is notified.
    Gated(Arc<Notify>, u16),
    Fail,
}

#[derive(Default)]
struct Script {
    replies: Mutex<HashMap<String, VecDeque<Reply>>>,
    calls: Mutex<Vec<(String, String)>>,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
}
impl Script {
    fn on(self: &Arc<Self>, url: &str, reply: Reply) -> Arc<Self> {
        self.replies
            .lock()
            .unwrap()
            .entry(url.into())
            .or_default()
            .push_back(reply);
        self.clone()
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect()
    }
}
#[async_trait]
impl HltvHttp for Script {
    async fn get(&self, url: &str, ua: &str) -> Result<HttpResponse, TransportError> {
        self.calls.lock().unwrap().push((url.into(), ua.into()));
        let reply = self
            .replies
            .lock()
            .unwrap()
            .get_mut(url)
            .and_then(VecDeque::pop_front)
            .unwrap_or(Reply::Ok(200, "<html>page</html>"));
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight.fetch_max(now, Ordering::SeqCst);
        let resp = |status, cf: Option<&str>, location: Option<&str>, body: &str| HttpResponse {
            status,
            cf_mitigated: cf.map(str::to_owned),
            location: location.map(str::to_owned),
            body: body.into(),
        };
        let out = match reply {
            Reply::Ok(s, body) => Ok(resp(s, None, None, body)),
            Reply::Header(s, cf) => Ok(resp(s, Some(cf), None, "")),
            Reply::Redirect(to) => Ok(resp(302, None, Some(to), "")),
            Reply::Hang => {
                std::future::pending::<()>().await;
                unreachable!()
            }
            Reply::Gated(gate, s) => {
                gate.notified().await;
                Ok(resp(s, None, None, "late"))
            }
            Reply::Fail => Err(TransportError("connection reset".into())),
        };
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        out
    }
}

#[derive(Default)]
struct CountingAlert(Mutex<Vec<StopRecord>>);
#[async_trait]
impl StopAlert for CountingAlert {
    async fn stopped(&self, stop: &StopRecord) {
        self.0.lock().unwrap().push(stop.clone());
    }
}

struct Rig {
    script: Arc<Script>,
    store: Arc<MemoryStore>,
    alert: Arc<CountingAlert>,
    clock: Arc<ManualClock>,
    pause: Arc<RecordingPause>,
}
fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 12, 0, 0).unwrap()
}
fn config(budget: u32, concurrency: usize) -> GuardConfig {
    GuardConfig {
        daily_budget: budget,
        concurrency,
        min_interval: Duration::from_secs(9),
        policy: PathPolicy::MatchesAndRanking,
        user_agent: ios_user_agent(17, 2, 1).unwrap(),
    }
}
impl Rig {
    fn new() -> Self {
        let clock = ManualClock::at(t0());
        Self {
            script: Arc::new(Script::default()),
            store: Arc::new(MemoryStore::new()),
            alert: Arc::new(CountingAlert::default()),
            pause: Arc::new(RecordingPause {
                clock: clock.clone(),
                waits: Mutex::new(vec![]),
            }),
            clock,
        }
    }
    fn client(&self, config: GuardConfig) -> Arc<GuardedClient> {
        Arc::new(
            GuardedClient::new(
                config,
                self.script.clone(),
                self.store.clone(),
                self.alert.clone(),
                self.clock.clone(),
                self.pause.clone(),
            )
            .unwrap(),
        )
    }
    fn waits(&self) -> Vec<Duration> {
        self.pause.waits.lock().unwrap().clone()
    }
}

fn stopped(r: Result<Page, GuardError>) -> StopRecord {
    match r {
        Err(GuardError::Stopped(s)) => s,
        other => panic!("expected a stop, got {other:?}"),
    }
}

// ---------------------------------------------------------------- stop rule

#[tokio::test]
async fn each_stop_trigger_stops_and_is_recorded_once() {
    for (reply, status, reason) in [
        (Reply::Ok(403, ""), 403, "forbidden (403)"),
        (Reply::Ok(429, ""), 429, "rate limited (429)"),
        (Reply::Header(200, "challenge"), 200, "cf-mitigated=challenge"),
        (
            Reply::Ok(200, "<html><title>Just a moment...</title></html>"),
            200,
            "Cloudflare challenge body",
        ),
    ] {
        let rig = Rig::new();
        rig.script.on(M2, reply);
        let client = rig.client(config(100, 1));
        assert_eq!(client.fetch(M1).await.unwrap().status, 200);
        let stop = stopped(client.fetch(M2).await);
        assert_eq!((stop.status, stop.reason.as_str(), stop.url.as_str()), (status, reason, M2));
        assert_eq!(stop.at, rig.clock.now());
        assert_eq!(stop.body_sha256.len(), 64);
        // Nothing more is sent, and the stop is recorded and alerted once.
        assert_eq!(stopped(client.fetch(M3).await), stop);
        assert_eq!(rig.script.calls(), vec![M1, M2]);
        assert_eq!(rig.store.stops_recorded(), 1);
        assert_eq!(rig.alert.0.lock().unwrap().clone(), vec![stop]);
    }
}

#[tokio::test]
async fn a_restart_does_not_resume_until_the_operator_clears_the_stop() {
    let rig = Rig::new();
    rig.script.on(M1, Reply::Ok(403, ""));
    let first = rig.client(config(100, 1));
    let stop = stopped(first.fetch(M1).await);
    drop(first);

    // A new process over the same store: refused without a request.
    let restarted = rig.client(config(100, 1));
    assert_eq!(stopped(restarted.fetch(M2).await), stop);
    assert_eq!(restarted.status().await.unwrap().stop, Some(stop));
    assert_eq!(rig.script.calls(), vec![M1]);
    assert_eq!(rig.alert.0.lock().unwrap().len(), 1, "no second alert for an old stop");

    // The operator clears it: the same running client resumes.
    rig.store.clear_stop();
    assert_eq!(restarted.fetch(M2).await.unwrap().status, 200);
    assert_eq!(restarted.status().await.unwrap().stop, None);
}

#[tokio::test]
async fn a_stop_cancels_in_flight_and_waiting_requests() {
    let rig = Rig::new();
    rig.script.on(M1, Reply::Hang).on(M2, Reply::Ok(429, ""));
    let client = rig.client(config(100, 2));
    let hanging = tokio::spawn({
        let c = client.clone();
        async move { c.fetch(M1).await }
    });
    while rig.script.calls().is_empty() {
        tokio::task::yield_now().await;
    }
    let stop = stopped(client.fetch(M2).await);
    assert_eq!(stopped(hanging.await.unwrap()), stop);
    assert_eq!(stopped(client.fetch(M3).await), stop);
    assert_eq!(rig.script.calls(), vec![M1, M2]);
}

#[tokio::test]
async fn a_late_answer_after_a_sibling_stop_is_discarded() {
    let rig = Rig::new();
    let gate = Arc::new(Notify::new());
    rig.script.on(M1, Reply::Gated(gate.clone(), 403)).on(M2, Reply::Ok(403, ""));
    let client = rig.client(config(100, 2));
    let a = tokio::spawn({
        let c = client.clone();
        async move { c.fetch(M1).await }
    });
    while rig.script.calls().is_empty() {
        tokio::task::yield_now().await;
    }
    let stop = stopped(client.fetch(M2).await);
    gate.notify_one();
    assert_eq!(stopped(a.await.unwrap()), stop, "the first stop wins");
    assert_eq!(rig.store.stops_recorded(), 1);
    assert_eq!(rig.alert.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_unreadable_store_fails_closed() {
    let rig = Rig::new();
    rig.store.set_failing(true);
    let client = rig.client(config(100, 1));
    assert!(matches!(client.fetch(M1).await, Err(GuardError::Store(_))));
    assert!(rig.script.calls().is_empty());
}

/// A store that loses every stop it is given.
struct ForgetfulStore(MemoryStore);
#[async_trait]
impl GuardStore for ForgetfulStore {
    async fn open_stop(&self) -> Result<Option<StopRecord>, StoreError> {
        self.0.open_stop().await
    }
    async fn record_stop(&self, _: &StopRecord) -> Result<(), StoreError> {
        Err(StoreError("disk full".into()))
    }
    async fn try_charge(&self, day: &str, limit: u32) -> Result<bool, StoreError> {
        self.0.try_charge(day, limit).await
    }
    async fn spent(&self, day: &str) -> Result<u32, StoreError> {
        self.0.spent(day).await
    }
}

#[tokio::test]
async fn a_stop_the_store_cannot_keep_still_holds_in_this_process() {
    let rig = Rig::new();
    rig.script.on(M1, Reply::Ok(403, ""));
    let client = GuardedClient::new(
        config(100, 1),
        rig.script.clone(),
        Arc::new(ForgetfulStore(MemoryStore::new())),
        rig.alert.clone(),
        rig.clock.clone(),
        rig.pause.clone(),
    )
    .unwrap();
    let stop = stopped(client.fetch(M1).await);
    // The store says nothing is open, but this process never persisted its
    // stop: it does not take that for an operator's clear.
    assert_eq!(stopped(client.fetch(M2).await), stop);
    assert_eq!(client.status().await.unwrap().stop, Some(stop));
    assert_eq!(rig.alert.0.lock().unwrap().len(), 1, "alerted even so");
    assert_eq!(rig.script.calls(), vec![M1]);
}

// ---------------------------------------------------------------- budget

#[tokio::test]
async fn the_daily_budget_is_charged_per_request_and_resets_at_utc_midnight() {
    let rig = Rig::new();
    let client = rig.client(config(2, 1));
    client.fetch(M1).await.unwrap();
    client.fetch(M2).await.unwrap();
    match client.fetch(M3).await {
        Err(GuardError::BudgetExhausted { day, spent, budget }) => {
            assert_eq!((day.as_str(), spent, budget), ("2026-11-29", 2, 2))
        }
        other => panic!("expected the budget to be spent, got {other:?}"),
    }
    assert_eq!(rig.script.calls(), vec![M1, M2]);
    let status = client.status().await.unwrap();
    assert_eq!((status.spent_today, status.daily_budget), (2, 2));

    rig.clock.advance(Duration::from_secs(12 * 3600));
    assert_eq!(client.fetch(M3).await.unwrap().status, 200);
}

#[tokio::test]
async fn the_budget_is_shared_through_the_store() {
    let rig = Rig::new();
    rig.store.set_spent("2026-11-29", 400);
    let client = rig.client(config(400, 1));
    assert!(matches!(
        client.fetch(M1).await,
        Err(GuardError::BudgetExhausted { spent: 400, .. })
    ));
    assert!(rig.script.calls().is_empty());
}

#[tokio::test]
async fn redirect_hops_are_charged_and_checked() {
    let rig = Rig::new();
    let short = "https://www.hltv.org/matches/1/match";
    rig.script.on(short, Reply::Redirect("/matches/1/a-vs-b"));
    let client = rig.client(config(10, 1));
    let page = client.fetch(short).await.unwrap();
    assert_eq!((page.final_url.as_str(), page.requests, page.status), (M1, 2, 200));
    assert_eq!(rig.store.spent("2026-11-29").await.unwrap(), 2);

    rig.script.on(M2, Reply::Redirect("/stats/matches/2"));
    assert!(matches!(client.fetch(M2).await, Err(GuardError::Disallowed(_))));
    rig.script.on(M3, Reply::Redirect("https://elsewhere.test/matches/3/x"));
    assert!(matches!(client.fetch(M3).await, Err(GuardError::Disallowed(_))));
}

#[tokio::test]
async fn disallowed_urls_send_and_charge_nothing() {
    let rig = Rig::new();
    let client = rig.client(config(10, 1));
    for url in [
        "https://www.hltv.org/stats/matches/1/x",
        "https://www.hltv.org/betting/money",
        "https://www.hltv.org/team/1/x",
    ] {
        assert!(matches!(client.fetch(url).await, Err(GuardError::Disallowed(_))), "{url}");
    }
    assert!(client.fetch("https://www.hltv.org/ranking/teams/2026/november/23").await.is_ok());
    assert_eq!(rig.store.spent("2026-11-29").await.unwrap(), 1);

    let research = rig.client(GuardConfig {
        policy: PathPolicy::MatchesOnly,
        ..config(10, 1)
    });
    assert!(matches!(
        research.fetch("https://www.hltv.org/ranking/teams").await,
        Err(GuardError::Disallowed(_))
    ));
}

#[tokio::test]
async fn other_statuses_and_transport_errors_are_returned_not_retried() {
    let rig = Rig::new();
    rig.script.on(M1, Reply::Ok(404, "gone")).on(M2, Reply::Fail);
    let client = rig.client(config(10, 1));
    assert_eq!(client.fetch(M1).await.unwrap().status, 404);
    assert!(matches!(client.fetch(M2).await, Err(GuardError::Transport(_))));
    assert_eq!(rig.script.calls(), vec![M1, M2]);
    assert!(client.status().await.unwrap().stop.is_none());
}

// ---------------------------------------------------------------- pacing

#[tokio::test]
async fn one_connection_waits_the_min_interval_between_requests() {
    let rig = Rig::new();
    let client = rig.client(config(10, 1));
    client.fetch(M1).await.unwrap();
    rig.clock.advance(Duration::from_secs(3));
    client.fetch(M2).await.unwrap();
    rig.clock.advance(Duration::from_secs(30));
    client.fetch(M3).await.unwrap();
    assert_eq!(rig.waits(), vec![Duration::from_secs(6)]);
    // The user agent is the configured one on every request.
    let uas: Vec<String> = rig.script.calls.lock().unwrap().iter().map(|c| c.1.clone()).collect();
    assert!(uas.iter().all(|ua| ua.contains("iOS 17.2.1")));
}

#[tokio::test]
async fn redirect_hops_are_paced_too() {
    let rig = Rig::new();
    let short = "https://www.hltv.org/matches/1/match";
    rig.script.on(short, Reply::Redirect("/matches/1/a-vs-b"));
    let client = rig.client(config(10, 1));
    client.fetch(short).await.unwrap();
    assert_eq!(rig.waits(), vec![Duration::from_secs(9)]);
}

#[tokio::test]
async fn concurrency_caps_requests_in_flight() {
    let rig = Rig::new();
    let gate = Arc::new(Notify::new());
    let urls: Vec<String> = (1..=5).map(|i| format!("https://www.hltv.org/matches/{i}/x")).collect();
    for u in &urls {
        rig.script.on(u, Reply::Gated(gate.clone(), 200));
    }
    let client = rig.client(config(100, 2));
    let tasks: Vec<_> = urls
        .iter()
        .cloned()
        .map(|u| {
            let c = client.clone();
            tokio::spawn(async move { c.fetch(&u).await })
        })
        .collect();
    while rig.script.calls().len() < 2 {
        tokio::task::yield_now().await;
    }
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.script.calls().len(), 2, "a third waits for a free connection");
    for _ in 0..5 {
        while rig.script.in_flight.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        gate.notify_one();
        tokio::task::yield_now().await;
    }
    for t in tasks {
        t.await.unwrap().unwrap();
    }
    assert_eq!(rig.script.max_in_flight.load(Ordering::SeqCst), 2);
    assert_eq!(rig.script.calls().len(), 5);
}

#[test]
fn unsafe_configurations_are_refused() {
    let rig = Rig::new();
    let make = |c: GuardConfig| {
        GuardedClient::new(
            c,
            rig.script.clone(),
            rig.store.clone(),
            rig.alert.clone(),
            rig.clock.clone(),
            rig.pause.clone(),
        )
        .err()
    };
    assert!(make(GuardConfig { concurrency: 0, ..config(1, 1) }).is_some());
    assert!(make(GuardConfig { min_interval: Duration::from_secs(3), ..config(1, 1) }).is_some());
    assert!(make(GuardConfig { user_agent: " ".into(), ..config(1, 1) }).is_some());
    assert!(make(config(1, 1)).is_none());
}

// ---------------------------------------------------------------- batch

#[derive(Default)]
struct Collect(Mutex<Vec<(u32, u16)>>);
#[async_trait]
impl PageSink<u32> for Collect {
    async fn page(&self, job: &u32, page: Page) {
        self.0.lock().unwrap().push((*job, page.status));
    }
}

fn jobs(n: u32) -> Vec<(String, u32)> {
    (1..=n).map(|i| (format!("https://www.hltv.org/matches/{i}/x"), i)).collect()
}

#[tokio::test]
async fn a_batch_ends_at_the_first_stop() {
    let rig = Rig::new();
    rig.script.on("https://www.hltv.org/matches/3/x", Reply::Ok(429, ""));
    let sink = Arc::new(Collect::default());
    let report = run_batch(rig.client(config(100, 1)), jobs(6), sink.clone()).await;
    assert_eq!(sink.0.lock().unwrap().clone(), vec![(1, 200), (2, 200)]);
    assert_eq!((report.jobs, report.fetched, report.not_attempted), (6, 2, 4));
    assert_eq!(report.stopped.unwrap().status, 429);
    assert_eq!(rig.script.calls().len(), 3);
}

#[tokio::test]
async fn a_batch_ends_when_the_budget_is_spent_and_skips_failures() {
    let rig = Rig::new();
    rig.script.on("https://www.hltv.org/matches/2/x", Reply::Fail);
    let sink = Arc::new(Collect::default());
    let report = run_batch(rig.client(config(4, 2)), jobs(10), sink.clone()).await;
    assert!(report.budget_exhausted);
    assert_eq!((report.fetched, report.failed), (3, 1));
    assert_eq!(rig.script.calls().len(), 4);
    assert_eq!(report.fetched + report.failed + report.not_attempted, 10);
    assert!(report.stopped.is_none());
}
