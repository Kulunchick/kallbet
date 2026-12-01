//! `kallbet-ai feature-store <command> --db FILE ...`
//!
//! ```text
//! backfill --archive DIR     import the research archive once (read-only; idempotent)
//! collect [--loop SECONDS]   PandaScore finished and upcoming Matches (PANDASCORE_TOKEN) and, with
//!                            SIDECAR_HLTV_ENABLED=true, HLTV pages through the shared client
//! counts                     rows per table and the collector state
//! dump --out FILE [--cutoff RFC3339] [--threads N] [--no-cache]
//!                            the retrain job's training matrix (#71): every stored
//!                            finished Match before the cutoff (default now) with its
//!                            p3_all / p3_rw features, label and Event, as JSON. A
//!                            Match whose inputs did not change since an earlier dump
//!                            takes its features from fs_feature_cache.
//! retrain-due --models DIR [--max-age-days 7] [--quiet-hours 24]
//!                            prints `due: <why>` or `not due: <why>` (#71 schedule)
//! ```
//!
//! The HLTV stop, budget and pacing are the shared client's (ticket #68):
//! `kallbet-ai hltv status | stops | clear-stop --db FILE`.
use super::collect::{self, FinishedSettings, GuardedPages, HltvPageSource, PandaScoreHttp};
use super::{SqliteFeatureStore, backfill::backfill, store::micros, training};
use crate::adapters::hltv::{
    HLTV_ORIGIN, HltvScheduler, HltvSettings, OperatorAlert, SqliteGuardStore,
};
use crate::{Clock, Result, adapters::baseline::SystemClock};
use std::{fmt::Write, path::PathBuf, sync::Arc, time::Duration};
use tracing::{error, info, warn};

pub const USAGE: &str = "usage: kallbet-ai feature-store (backfill --archive DIR | collect [--loop SECONDS] | counts \
| dump --out FILE [--cutoff RFC3339] [--threads N] [--no-cache] | retrain-due --models DIR [--max-age-days N] [--quiet-hours N]) --db FILE";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Backfill {
        archive: PathBuf,
    },
    Collect {
        every: Option<u64>,
    },
    Counts,
    Dump {
        out: PathBuf,
        cutoff: Option<crate::Instant>,
        threads: usize,
        no_cache: bool,
    },
    RetrainDue {
        models: PathBuf,
        max_age_days: i64,
        quiet_hours: i64,
    },
}

fn positive(flag: &str, text: &str) -> Result<i64> {
    text.parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("{flag}: expected a positive number, got {text:?}").into())
}

pub fn parse(args: &[String]) -> Result<(Command, PathBuf)> {
    let mut it = args.iter().map(String::as_str);
    let name = it.next().ok_or(USAGE)?;
    let (mut db, mut archive, mut every) = (None, None, None);
    let (mut out, mut cutoff, mut models, mut threads) = (None, None, None, None);
    let (mut max_age_days, mut quiet_hours, mut no_cache) = (7, 24, false);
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
            "--no-cache" => no_cache = true,
            "--out" => out = Some(PathBuf::from(value()?)),
            "--models" => models = Some(PathBuf::from(value()?)),
            "--cutoff" => {
                let text = value()?;
                cutoff = Some(
                    chrono::DateTime::parse_from_rfc3339(text)
                        .map_err(|e| format!("--cutoff {text:?}: {e}"))?
                        .to_utc(),
                )
            }
            "--threads" => threads = Some(positive(flag, value()?)? as usize),
            "--max-age-days" => max_age_days = positive(flag, value()?)?,
            "--quiet-hours" => quiet_hours = positive(flag, value()?)?,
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
        "dump" => Command::Dump {
            out: out.ok_or_else(|| format!("dump needs --out\n{USAGE}"))?,
            cutoff,
            threads: threads.unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
            }),
            no_cache,
        },
        "retrain-due" => Command::RetrainDue {
            models: models.ok_or_else(|| format!("retrain-due needs --models\n{USAGE}"))?,
            max_age_days,
            quiet_hours,
        },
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
pub(crate) async fn hltv_source(db: &std::path::Path, clock: Arc<dyn Clock>) -> Result<Option<GuardedPages>> {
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
        Command::Dump {
            out,
            cutoff,
            threads,
            no_cache,
        } => {
            let cutoff = micros(cutoff.unwrap_or_else(|| clock.now()));
            let started = std::time::Instant::now();
            let cache = if no_cache {
                training::Cache::Off
            } else {
                training::Cache::Use
            };
            let dump = training::dump(&store, cutoff, None, threads, cache).await?;
            write_atomically(&out, &serde_json::to_vec(&dump)?)?;
            Ok(format!(
                "dump: {} rows ({} computed, {} cached) as of {} into {} ({:.0} s, {threads} threads)",
                dump.rows.len(),
                dump.stats.computed,
                dump.stats.cached,
                chrono::DateTime::from_timestamp_micros(cutoff).unwrap_or_default(),
                out.display(),
                started.elapsed().as_secs_f64()
            ))
        }
        Command::RetrainDue {
            models,
            max_age_days,
            quiet_hours,
        } => {
            let due = training::retrain_due(
                &store.finished_matches().await?,
                newest_published(&models),
                micros(clock.now()),
                max_age_days * 86_400_000_000,
                quiet_hours * 3_600_000_000,
            );
            let verdict = if due.due { "due" } else { "not due" };
            Ok(format!("{verdict}: {}", due.reason))
        }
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

/// The older of the newest valid `lgbm-ext` and `logreg-ext` (the job
/// retrains both together), `None` while either has none.
pub fn newest_published(models: &std::path::Path) -> Option<training::Published> {
    [crate::forecaster::LGBM, crate::forecaster::LOGREG]
        .iter()
        .map(|name| {
            let m = crate::forecaster::models::load_newest(models, name)
                .model
                .ok()?;
            Some(training::Published {
                cutoff: micros(m.cutoff()),
                created_at: micros(m.created_at().unwrap_or(m.cutoff())),
            })
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .min_by_key(|p| p.created_at)
}

/// Writes `bytes` to `path` through a temporary file beside it, synced, then
/// renamed over `path`: a reader sees the old file or the whole new one.
fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let tmp = path.with_extension("partial");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(())
}
