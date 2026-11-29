//! Ticket #75 (spec #67, item 9): monitoring of the live forecaster and the
//! collectors. The scoring math against hand-computed values, the forecast log
//! (idempotent recording and scoring, windows, fallbacks), collector health
//! from fixture states, and the monitoring step (push throttle, one Telegram
//! summary a day).

use async_trait::async_trait;
use hltv_client::{GuardStore, StopRecord};
use kallbet_ai::{
    adapters::hltv::{SqliteGuardStore, TelegramAlert, TelegramAlertConfig},
    monitoring::{
        HltvBudget, Monitor, build_report,
        health::{self, CollectorProbe, CollectorRun, Probe, SqliteProbe, TableRows},
        log::{Forecast, MatchResult},
        metrics::{self, Row},
        summary_text,
    },
    *,
};
use std::sync::{Arc, Mutex};

fn at(text: &str) -> Instant {
    text.parse().unwrap()
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

// ---------------------------------------------------------------- scoring math

#[test]
fn scores_equal_the_hand_computed_values() {
    // p(A wins), did A win: (0.8, yes) (0.6, no) (0.3, no) (0.9, yes)
    let rows = [(0.8, true), (0.6, false), (0.3, false), (0.9, true)]
        .map(|(p, a_won)| Row { p, a_won });
    let s = metrics::scores(&rows).unwrap();
    assert_eq!(s.n, 4);
    // Picks A, A, B, A: right, wrong, right, right.
    near(s.accuracy, 0.75);
    // -(ln .8 + ln .4 + ln .7 + ln .9) / 4
    near(s.log_loss, (0.8f64.ln() + 0.4f64.ln() + 0.7f64.ln() + 0.9f64.ln()) / -4.0);
    assert!((s.log_loss - 0.400_367_435).abs() < 1e-8, "{}", s.log_loss);
    // (0.2² + 0.6² + 0.3² + 0.1²) / 4
    near(s.brier, 0.125);
    // One Match per bin (3, 6, 8, 9): (|.3-0| + |.6-0| + |.8-1| + |.9-1|) / 4
    near(s.ece, 0.3);
    assert_eq!(s.reliability.len(), 10);
    let filled: Vec<_> = s.reliability.iter().enumerate().filter(|(_, b)| b.n > 0).map(|(i, _)| i).collect();
    assert_eq!(filled, [3, 6, 8, 9]);
    near(s.reliability[8].mean_p.unwrap(), 0.8);
    near(s.reliability[8].observed.unwrap(), 1.0);
    assert!(s.reliability[0].mean_p.is_none() && s.reliability[0].observed.is_none());
    assert_eq!(s.reliability.iter().map(|b| b.n).sum::<usize>(), 4);
    assert!(metrics::scores(&[]).is_none());
}

#[test]
fn a_probability_of_one_does_not_blow_up_the_log_loss_and_one_lands_in_the_last_bin() {
    let s = metrics::scores(&[Row { p: 1.0, a_won: false }]).unwrap();
    assert!(s.log_loss.is_finite() && s.log_loss > 30.0);
    assert_eq!(s.reliability[9].n, 1);
}

#[test]
fn the_difference_against_the_anchor_has_an_interval_only_from_30_paired_matches() {
    let pair = |i: usize| {
        let a_won = i.is_multiple_of(2);
        // The model is 0.8 sure of the winner, the anchor 0.6 sure.
        let (m, a) = if a_won { (0.8, 0.6) } else { (0.2, 0.4) };
        (Row { p: m, a_won }, Row { p: a, a_won })
    };
    let few: Vec<_> = (0..29).map(pair).collect();
    let v = metrics::versus(&few).unwrap();
    assert_eq!(v.paired, 29);
    assert!(v.accuracy_diff_interval.is_none() && v.log_loss_diff_interval.is_none());
    near(v.accuracy_diff, 0.0);
    near(v.log_loss_diff, 0.6f64.ln() - 0.8f64.ln());

    let enough: Vec<_> = (0..30).map(pair).collect();
    let v = metrics::versus(&enough).unwrap();
    // Every Match has the same difference, so every resample does too.
    let d = 0.6f64.ln() - 0.8f64.ln();
    let ll = v.log_loss_diff_interval.unwrap();
    near(ll.low, d);
    near(ll.high, d);
    let acc = v.accuracy_diff_interval.unwrap();
    near(acc.low, 0.0);
    near(acc.high, 0.0);
    assert_eq!(v, metrics::versus(&enough).unwrap(), "the same rows give the same report");
}

#[test]
fn the_interval_covers_the_mean_difference_and_widens_with_mixed_results() {
    // The model is right on 20 of 30 Matches the anchor gets wrong, and wrong on 5 it gets right.
    let mut pairs = vec![];
    for i in 0..30 {
        let (model_right, anchor_right) = match i {
            0..20 => (true, false),
            20..25 => (false, true),
            _ => (true, true),
        };
        let a_won = true;
        let p = |right: bool| if right { 0.7 } else { 0.3 };
        pairs.push((Row { p: p(model_right), a_won }, Row { p: p(anchor_right), a_won }));
    }
    let v = metrics::versus(&pairs).unwrap();
    near(v.accuracy_diff, 15.0 / 30.0);
    let i = v.accuracy_diff_interval.unwrap();
    assert!(i.low < v.accuracy_diff && v.accuracy_diff < i.high, "{i:?}");
    assert!(i.low > 0.0 && i.high < 1.0, "{i:?}");
}

// ---------------------------------------------------------------- the forecast log

async fn audit() -> (Audit, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (Audit::open(&dir.path().join("audit.db")).await.unwrap(), dir)
}

fn forecast(match_id: i64, p: f64, anchor: Option<f64>, when: Instant) -> Forecast {
    Forecast {
        bot: "forecaster".into(),
        match_id,
        event_id: 99,
        team_a_id: 1,
        team_b_id: 2,
        variant: "lgbm-ext".into(),
        model_version: "2026-11-01".into(),
        p,
        pick_team_id: Some(if p >= 0.5 { 1 } else { 2 }),
        fallback_reason: None,
        fallback_detail: None,
        anchor_p: anchor,
        forecasted_at: when,
    }
}

fn fell_back(mut f: Forecast, reason: &str) -> Forecast {
    f.fallback_reason = Some(reason.into());
    f.fallback_detail = Some("detail".into());
    f
}

#[tokio::test]
async fn forecasts_are_recorded_once_and_scored_once() {
    let (audit, _dir) = audit().await;
    let t0 = at("2026-11-24T10:00:00Z");
    audit.record_forecast(&forecast(1, 0.6, Some(0.55), t0)).await.unwrap();
    // The PreLock tick forecasts the same Match again: the row is replaced, not doubled.
    audit.record_forecast(&forecast(1, 0.7, Some(0.5), t0 + chrono::Duration::hours(1))).await.unwrap();
    let all = audit.forecaster_metrics(None).await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].forecasts, 1);
    assert_eq!(all[0].scored, 0);
    assert!(all[0].model.is_none(), "nothing is scored before the Match finishes");
    assert_eq!(audit.unscored_matches("forecaster").await.unwrap(), [1]);

    let done = MatchResult { match_id: 1, winner: Some(1) };
    assert_eq!(audit.score_forecasts(done, t0 + chrono::Duration::hours(5)).await.unwrap(), 1);
    // Scoring again, even with another winner, changes nothing.
    assert_eq!(audit.score_forecasts(done, t0 + chrono::Duration::hours(6)).await.unwrap(), 0);
    let other = MatchResult { match_id: 1, winner: Some(2) };
    assert_eq!(audit.score_forecasts(other, t0 + chrono::Duration::hours(6)).await.unwrap(), 0);
    // A forecast recorded after the score does not replace the scored row.
    audit.record_forecast(&forecast(1, 0.1, Some(0.1), t0 + chrono::Duration::hours(7))).await.unwrap();

    let all = audit.forecaster_metrics(None).await.unwrap();
    assert_eq!((all[0].forecasts, all[0].scored), (1, 1));
    let model = all[0].model.as_ref().unwrap();
    near(model.log_loss, -(0.7f64.ln()));
    near(model.accuracy, 1.0);
    near(all[0].anchor.as_ref().unwrap().log_loss, -(0.5f64.ln()));
    assert!(audit.unscored_matches("forecaster").await.unwrap().is_empty());
}

#[tokio::test]
async fn a_void_match_scores_nothing_and_a_winner_outside_the_pair_is_a_void() {
    let (audit, _dir) = audit().await;
    let t0 = at("2026-11-24T10:00:00Z");
    for id in [1, 2, 3] {
        audit.record_forecast(&forecast(id, 0.6, Some(0.6), t0)).await.unwrap();
    }
    audit.score_forecasts(MatchResult { match_id: 1, winner: None }, t0).await.unwrap();
    audit.score_forecasts(MatchResult { match_id: 2, winner: Some(77) }, t0).await.unwrap();
    audit.score_forecasts(MatchResult { match_id: 3, winner: Some(2) }, t0).await.unwrap();
    let v = &audit.forecaster_metrics(None).await.unwrap()[0];
    assert_eq!((v.forecasts, v.scored), (3, 1), "only Match 3 has a result to score");
    near(v.model.as_ref().unwrap().accuracy, 0.0);
}

#[tokio::test]
async fn metrics_are_per_model_version_with_fallback_rates_by_reason_and_the_anchor_on_the_same_matches() {
    let (audit, _dir) = audit().await;
    let t0 = at("2026-11-24T10:00:00Z");
    // Version 1: three Matches, two forecasts and one fallback; the anchor is missing on Match 11.
    audit.record_forecast(&forecast(10, 0.8, Some(0.6), t0)).await.unwrap();
    audit.record_forecast(&forecast(11, 0.9, None, t0)).await.unwrap();
    audit.record_forecast(&fell_back(forecast(12, 0.55, Some(0.55), t0), "missing_inputs")).await.unwrap();
    audit.record_forecast(&fell_back(forecast(13, 0.5, Some(0.5), t0), "missing_inputs")).await.unwrap();
    // Version 2, other model date.
    let mut v2 = forecast(10, 0.3, Some(0.6), t0);
    v2.model_version = "2026-12-01".into();
    audit.record_forecast(&v2).await.unwrap();
    for id in [10, 11, 12, 13] {
        audit.score_forecasts(MatchResult { match_id: id, winner: Some(1) }, t0).await.unwrap();
    }

    let versions = audit.forecaster_metrics(None).await.unwrap();
    assert_eq!(versions.len(), 2);
    let v1 = versions.iter().find(|v| v.model_version == "2026-11-01").unwrap();
    assert_eq!((v1.forecasts, v1.scored), (4, 2));
    assert_eq!(v1.fallbacks.total, 2);
    near(v1.fallbacks.rate, 0.5);
    assert_eq!(v1.fallbacks.by_reason["missing_inputs"], 2);
    // The model's own scores use both its Matches; the anchor's and the difference only the paired one.
    assert_eq!(v1.model.as_ref().unwrap().n, 2);
    assert_eq!(v1.anchor.as_ref().unwrap().n, 1);
    let versus = v1.versus.as_ref().unwrap();
    assert_eq!(versus.paired, 1);
    near(versus.log_loss_diff, -(0.8f64.ln()) + 0.6f64.ln());
    near(versus.accuracy_diff, 0.0);
    let v2 = versions.iter().find(|v| v.model_version == "2026-12-01").unwrap();
    near(v2.model.as_ref().unwrap().accuracy, 0.0);
    assert_eq!(v2.fallbacks.total, 0);
}

#[tokio::test]
async fn the_rolling_window_leaves_out_forecasts_older_than_30_days() {
    let (audit, _dir) = audit().await;
    let now = at("2026-12-20T12:00:00Z");
    audit.record_forecast(&forecast(1, 0.7, Some(0.6), now - chrono::Duration::days(31))).await.unwrap();
    audit.record_forecast(&forecast(2, 0.7, Some(0.6), now - chrono::Duration::days(29))).await.unwrap();
    for id in [1, 2] {
        audit.score_forecasts(MatchResult { match_id: id, winner: Some(1) }, now).await.unwrap();
    }
    let probe = SqliteProbe::new(audit_pool(&audit));
    let report = build_report(&audit, &probe, budget(), now).await.unwrap();
    assert_eq!(report.forecaster.all_time[0].scored, 2);
    assert_eq!(report.forecaster.rolling_30d[0].scored, 1);
}

fn audit_pool(audit: &Audit) -> sqlx::SqlitePool {
    audit.pool()
}

fn budget() -> HltvBudget {
    HltvBudget { enabled: true, daily_budget: 400 }
}

// ---------------------------------------------------------------- collector health

fn run(name: &str, last: Option<&str>) -> CollectorRun {
    CollectorRun {
        name: name.into(),
        last_run_at: last.map(at),
        stopped_at: None,
        stop_reason: None,
    }
}

fn stop_row() -> kallbet_ai::adapters::hltv::StopRow {
    kallbet_ai::adapters::hltv::StopRow {
        id: 1,
        stop: StopRecord {
            at: at("2026-11-29T08:00:00Z"),
            url: "https://www.hltv.org/matches/1/x?secret=1".into(),
            status: 403,
            reason: "HTTP 403".into(),
            body_sha256: "00".into(),
        },
        cleared_at: None,
        cleared_note: None,
    }
}

#[test]
fn collector_states_come_from_the_last_run_and_the_allowed_lag() {
    let now = at("2026-11-29T12:00:00Z");
    let probe = Probe {
        collectors: vec![
            run("pandascore-finished", Some("2026-11-29T11:00:00Z")),
            run("hltv", Some("2026-11-27T12:00:00Z")),
            run("hltv-ranking", None),
            run("vrs", Some("2026-11-02T00:00:00Z")),
            run("extra-collector", Some("2026-11-29T11:59:00Z")),
        ],
        tables: vec![],
    };
    let rows = health::collectors(now, &probe, None);
    let state = |name: &str| rows.iter().find(|c| c.name == name).unwrap();
    assert_eq!(state("pandascore-finished").state, "ok");
    assert_eq!(state("pandascore-finished").lag_seconds, Some(3600));
    assert_eq!(state("hltv").state, "stale");
    assert_eq!(state("hltv").lag_seconds, Some(2 * 86400));
    assert_eq!(state("hltv-ranking").state, "never");
    assert_eq!(state("vrs").state, "ok");
    assert_eq!(state("market").state, "not_configured", "an expected collector nothing reports");
    assert_eq!(state("extra-collector").state, "ok", "a collector the store reports beyond the expected ones");
    assert_eq!(rows.len(), 6);
}

#[test]
fn an_open_hltv_stop_stops_every_hltv_collector_and_no_other() {
    let now = at("2026-11-29T12:00:00Z");
    let probe = Probe {
        collectors: vec![
            run("pandascore-finished", Some("2026-11-29T11:00:00Z")),
            run("hltv", Some("2026-11-29T07:00:00Z")),
            run("hltv-ranking", Some("2026-11-26T07:00:00Z")),
        ],
        tables: vec![],
    };
    let stop = stop_row();
    let rows = health::collectors(now, &probe, Some(&stop));
    for c in &rows {
        match c.name.as_str() {
            "hltv" | "hltv-ranking" => {
                assert_eq!(c.state, "stopped", "{}", c.name);
                assert_eq!(c.stop_reason.as_deref(), Some("HTTP 403"));
            }
            "pandascore-finished" => assert_eq!(c.state, "ok"),
            _ => {}
        }
    }
    let h = health::hltv(now, true, 400, Some(&stop), &[("2026-11-29".into(), 120), ("2026-11-27".into(), 5)]);
    assert_eq!(h.state, "stopped");
    let s = h.stop.unwrap();
    assert_eq!((s.status, s.path.as_str()), (403, "/matches/1/x"), "the query string never leaves the sidecar");
    assert_eq!((h.today.spent, h.daily_budget), (120, 400));
    assert_eq!(h.recent.len(), 7);
    assert_eq!(h.recent[2].day, "2026-11-27");
    assert_eq!(h.recent[2].spent, 5);
    assert_eq!(h.recent[1].spent, 0);
    assert_eq!(health::hltv(now, true, 400, None, &[]).state, "active");
    assert_eq!(health::hltv(now, false, 400, None, &[]).state, "off");
}

#[tokio::test]
async fn the_report_reads_the_guard_the_feature_store_and_the_older_feeds_from_sqlite() {
    let (audit, _dir) = audit().await;
    let now = at("2026-11-29T12:00:00Z");
    let guard = SqliteGuardStore::from_audit(&audit);
    guard.try_charge("2026-11-29", 400).await.unwrap();
    guard.try_charge("2026-11-29", 400).await.unwrap();
    // Valve and market feeds, as the existing collectors store them.
    audit.record_vrs("# standings", at("2026-11-28T00:00:00Z")).await.unwrap();
    let pool = audit.pool();
    sqlx::query("INSERT INTO odds_batches(scope, captured_at, lines) VALUES('cs2', ?, x'00')")
        .bind(at("2026-11-29T11:30:00Z"))
        .execute(&pool)
        .await
        .unwrap();
    // The feature store (#69) is migrated but empty.
    let report = build_report(&audit, &SqliteProbe::new(pool.clone()), budget(), now).await.unwrap();
    assert!(report.health.feature_store.iter().all(|t| t.rows == 0 && t.newest_finished_at.is_none()));
    assert_eq!(report.health.hltv.today.spent, 2);
    assert_eq!(report.health.hltv.state, "active");
    let by = |name: &str| report.health.collectors.iter().find(|c| c.name == name).unwrap().clone();
    assert_eq!(by("vrs").state, "ok");
    assert_eq!(by("market").lag_seconds, Some(1800));
    assert_eq!(by("pandascore-finished").state, "not_configured");

    let micros = |text: &str| at(text).timestamp_micros();
    sqlx::query("INSERT INTO fs_collector_state(collector, last_run_at) VALUES('pandascore-finished', ?)")
        .bind(micros("2026-11-29T10:00:00Z")).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO fs_collector_state(collector, last_run_at) VALUES('hltv-ranking', ?)")
        .bind(micros("2026-11-27T06:00:00Z")).execute(&pool).await.unwrap();
    // The HLTV pages collector has no state row of its own in a fresh store: the newest page counts.
    sqlx::query("INSERT INTO fs_hltv_pages(hltv_match_id, finished_at, team_a_key, team_b_key, projected, fetched_at) VALUES(5, ?, 'a', 'b', 0, ?)")
        .bind(micros("2026-11-29T09:00:00Z")).bind(micros("2026-11-29T09:30:00Z")).execute(&pool).await.unwrap();
    for (id, finished) in [(1, "2026-11-20T00:00:00Z"), (2, "2026-11-28T18:00:00Z")] {
        sqlx::query(
            "INSERT INTO fs_matches(match_id, team_a, team_a_key, team_b, team_b_key, cutoff, a_won, finished_at, fetched_at)
             VALUES(?, 'A', 'a', 'B', 'b', ?, 1, ?, ?)",
        )
        .bind(id).bind(micros(finished)).bind(micros(finished)).bind(micros(finished))
        .execute(&pool).await.unwrap();
    }
    let report = build_report(&audit, &SqliteProbe::new(pool), budget(), now).await.unwrap();
    let by = |name: &str| report.health.collectors.iter().find(|c| c.name == name).unwrap().clone();
    assert_eq!(by("pandascore-finished").state, "ok");
    assert_eq!(by("pandascore-finished").lag_seconds, Some(7200));
    assert_eq!(by("hltv-ranking").state, "ok");
    assert_eq!(by("hltv").state, "ok");
    assert_eq!(by("hltv").lag_seconds, Some(9000), "from the newest stored page");
    let table = |name: &str| report.health.feature_store.iter().find(|t| t.table == name).unwrap().clone();
    assert_eq!(
        table("fs_matches"),
        TableRows { table: "fs_matches".into(), rows: 2, newest_finished_at: Some(at("2026-11-28T18:00:00Z")) }
    );
    assert_eq!(table("fs_hltv_pages").newest_finished_at, Some(at("2026-11-29T09:00:00Z")));
    assert_eq!(table("fs_hltv_records").rows, 0);
}

#[tokio::test]
async fn the_report_shows_an_open_hltv_stop_until_the_operator_clears_it() {
    let (audit, _dir) = audit().await;
    let now = at("2026-11-29T12:00:00Z");
    let guard = SqliteGuardStore::from_audit(&audit);
    guard.record_stop(&stop_row().stop).await.unwrap();
    let probe = SqliteProbe::new(audit.pool());
    let report = build_report(&audit, &probe, budget(), now).await.unwrap();
    assert_eq!(report.health.hltv.state, "stopped");
    let stop = report.health.hltv.stop.unwrap();
    assert_eq!((stop.stopped_at, stop.status, stop.path.as_str()), (at("2026-11-29T08:00:00Z"), 403, "/matches/1/x"));
    assert!(summary_text(&build_report(&audit, &probe, budget(), now).await.unwrap()).contains("STOPPED"));

    guard.clear_stop(now, "cleared by the operator").await.unwrap();
    let report = build_report(&audit, &probe, budget(), now).await.unwrap();
    assert_eq!(report.health.hltv.state, "active");
    assert!(report.health.hltv.stop.is_none());
}

// ---------------------------------------------------------------- the monitoring step

struct Fixed(Probe);
#[async_trait]
impl CollectorProbe for Fixed {
    async fn probe(&self) -> Result<Probe> {
        Ok(Probe { collectors: self.0.collectors.clone(), tables: self.0.tables.clone() })
    }
}

async fn fake_telegram(status: u16) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    use axum::{Router, body::Bytes, http::StatusCode, routing::post};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = Router::new().route(
        "/{*rest}",
        post(move |body: Bytes| {
            let log = log.clone();
            async move {
                log.lock().unwrap().push(serde_json::from_slice(&body).unwrap_or_default());
                (StatusCode::from_u16(status).unwrap(), "{}")
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

fn monitor(telegram: Option<&str>) -> Monitor {
    Monitor {
        probe: Arc::new(Fixed(Probe::default())),
        budget: budget(),
        telegram: telegram.map(|base| {
            TelegramAlert::new(TelegramAlertConfig {
                bot_token: "123:fake".into(),
                chat_id: "-1001".into(),
                api_base: base.into(),
            })
        }),
    }
}

#[tokio::test]
async fn the_report_is_pushed_every_ten_minutes_and_the_summary_goes_out_once_a_day() {
    let (audit, _dir) = audit().await;
    let (base, sent) = fake_telegram(200).await;
    let monitor = monitor(Some(&base));
    let pushed = Arc::new(Mutex::new(0));
    let step = |now: &str| {
        let pushed = pushed.clone();
        let monitor = &monitor;
        let audit = &audit;
        let now = at(now);
        async move {
            monitor
                .step(audit, now, |report| async move {
                    assert!(report["health"]["hltv"].is_object());
                    *pushed.lock().unwrap() += 1;
                    Ok(())
                })
                .await
                .unwrap()
        }
    };
    // Before the summary hour: a push, no summary.
    let s = step("2026-11-29T05:00:00Z").await;
    assert!(s.pushed && !s.summary_sent);
    assert!(!step("2026-11-29T05:05:00Z").await.pushed, "pushed less than ten minutes ago");
    // From 06:00: the summary, and the push is due again.
    let s = step("2026-11-29T06:00:00Z").await;
    assert!(s.pushed && s.summary_sent);
    let s = step("2026-11-29T07:00:00Z").await;
    assert!(s.pushed && !s.summary_sent, "one summary a day");
    assert_eq!(sent.lock().unwrap().len(), 1);
    let text = sent.lock().unwrap()[0]["text"].as_str().unwrap().to_owned();
    assert!(text.starts_with("KallBet forecaster report, 2026-11-29 06:00 UTC"), "{text}");
    assert!(text.contains("HLTV: active, 0/400 requests today"), "{text}");
    // The next day again.
    assert!(step("2026-11-30T06:30:00Z").await.summary_sent);
    assert_eq!(sent.lock().unwrap().len(), 2);
    assert_eq!(*pushed.lock().unwrap(), 4);
}

#[tokio::test]
async fn a_failed_push_is_retried_and_a_refused_summary_is_retried_the_same_day() {
    let (audit, _dir) = audit().await;
    let (base, sent) = fake_telegram(500).await;
    let monitor = monitor(Some(&base));
    let now = at("2026-11-29T06:00:00Z");
    let failed = monitor.step(&audit, now, |_| async { Err("platform down".into()) }).await;
    assert!(failed.is_err());
    // The summary was still attempted (Telegram answered 500, so it stays unsent) and the push is due again.
    assert_eq!(sent.lock().unwrap().len(), 1);
    let s = monitor.step(&audit, now + chrono::Duration::minutes(1), |_| async { Ok(()) }).await.unwrap();
    assert!(s.pushed && !s.summary_sent);
    assert_eq!(sent.lock().unwrap().len(), 2, "tried again, not marked as sent");
}

#[tokio::test]
async fn without_telegram_there_is_no_summary_and_the_push_still_happens() {
    let (audit, _dir) = audit().await;
    let s = monitor(None)
        .step(&audit, at("2026-11-29T09:00:00Z"), |_| async { Ok(()) })
        .await
        .unwrap();
    assert!(s.pushed && !s.summary_sent);
}

#[tokio::test]
async fn the_summary_names_the_collectors_that_need_attention_and_the_forecaster_numbers() {
    let (audit, _dir) = audit().await;
    let now = at("2026-12-01T09:00:00Z");
    for id in 0..3 {
        audit.record_forecast(&forecast(id, 0.8, Some(0.6), now - chrono::Duration::days(1))).await.unwrap();
        audit.score_forecasts(MatchResult { match_id: id, winner: Some(1) }, now).await.unwrap();
    }
    audit.record_forecast(&fell_back(forecast(9, 0.5, Some(0.5), now), "no_model_file")).await.unwrap();
    let probe = Fixed(Probe {
        collectors: vec![run("pandascore-finished", Some("2026-11-30T00:00:00Z"))],
        tables: vec![],
    });
    let text = summary_text(&build_report(&audit, &probe, budget(), now).await.unwrap());
    assert!(text.contains("PandaScore finished Matches (stale)"), "{text}");
    assert!(text.contains("lgbm-ext 2026-11-01, 30 days: 4 forecasts, 3 scored, fallback 25.0%"), "{text}");
    assert!(text.contains("accuracy 100.0% (vs anchor +0.0 pp)"), "{text}");
    assert!(text.contains("n=3"), "{text}");
}
