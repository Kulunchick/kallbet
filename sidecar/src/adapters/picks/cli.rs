//! `kallbet-ai forecast [--event ID | --days N] [--variant V] [--json] [--collect]
//! [--db FILE] [--models DIR] [--tier T]`
//!
//! Without `--db` / `--models` / `--variant`, they come from the sidecar
//! configuration (`SIDECAR_CONFIG`): the feature store of the live bots
//! (`feature_store`, else `audit_file`) and the first `Forecaster` bot's models
//! directory, variant and Event tier. `--collect` first runs the PandaScore
//! upcoming pass (`PANDASCORE_TOKEN`) and, only with `SIDECAR_HLTV_ENABLED=true`
//! and through the shared guard (stop rule, budget), the HLTV pass.
use super::{Report, Window, forecast};
use crate::adapters::baseline::SystemClock;
use crate::adapters::feature_store::SqliteFeatureStore;
use crate::adapters::feature_store::collect::{
    self, FinishedSettings, HltvPageSource, PandaScoreHttp,
};
use crate::forecaster::live::{LiveForecaster, Variant};
use crate::{Clock, Config, Policy, Result};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const USAGE: &str = "usage: kallbet-ai forecast [--event HLTV_EVENT_ID | --days N] \
[--variant ensemble|lgbm-ext|logreg-ext] [--json] [--collect] [--db FILE] [--models DIR] [--tier s|a|b|c]\n\
defaults: --days 2; --db, --models, --variant and --tier from SIDECAR_CONFIG's first Forecaster bot \
(variant ensemble and tier s without one)";

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub window: Window,
    pub variant: Option<Variant>,
    pub json: bool,
    pub collect: bool,
    pub db: Option<PathBuf>,
    pub models: Option<PathBuf>,
    pub tier: Option<String>,
}

pub fn parse(args: &[String]) -> Result<Args> {
    let mut it = args.iter().map(String::as_str);
    let (mut event, mut days) = (None, None);
    let mut out = Args {
        window: Window::Days(2),
        variant: None,
        json: false,
        collect: false,
        db: None,
        models: None,
        tier: None,
    };
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag {
            "--event" => {
                let v = value()?;
                event = Some(
                    v.parse::<i64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| format!("--event: expected an HLTV event id, got {v:?}"))?,
                )
            }
            "--days" => {
                let v = value()?;
                days = Some(
                    v.parse::<i64>()
                        .ok()
                        .filter(|n| (1..=60).contains(n))
                        .ok_or_else(|| format!("--days: expected 1 to 60, got {v:?}"))?,
                )
            }
            "--variant" => {
                let v = value()?;
                out.variant = Some(
                    serde_json::from_value(serde_json::Value::String(v.to_owned())).map_err(
                        |_| {
                            format!(
                                "--variant: expected ensemble, lgbm-ext or logreg-ext, got {v:?}"
                            )
                        },
                    )?,
                )
            }
            "--tier" => {
                let v = value()?.to_lowercase();
                if !["s", "a", "b", "c"].contains(&v.as_str()) {
                    return Err(format!("--tier: expected s, a, b or c, got {v:?}").into());
                }
                out.tier = Some(v)
            }
            "--db" => out.db = Some(PathBuf::from(value()?)),
            "--models" => out.models = Some(PathBuf::from(value()?)),
            "--json" => out.json = true,
            "--collect" => out.collect = true,
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown option {other:?}\n{USAGE}").into()),
        }
    }
    out.window = match (event, days) {
        (Some(_), Some(_)) => {
            return Err(format!("--event and --days exclude each other\n{USAGE}").into());
        }
        (Some(e), None) => Window::Event(e),
        (None, Some(d)) => Window::Days(d),
        (None, None) => Window::Days(2),
    };
    Ok(out)
}

/// The paths, variant and tier to use: flags first, then the configuration.
struct Resolved {
    db: PathBuf,
    models: PathBuf,
    variant: Variant,
    tier: String,
}

fn resolve(args: &Args) -> Result<Resolved> {
    let config = match std::env::var("SIDECAR_CONFIG") {
        Ok(path)
            if args.db.is_none()
                || args.models.is_none()
                || args.variant.is_none()
                || args.tier.is_none() =>
        {
            match Config::load(&path) {
                Ok(c) => Some(c),
                Err(e) if args.db.is_some() && args.models.is_some() => {
                    tracing::warn!(error = %e, "SIDECAR_CONFIG not read; flags and defaults used");
                    None
                }
                Err(e) => return Err(format!("SIDECAR_CONFIG {path}: {e}").into()),
            }
        }
        _ => None,
    };
    let bot = config.as_ref().and_then(|c| {
        c.bots.iter().find_map(|b| match &b.policy {
            Policy::Forecaster {
                variant,
                models,
                event_tier,
            } => Some((*variant, models.clone(), event_tier.clone())),
            _ => None,
        })
    });
    let db = args
        .db
        .clone()
        .or_else(|| {
            config.as_ref().map(|c| {
                c.feature_store
                    .clone()
                    .unwrap_or_else(|| c.audit_file.clone())
            })
        })
        .ok_or_else(|| format!("no feature store: pass --db (or set SIDECAR_CONFIG)\n{USAGE}"))?;
    let models = args
        .models
        .clone()
        .or_else(|| bot.as_ref().map(|b| b.1.clone()))
        .ok_or_else(|| {
            format!("no models directory: pass --models (or configure a Forecaster bot in SIDECAR_CONFIG)\n{USAGE}")
        })?;
    Ok(Resolved {
        db,
        models,
        variant: args
            .variant
            .or_else(|| bot.as_ref().map(|b| b.0))
            .unwrap_or(Variant::Ensemble),
        tier: args
            .tier
            .clone()
            .or_else(|| bot.map(|b| b.2))
            .unwrap_or_else(|| "s".into()),
    })
}

/// The PandaScore upcoming pass (forced, whatever its interval) and, when
/// enabled, the HLTV pass through the shared guarded client.
async fn collect_now(
    store: &SqliteFeatureStore,
    db: &Path,
    clock: Arc<dyn Clock>,
) -> Result<String> {
    let token = std::env::var("PANDASCORE_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
        .ok_or("--collect needs PANDASCORE_TOKEN for the PandaScore upcoming pass")?;
    let source = PandaScoreHttp::new(token);
    let settings = FinishedSettings {
        interval: 0,
        ..FinishedSettings::default()
    };
    let now = clock.now().timestamp_micros();
    let r = collect::collect_upcoming(store, &source, now, &settings).await?;
    let mut note = format!(
        "PandaScore upcoming: {} pages, {} new, {} updated",
        r.pages, r.matches.inserted, r.matches.updated
    );
    match crate::adapters::feature_store::cli::hltv_source(db, clock.clone()).await {
        Ok(Some(pages)) => {
            let pages: &dyn HltvPageSource = &pages;
            match collect::collect_hltv(
                store,
                pages,
                clock.now().timestamp_micros(),
                &collect::HltvSettings::default(),
            )
            .await
            {
                Ok(r) => write!(note, "; HLTV: {r:?}")?,
                Err(e) => write!(note, "; HLTV pass failed: {e}")?,
            }
        }
        Ok(None) => note.push_str("; HLTV: not enabled (SIDECAR_HLTV_ENABLED), no request"),
        Err(e) => write!(note, "; HLTV client not available, no request: {e}")?,
    }
    Ok(note)
}

pub async fn run(args: &[String]) -> Result<String> {
    run_at(args, &SystemClock).await
}

/// [`run`] at the clock's instant (tests inject one).
pub async fn run_at(args: &[String], clock: &dyn Clock) -> Result<String> {
    let args = parse(args)?;
    let resolved = resolve(&args)?;
    if !resolved.db.exists() {
        return Err(format!("feature store {} does not exist", resolved.db.display()).into());
    }
    let store = SqliteFeatureStore::open(&resolved.db).await?;
    let collected = if args.collect {
        Some(collect_now(&store, &resolved.db, Arc::new(SystemClock)).await?)
    } else {
        None
    };
    let forecaster = LiveForecaster::load(resolved.variant, &resolved.models, &resolved.tier);
    let report = forecast(&store, &forecaster, args.window, clock.now()).await?;
    if args.json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }
    let mut out = table(&report, &forecaster.label());
    if let Some(note) = collected {
        writeln!(out, "collect: {note}")?;
    }
    Ok(out)
}

fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else {
        let mut s: String = text.chars().take(width.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn percent(p: f64) -> String {
    format!("{:.1}%", p * 100.0)
}

/// The human table.
pub fn table(report: &Report, label: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Forecast at {} by {label} ({}); {} upcoming Match(es); PandaScore list of {}",
        report.cutoff,
        report.model,
        report.matches.len(),
        report.upcoming_listed_at.as_deref().unwrap_or("never"),
    );
    for note in &report.model_notes {
        let _ = writeln!(out, "model note: {note}");
    }
    if report.matches.is_empty() {
        let _ = writeln!(
            out,
            "No upcoming Match with both teams known in {}.",
            report.window
        );
        return out;
    }
    let _ = writeln!(
        out,
        "{:<17} {:<4} {:<34} {:<20} {:>6}  {:<9} {:<11} MVP (top-3)",
        "Start (UTC)", "Fmt", "Match", "Pick", "p", "Flag", "Score"
    );
    for m in &report.matches {
        let start = m
            .start
            .replace('T', " ")
            .trim_end_matches(":00Z")
            .to_owned();
        let format = if m.format_known {
            m.format.to_owned()
        } else {
            format!("{}?", m.format)
        };
        let mut flags = vec![];
        if m.near_coin_flip == Some(true) {
            flags.push("coin");
        }
        if m.source != "forecaster" {
            flags.push(m.source);
        }
        if m.stale {
            flags.push("stale");
        }
        let score = m.score.as_ref().map_or("-".to_owned(), |s| {
            format!("{} {:.0}%", s.label, s.probability * 100.0)
        });
        let mvp = match &m.mvp {
            None => "-".to_owned(),
            Some(v) if v.top.is_empty() => "no lineup data".to_owned(),
            Some(v) => v
                .top
                .iter()
                .map(|p| p.nickname.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        };
        let _ = writeln!(
            out,
            "{:<17} {:<4} {:<34} {:<20} {:>6}  {:<9} {:<11} {}",
            cut(&start, 17),
            format,
            cut(&format!("{} vs {}", m.team_a, m.team_b), 34),
            cut(m.pick.as_deref().unwrap_or("-"), 20),
            m.p_pick.map_or("-".to_owned(), percent),
            flags.join(","),
            score,
            mvp
        );
    }
    let _ = writeln!(
        out,
        "coin = max(p, 1-p) < {:.0}%: take the underdog there only while behind the League leader.",
        report.near_coin_flip_threshold * 100.0
    );
    for m in &report.matches {
        if let Some(f) = &m.fallback {
            let _ = writeln!(
                out,
                "{} vs {}: {} decided ({})",
                m.team_a, m.team_b, m.source, f.reason
            );
        }
    }
    out
}
