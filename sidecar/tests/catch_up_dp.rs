//! Ticket #73: the Signal Lab evaluates the DP catch-up policy in simulated
//! Leagues (`leagues::dp_report`), beside the 40-60 rule's report.
use kallbet_ai::{
    adapters::{
        backtest::ReplayArchive,
        lab::{Lab, leagues},
    },
    catchup::CatchUpConfig,
};
use std::path::Path;

fn lab() -> Lab {
    Lab::new(
        ReplayArchive::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/backtest"))
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn the_lab_refuses_the_dp_on_the_raw_anchor_unless_configured() {
    let report = leagues::dp_report(&lab(), 42, 16, &CatchUpConfig::default())
        .await
        .unwrap();
    assert!(report.contains("Not run (RawAnchor)"), "{report}");
    assert!(!report.contains("| 4 | dp |"));
}

#[tokio::test]
async fn the_dp_is_reported_beside_plain_against_the_same_opponents() {
    let cfg = CatchUpConfig {
        allow_raw_anchor: true,
        ..Default::default()
    };
    let lab = lab();
    let report = leagues::dp_report(&lab, 42, 8, &cfg).await.unwrap();
    assert_eq!(report, leagues::dp_report(&lab, 42, 8, &cfg).await.unwrap());
    for label in [
        "Favourite follower (10% noise)",
        "Market only",
        "| 4 | plain |",
        "| 4 | dp |",
        "| 12 | plain |",
        "| 12 | dp |",
        "| 12 | dp − plain |",
        "raw anchor",
    ] {
        assert!(report.contains(label), "{label}\n{report}");
    }
    // The 40-60 report is not touched by it.
    let before = leagues::report(&lab, 42, 8).await.unwrap();
    assert!(!before.contains("dp"));
}
