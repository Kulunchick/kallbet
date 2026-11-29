//! `kallbet-ai feature-store <command> --db FILE ...`
//!
//! ```text
//! backfill --archive DIR     import the research archive once (read-only; idempotent)
//! collect [--loop SECONDS]   PandaScore finished Matches (PANDASCORE_TOKEN); HLTV once #68 lands
//! counts                     rows per table and the collector state
//! clear-hltv-stop            resume HLTV collection after the operator checked a stop
//! ```
use super::collect::{self, FinishedSettings, PandaScoreHttp};
use super::{SqliteFeatureStore, backfill::backfill, store::micros};
use crate::{Clock, Result, adapters::baseline::SystemClock};
use std::{fmt::Write, path::PathBuf, time::Duration};
use tracing::{error, info, warn};

pub const USAGE: &str = "usage: kallbet-ai feature-store (backfill --archive DIR | collect [--loop SECONDS] | counts | clear-hltv-stop) --db FILE";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Backfill { archive: PathBuf },
    Collect { every: Option<u64> },
    Counts,
    ClearHltvStop,
}

pub fn parse(args: &[String]) -> Result<(Command, PathBuf)> {
    let mut it = args.iter().map(String::as_str);
    let name = it.next().ok_or(USAGE)?;
    let (mut db, mut archive, mut every) = (None, None, None);
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag {
            "--db" => db = Some(PathBuf::from(value()?)),
            "--archive" => archive = Some(PathBuf::from(value()?)),
            "--loop" => {
                every = Some(
                    value()?
                        .parse::<u64>()
                        .map_err(|e| format!("--loop: {e}"))?,
                )
            }
            other => return Err(format!("unknown option {other:?}\n{USAGE}").into()),
        }
    }
    let db = db.ok_or_else(|| format!("--db is required\n{USAGE}"))?;
    let command = match name {
        "backfill" => Command::Backfill {
            archive: archive.ok_or_else(|| format!("backfill needs --archive\n{USAGE}"))?,
        },
        "collect" => Command::Collect { every },
        "counts" => Command::Counts,
        "clear-hltv-stop" => Command::ClearHltvStop,
        other => return Err(format!("unknown feature-store command {other:?}\n{USAGE}").into()),
    };
    Ok((command, db))
}

async fn counts(store: &SqliteFeatureStore) -> Result<String> {
    let mut out = String::new();
    for (table, n) in store.counts().await? {
        writeln!(out, "{table:<26} {n:>8}")?;
    }
    for name in [collect::PANDASCORE, collect::HLTV] {
        let s = collect::state(store, name).await?;
        writeln!(
            out,
            "{name:<26} last run {:?}, watermark {:?}, stopped {:?}",
            s.last_run_at, s.watermark, s.stop_reason
        )?;
    }
    Ok(out)
}

pub async fn run(args: &[String]) -> Result<String> {
    let (command, db) = parse(args)?;
    let store = SqliteFeatureStore::open(&db).await?;
    let clock = SystemClock;
    match command {
        Command::Backfill { archive } => {
            let report = backfill(&store, &archive, micros(clock.now())).await?;
            Ok(format!(
                "backfill from {}\n{report}{}",
                archive.display(),
                counts(&store).await?
            ))
        }
        Command::Counts => counts(&store).await,
        Command::ClearHltvStop => Ok(if collect::clear_hltv_stop(&store).await? {
            "HLTV stop cleared".into()
        } else {
            "HLTV collection was not stopped".into()
        }),
        Command::Collect { every } => {
            let token = std::env::var("PANDASCORE_TOKEN")
                .ok()
                .filter(|t| !t.is_empty())
                .ok_or("PANDASCORE_TOKEN is required for the PandaScore collector")?;
            let source = PandaScoreHttp::new(token);
            let settings = FinishedSettings::default();
            warn!("HLTV page source not wired yet (ticket #68): HLTV collection skipped");
            loop {
                match collect::collect_finished(&store, &source, micros(clock.now()), &settings)
                    .await
                {
                    Ok(r) => info!(?r, "feature store collect pass"),
                    Err(e) if every.is_some() => {
                        error!(error = %e, "feature store collect pass failed")
                    }
                    Err(e) => return Err(e.into()),
                }
                let Some(seconds) = every else { break };
                tokio::time::sleep(Duration::from_secs(seconds.max(60))).await;
            }
            counts(&store).await
        }
    }
}
