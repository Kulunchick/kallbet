//! Ticket #73 (spec #67): the DP catch-up policy on a live bot. Opt-in per bot
//! through the config; it reads the published standing and nothing else about
//! the other Members; it refuses the raw anchor; a flipped pick says why in
//! the three interface languages. Seam 1: the real scheduler against the
//! in-process server, with the standing scripted behind the `standing` port.
mod support;
use async_trait::async_trait;
use chrono::Duration;
use kallbet::{
    domain::StageKind,
    poller,
    testing::{EventSnapshotBuilder, TEST_BOT_SECRET},
};
use kallbet_ai::{
    adapters::{
        http::HttpPlatform,
        lab::{Holdout, Lab, signals},
    },
    catchup::CatchUpConfig,
    promotion,
    *,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use support::Harness;

fn lab_from(needle: &str) -> Lab {
    let archive = adapters::backtest::ReplayArchive::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/backtest"),
    )
    .unwrap();
    let start = archive
        .stages
        .iter()
        .filter(|s| s.event.contains(needle) && s.event.contains("2026"))
        .map(|s| s.cutoff)
        .min()
        .unwrap();
    let mut lab = Lab::new(archive).unwrap();
    lab.signals = promotion::LIVE
        .iter()
        .map(|name| signals::by_name(name).unwrap())
        .collect();
    lab.holdout = Holdout {
        from: start,
        training_stages: vec![],
    };
    lab
}

async fn promoted_report(dir: &Path) -> PathBuf {
    let outcome = lab_from("Cologne").run().await.unwrap();
    let path = dir.join("report.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&outcome.report).unwrap()).unwrap();
    path
}

fn config(dir: &Path, base: &str, bots: Value, catch_up: Value) -> PathBuf {
    let path = dir.join("config.json");
    let vrs = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/vrs/standings_global_2026_11_02.md"
    );
    std::fs::write(
        &path,
        json!({"platform_url": base, "audit_file": dir.join("audit.db"), "vrs_files": [vrs],
               "bots": bots, "catch_up": catch_up})
        .to_string(),
    )
    .unwrap();
    path
}

fn bot(key: &str, policy: Value, invite: &str) -> Value {
    json!({"bot_key": key, "nickname": key, "invite_links": [invite], "policy": policy})
}

// ---------------------------------------------------------------- configuration

fn load(bots: Value, catch_up: Value) -> Result<Config> {
    let dir = tempfile::tempdir().unwrap();
    Config::load(config(dir.path(), "http://localhost", bots, catch_up))
}

#[test]
fn the_catch_up_policy_is_opt_in_and_refuses_what_cannot_be_calibrated() {
    let promoted = json!({"Promoted": {"name": "rating_calibration", "report": "r.json"}});
    // Off unless a bot is listed; the default model is favourite followers with 10% noise.
    let config = load(json!([bot("a", promoted.clone(), "")]), json!({})).unwrap();
    assert!(config.catch_up.is_empty());
    let config = load(json!([bot("a", promoted.clone(), "")]), json!({"a": {}})).unwrap();
    assert_eq!(config.catch_up["a"], CatchUpConfig::default());
    assert_eq!(config.catch_up["a"].noise, 0.10);
    assert!(!config.catch_up["a"].allow_raw_anchor);

    // A bot whose only probability is the raw anchor: refused at start-up.
    let e = load(json!([bot("a", json!("VrsOnly"), "")]), json!({"a": {}})).unwrap_err();
    assert!(e.to_string().contains("raw anchor"), "{e}");
    // Not even allow_raw_anchor lets a bot without a promoted probability run it.
    let e = load(
        json!([bot("a", json!("HybridAnchored"), "")]),
        json!({"a": {"allow_raw_anchor": true}}),
    )
    .unwrap_err();
    assert!(e.to_string().contains("calibrated"), "{e}");
    // Unknown bot, unknown field, silly noise.
    assert!(load(json!([bot("a", promoted.clone(), "")]), json!({"b": {}})).is_err());
    assert!(load(json!([bot("a", promoted.clone(), "")]), json!({"a": {"x": 1}})).is_err());
    assert!(load(json!([bot("a", promoted, "")]), json!({"a": {"noise": 0.9}})).is_err());
}

// ---------------------------------------------------------------- live decisions

/// The real platform, with the standing scripted.
struct Scripted {
    inner: HttpPlatform,
    standing: Mutex<Option<Standing>>,
    asked: Mutex<usize>,
}
#[async_trait]
impl LeaguePlatform for Scripted {
    async fn login(&self, bot: &BotProfile) -> Result<String> {
        self.inner.login(bot).await
    }
    async fn join(&self, token: &str, invite: &str) -> Result<Join> {
        self.inner.join(token, invite).await
    }
    async fn leagues(&self, token: &str) -> Result<Vec<i64>> {
        self.inner.leagues(token).await
    }
    async fn matches(&self, token: &str, league: i64) -> Result<Vec<(Match, bool)>> {
        self.inner.matches(token, league).await
    }
    async fn match_cards(&self, token: &str, league: i64) -> Result<Vec<MatchCard>> {
        self.inner.match_cards(token, league).await
    }
    async fn submit(&self, token: &str, league: i64, game: i64, pick: &Prediction) -> Result<()> {
        self.inner.submit(token, league, game, pick).await
    }
    async fn standing(&self, _: &str, _: i64) -> Result<Option<Standing>> {
        *self.asked.lock().unwrap() += 1;
        Ok(self.standing.lock().unwrap().clone())
    }
}

struct Live {
    h: Harness,
    sidecar: Sidecar,
    platform: Arc<Scripted>,
    human: kallbet::testing::TestClient,
    path: String,
    start: Instant,
    _dir: tempfile::TempDir,
}

async fn live(standing: Standing) -> Live {
    let h = Harness::new().await;
    let dir = tempfile::tempdir().unwrap();
    let report = promoted_report(dir.path()).await;
    let now: Instant = "2026-11-24T00:00:00Z".parse().unwrap();
    h.app.clock.set(now);
    let start = now + Duration::hours(4);
    h.app.source.put_event(
        EventSnapshotBuilder::new(99, "Major")
            .stage(StageKind::Swiss, "Stage 1")
            .swiss_match(42, (1, 0, 0), "MOUZ", "Vitality", start)
            .build(now),
    );
    let human = h.app.user("Alice").await;
    let league = human
        .post("/api/leagues", &json!({"name": "Friends", "event_id": 99}))
        .await
        .json();
    let id = league["id"].as_i64().unwrap();
    let invite = format!("{}/join/{}", h.base, league["invite_token"].as_str().unwrap());
    poller::tick(&h.app.state).await;
    let promoted = json!({"Promoted": {"name": "rating_calibration", "report": report}});
    let path = config(
        dir.path(),
        &h.base,
        json!([bot("plainbot", promoted.clone(), &invite), bot("dpbot", promoted, &invite)]),
        json!({"dpbot": {}}),
    );
    let mut sidecar = Sidecar::from_config(
        Config::load(path).unwrap(),
        TEST_BOT_SECRET.into(),
        h.clock(),
    )
    .await
    .unwrap();
    let platform = Arc::new(Scripted {
        inner: HttpPlatform::new(&h.base, TEST_BOT_SECRET.into()).unwrap(),
        standing: Mutex::new(Some(standing)),
        asked: Mutex::new(0),
    });
    sidecar.ports.platform = platform.clone();
    sidecar.ports.odds = h.scripts.clone();
    sidecar.ports.context = h.scripts.clone();
    sidecar.ports.llm = h.scripts.clone();
    Live {
        h,
        sidecar,
        platform,
        human,
        path: format!("/api/leagues/{id}/matches"),
        start,
        _dir: dir,
    }
}

impl Live {
    /// Both bots' revealed picks on Match 42, after a human's early Reveal.
    async fn picks(&mut self) -> (Value, Value) {
        let at = self.start - Duration::minutes(22);
        assert_eq!(self.h.tick(&mut self.sidecar, at).await.unwrap(), 2);
        let put = self
            .human
            .put(&format!("{}/42/prediction", self.path), &json!({"team_id": 2}))
            .await;
        assert!(put.status.is_success());
        self.h.app.clock.advance(Duration::minutes(5));
        let view = self.human.get(&self.path).await.json();
        let revealed = view["stages"][0]["groups"][0]["matches"][0]["predictions"]["revealed"]
            .as_array()
            .unwrap()
            .clone();
        let by = |nickname: &str| {
            revealed
                .iter()
                .find(|p| p["nickname"] == nickname)
                .unwrap_or_else(|| panic!("{nickname}: {revealed:?}"))
                .clone()
        };
        (by("plainbot"), by("dpbot"))
    }
}

#[tokio::test]
async fn a_trailing_bot_with_one_result_to_come_takes_the_underdog_and_says_why_in_three_languages() {
    // One point behind the leader, and this Match is the last result to come.
    let mut l = live(Standing {
        own: 3,
        opponents: vec![4],
        unpublished: 1,
    })
    .await;
    let (plain, dp) = l.picks().await;
    assert_ne!(plain["team_id"], dp["team_id"], "{plain} {dp}");
    // The honest chance of the team it now picks is stated, not the favourite's.
    let (p_plain, p_dp) = (
        plain["rationale"]["p_win"].as_f64().unwrap(),
        dp["rationale"]["p_win"].as_f64().unwrap(),
    );
    assert!((p_plain + p_dp - 1.0).abs() < 1e-9, "{p_plain} {p_dp}");
    assert!(p_dp < 0.5);
    let summary = &dp["rationale"]["summary"];
    assert!(summary["en"].as_str().unwrap().starts_with("Catch-up:"), "{summary}");
    assert!(summary["ru"].as_str().unwrap().starts_with("Погоня:"), "{summary}");
    assert!(summary["uk"].as_str().unwrap().starts_with("Наздоганяння:"), "{summary}");
    // The plain bot never asked for the standing; the opted-in bot did.
    assert_eq!(*l.platform.asked.lock().unwrap(), 1);
    assert!(l.sidecar.audit.failures().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_leading_bot_keeps_its_pick_and_one_without_a_standing_too() {
    let mut l = live(Standing {
        own: 8,
        opponents: vec![4, 2],
        unpublished: 1,
    })
    .await;
    let (plain, dp) = l.picks().await;
    assert_eq!(plain["team_id"], dp["team_id"]);
    assert_eq!(plain["rationale"], dp["rationale"]);

    // The platform gives no standing: the promoted pick stands.
    let mut l = live(Standing {
        own: 3,
        opponents: vec![4],
        unpublished: 1,
    })
    .await;
    *l.platform.standing.lock().unwrap() = None;
    let (plain, dp) = l.picks().await;
    assert_eq!(plain["team_id"], dp["team_id"]);
}
