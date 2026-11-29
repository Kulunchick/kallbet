//! `kallbet-ai hltv ...`: the operator's view of HLTV collection.
//!
//! ```text
//! kallbet-ai hltv status                   the open stop (if any), today's requests and the settings
//! kallbet-ai hltv stops                    every stop, with when and how it was cleared
//! kallbet-ai hltv clear-stop [--note TEXT] clear the open stop; requests may resume
//! ```
//!
//! Each takes `--db PATH` (the sidecar's SQLite file); without it the
//! `audit_file` of `SIDECAR_CONFIG` is used. None of them sends a request.

use super::{HltvSettings, SqliteGuardStore, alert_text};
use crate::{Clock, Result};
use hltv_client::{GuardStore, utc_day};
use std::path::PathBuf;

pub const USAGE: &str =
    "usage: kallbet-ai hltv (status | stops | clear-stop [--note TEXT]) [--db PATH]";

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Status,
    Stops,
    ClearStop { note: String },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub action: Action,
    pub db: Option<PathBuf>,
}

pub fn parse(args: &[String]) -> Result<Options> {
    let mut it = args.iter();
    let action = it.next().map(String::as_str);
    let mut note = None;
    let mut db = None;
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value\n{USAGE}"));
        match arg.as_str() {
            "--note" => note = Some(value()?),
            "--db" => db = Some(PathBuf::from(value()?)),
            other => return Err(format!("unknown hltv option {other:?}\n{USAGE}").into()),
        }
    }
    let action = match (action, note) {
        (Some("status"), None) => Action::Status,
        (Some("stops"), None) => Action::Stops,
        (Some("clear-stop"), note) => Action::ClearStop {
            note: note.unwrap_or_else(|| "cleared by the operator".into()),
        },
        _ => return Err(USAGE.into()),
    };
    Ok(Options { action, db })
}

/// Runs the command against the store; returns what to print.
pub async fn run_with(
    options: &Options,
    store: &SqliteGuardStore,
    settings: &HltvSettings,
    clock: &dyn Clock,
) -> Result<String> {
    let now = clock.now();
    Ok(match &options.action {
        Action::Status => {
            let day = utc_day(now);
            let spent = store.spent(&day).await?;
            let stop = match store.open_stop().await? {
                Some(stop) => format!("STOPPED: {}", alert_text(&stop)),
                None => "not stopped".into(),
            };
            format!(
                "hltv: {stop}\nhltv: requests {day}: {spent}/{} | enabled={} concurrency={} min_interval={}s impersonation={}",
                settings.daily_budget,
                settings.enabled,
                settings.concurrency,
                settings.min_interval.as_secs(),
                hltv_client::impersonation_available(),
            )
        }
        Action::Stops => {
            let rows = store.stops().await?;
            if rows.is_empty() {
                return Ok("hltv: no stop recorded".into());
            }
            rows.iter()
                .map(|r| {
                    let cleared = match (&r.cleared_at, &r.cleared_note) {
                        (Some(at), note) => format!(
                            "cleared {} ({})",
                            at.to_rfc3339(),
                            note.as_deref().unwrap_or("")
                        ),
                        (None, _) => "OPEN".into(),
                    };
                    format!("#{} {} | {cleared}", r.id, r.stop)
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Action::ClearStop { note } => {
            let cleared = store.clear_stop(now, note).await?;
            // Tell the operator's chat as well; a failed send is only logged.
            if let (Some(config), Some(last)) = (&settings.telegram, cleared.last()) {
                super::TelegramAlert::new(config.clone())
                    .send(&super::telegram::cleared_message(&last.stop, now, note))
                    .await;
            }
            if cleared.is_empty() {
                "hltv: no open stop".into()
            } else {
                format!(
                    "hltv: cleared {} stop(s); requests may resume (last: {})",
                    cleared.len(),
                    cleared.last().expect("not empty").stop
                )
            }
        }
    })
}

/// `kallbet-ai hltv ...` from the environment.
pub async fn run(args: &[String], clock: &dyn Clock) -> Result<String> {
    let options = parse(args)?;
    let db = match &options.db {
        Some(db) => db.clone(),
        None => {
            let settings = crate::adapters::production::Settings::from_env()?;
            crate::Config::load(&settings.config_path)?.audit_file
        }
    };
    let store = SqliteGuardStore::open(&db).await?;
    run_with(&options, &store, &HltvSettings::from_env()?, clock).await
}
