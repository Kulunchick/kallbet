//! `kallbet-ai feature-store <command> --db FILE ...`
//!
//! ```text
//! backfill --archive DIR     import the research archive once (read-only; idempotent)
//! collect [--loop SECONDS]   PandaScore finished and upcoming Matches (PANDASCORE_TOKEN) and, with
//!                            SIDECAR_HLTV_ENABLED=true, HLTV pages through the shared client
//! counts                     rows per table and the collector state
//! ```
//!
//! The HLTV stop, budget and pacing are the shared client's (ticket #68):
//! `kallbet-ai hltv status | stops | clear-stop --db FILE`.
use super::collect::{self, FinishedSettings, GuardedPages, HltvPageSource, PandaScoreHttp};
use super::{SqliteFeatureStore, backfill::backfill, store::micros};
use crate::adapters::hltv::{
    HLTV_ORIGIN, HltvScheduler, HltvSettings, OperatorAlert, SqliteGuardStore,
};
use crate::{Clock, Result, adapters::baseline::SystemClock};
use std::{fmt::Write, path::PathBuf, sync::Arc, time::Duration};
use tracing::{error, info, warn};

pub const USAGE: &str = "usage: kallbet-ai feature-store (backfill --archive DIR | collect [--loop SECONDS] | counts) --db FILE";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Backfill { archive: PathBuf },
    Collect { every: Option<u64> },
    Counts,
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
        other => return Err(format!("unknown feature-store command {other:?}\n{USAGE}").into()),
    };
    Ok((command, db))
}

async fn counts(store: &SqliteFeatureStore) -> Result<String> {
    let mut out = String::new();
    for (table, n) in store.counts().await? {
        writeln!(out, "{table:<26} {n:>8}")?;
    }
    let s = collect::state(store, collect::PANDASCORE).await?;
    writeln!(
        out,
        "{:<26} last run {:?}, watermark {:?}",
        collect::PANDASCORE,
        s.last_run_at,
        s.watermark
    )?;
    Ok(out)
}

/// The HLTV page source of this process: the shared guarded client over the
/// same SQLite file, when `SIDECAR_HLTV_ENABLED=true` (and the build has the
/// impersonating transport).
async fn hltv_source(db: &std::path::Path, clock: Arc<dyn Clock>) -> Result<Option<GuardedPages>> {
    let settings = HltvSettings::from_env()?;
    if !settings.enabled {
        info!("SIDECAR_HLTV_ENABLED is not true: HLTV collection skipped");
        return Ok(None);
    }
    let seed = clock.now().timestamp_nanos_opt().unwrap_or_default() as u64;
    let ios = settings.ios_version_or(seed);
    let http = hltv_client::build_transport(HLTV_ORIGIN, ios.major)?;
    let scheduler = HltvScheduler::new(
        &settings,
        ios,
        http,
        Arc::new(SqliteGuardStore::open(db).await?),
        Arc::new(OperatorAlert::new(&settings)),
        clock,
        Arc::new(hltv_client::TokioPause),
    )?;
    Ok(Some(GuardedPages::new(scheduler.client(), HLTV_ORIGIN)))
}

pub async fn run(args: &[String]) -> Result<String> {
    let (command, db) = parse(args)?;
    let store = SqliteFeatureStore::open(&db).await?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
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
        Command::Collect { every } => {
            let token = std::env::var("PANDASCORE_TOKEN")
                .ok()
                .filter(|t| !t.is_empty())
                .ok_or("PANDASCORE_TOKEN is required for the PandaScore collector")?;
            let source = PandaScoreHttp::new(token);
            let settings = FinishedSettings::default();
            let hltv = match hltv_source(&db, clock.clone()).await {
                Ok(source) => source,
                Err(e) => {
                    warn!(error = %e, "HLTV client not available: HLTV collection skipped");
                    None
                }
            };
            let hltv_settings = collect::HltvSettings::default();
            loop {
                let now = micros(clock.now());
                match collect::collect_finished(&store, &source, now, &settings).await {
                    Ok(r) => info!(?r, "PandaScore collect pass"),
                    Err(e) if every.is_some() => {
                        error!(error = %e, "PandaScore collect pass failed")
                    }
                    Err(e) => return Err(e.into()),
                }
                match collect::collect_upcoming(&store, &source, now, &settings).await {
                    Ok(r) => info!(?r, "PandaScore upcoming pass"),
                    Err(e) if every.is_some() => {
                        error!(error = %e, "PandaScore upcoming pass failed")
                    }
                    Err(e) => return Err(e.into()),
                }
                if let Some(pages) = &hltv {
                    let pages: &dyn HltvPageSource = pages;
                    match collect::collect_hltv(&store, pages, micros(clock.now()), &hltv_settings)
                        .await
                    {
                        Ok(r) => info!(?r, "HLTV collect pass"),
                        Err(e) if every.is_some() => error!(error = %e, "HLTV collect pass failed"),
                        Err(e) => return Err(e.into()),
                    }
                }
                let Some(seconds) = every else { break };
                tokio::time::sleep(Duration::from_secs(seconds.max(60))).await;
            }
            counts(&store).await
        }
    }
}
