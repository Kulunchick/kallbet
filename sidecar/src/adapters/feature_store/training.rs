//! The retrain job's training matrix (ticket #71): every stored finished
//! Match before a cutoff, with the `p3_all` and `p3_rw` features the live
//! forecaster computes for it (`forecaster_features`, the one feature code),
//! its label and its Event. The Python job (`scripts/retrain/`) only trains
//! on this file, so what it fits on is what the bot computes when it predicts.
//!
//! A Match's features are taken as of its own cutoff (`fs_matches.cutoff`,
//! Scheduled Start − 15 min or the actual start), from rows finished strictly
//! before it, exactly as a live request for that Match would see them.
//!
//! Event rules follow the research table (`kbml/table.py`, `lab/runner.rs`):
//! Event = PandaScore serie; a title naming an RMR or a Qualifier is a
//! qualifier; in scope = tier S/A, not a qualifier, Event begun on or after
//! 2024-07-29; block = scope, qualifier, sa_old (S/A before the scope), b, c
//! or other (no tier). Event begin and end are the earliest cutoff and the
//! latest finish of its Matches finished before the dump's cutoff: the store
//! keeps no unfinished Matches, so an Event still running counts as ended at
//! its latest result.
use super::SqliteFeatureStore;
use super::store::{StoreError, StoredMatch};
use crate::adapters::lab::is_qualifier;
use crate::forecaster::features::{Feature, LGBM_EXT_FEATURES, LOGREG_EXT_FEATURES};
use crate::forecaster_features::store::{FeatureRequest, FeatureRows, Timestamp};
use crate::forecaster_features::{P3_ALL, P3_RW, p3_all};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

/// The dump format the Python job reads.
pub const DUMP_FORMAT: &str = "kallbet-training/1";
/// First day of the evaluation scope (`kbml/table.py::SCOPE_FROM`).
pub const SCOPE_FROM: Timestamp = 1_722_211_200_000_000; // 2024-07-29T00:00:00Z

#[derive(Debug, Serialize)]
pub struct Columns {
    pub p3_all: Vec<&'static str>,
    pub p3_rw: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Dump {
    pub format: &'static str,
    /// Rows are the Matches finished strictly before this instant (UTC µs).
    pub cutoff: Timestamp,
    pub columns: Columns,
    pub antisymmetric: BTreeMap<&'static str, Vec<bool>>,
    pub rows: Vec<TrainingRow>,
}

#[derive(Debug, Serialize)]
pub struct TrainingRow {
    pub match_id: i64,
    pub event_id: i64,
    pub event: Option<String>,
    pub tier: Option<String>,
    pub qualifier: bool,
    pub in_scope: bool,
    pub block: &'static str,
    pub event_begins: Timestamp,
    pub event_ended: Timestamp,
    pub cutoff: Timestamp,
    pub finished_at: Timestamp,
    pub a_won: bool,
    /// `null` is a missing value (NaN).
    pub p3_all: Vec<Option<f64>>,
    pub p3_rw: Vec<Option<f64>>,
}

/// The Event a Match belongs to: its serie, else its own tournament, else itself.
fn event_id(m: &StoredMatch) -> i64 {
    m.serie_id
        .or(m.tournament_id.map(|t| -t))
        .unwrap_or(-m.match_id)
}

pub fn block(tier: Option<&str>, qualifier: bool, in_scope: bool) -> &'static str {
    if in_scope {
        "scope"
    } else if qualifier {
        "qualifier"
    } else {
        match tier {
            Some("s" | "a") => "sa_old",
            Some("b") => "b",
            Some("c") => "c",
            _ => "other",
        }
    }
}

fn flags(features: &[Feature]) -> Vec<bool> {
    features.iter().map(|f| f.antisymmetric).collect()
}

fn present(x: f64) -> Option<f64> {
    (!x.is_nan()).then_some(x)
}

/// Builds the matrix. `only`: restrict the rows to these Match ids (tests);
/// the history every row reads is the whole store either way. `threads`:
/// feature rows computed in parallel.
pub async fn dump(
    store: &SqliteFeatureStore,
    cutoff: Timestamp,
    only: Option<&HashSet<i64>>,
    threads: usize,
) -> Result<Dump, StoreError> {
    let matches: Vec<StoredMatch> = store
        .finished_matches()
        .await?
        .into_iter()
        .filter(|m| m.finished_at < cutoff)
        .collect();
    // Event facts from every Match before the cutoff, not just the selected rows.
    let mut events: BTreeMap<i64, (Timestamp, Timestamp, Option<String>, Option<String>)> =
        BTreeMap::new();
    for m in &matches {
        let e = events
            .entry(event_id(m))
            .or_insert((m.cutoff, m.finished_at, None, None));
        e.0 = e.0.min(m.cutoff);
        e.1 = e.1.max(m.finished_at);
        // As the research: the title and tier of the Event's first Match that names one.
        if e.2.is_none() {
            e.2.clone_from(&m.event);
        }
        if e.3.is_none() {
            e.3.clone_from(&m.tier);
        }
    }
    let selected: Vec<&StoredMatch> = matches
        .iter()
        .filter(|m| only.is_none_or(|ids| ids.contains(&m.match_id)))
        .collect();
    let requests: Vec<FeatureRequest> = selected
        .iter()
        .map(|m| FeatureRequest {
            match_id: Some(m.match_id),
            cutoff: m.cutoff,
            teams: m.teams.clone(),
            format: m.format,
            tier: m.tier.clone(),
        })
        .collect();
    let (shared, own) = store.batch_rows(&requests).await?;
    let features = compute(&shared, &requests, own, threads.max(1));
    let rw: Vec<usize> = P3_RW
        .iter()
        .map(|name| P3_ALL.iter().position(|c| c == name).expect("p3_rw ⊂ p3_all"))
        .collect();
    let rows = selected
        .into_iter()
        .zip(features)
        .map(|(m, all)| {
            let id = event_id(m);
            let (begins, ended, title, tier) = &events[&id];
            let qualifier = title.as_deref().is_some_and(is_qualifier);
            let in_scope = matches!(tier.as_deref(), Some("s" | "a"))
                && !qualifier
                && *begins >= SCOPE_FROM;
            TrainingRow {
                match_id: m.match_id,
                event_id: id,
                event: title.clone(),
                tier: tier.clone(),
                qualifier,
                in_scope,
                block: block(tier.as_deref(), qualifier, in_scope),
                event_begins: *begins,
                event_ended: *ended,
                cutoff: m.cutoff,
                finished_at: m.finished_at,
                a_won: m.a_won,
                p3_rw: rw.iter().map(|&i| present(all[i])).collect(),
                p3_all: all.into_iter().map(present).collect(),
            }
        })
        .collect();
    Ok(Dump {
        format: DUMP_FORMAT,
        cutoff,
        columns: Columns {
            p3_all: P3_ALL.to_vec(),
            p3_rw: P3_RW.to_vec(),
        },
        antisymmetric: BTreeMap::from([
            ("p3_all", flags(&LGBM_EXT_FEATURES)),
            ("p3_rw", flags(&LOGREG_EXT_FEATURES)),
        ]),
        rows,
    })
}

/// Whether the retrain job should run now, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub due: bool,
    pub reason: String,
}

/// The newest published model, as the due check reads it.
#[derive(Debug, Clone, Copy)]
pub struct Published {
    /// Its training cutoff.
    pub cutoff: Timestamp,
    /// When it was published (its training cutoff for a #65 export).
    pub created_at: Timestamp,
}

/// The schedule of the retrain job: due when there is no model, when the
/// newest one is `max_age` old (weekly), or when a tier S/A Event that is no
/// qualifier has a result after the model's cutoff and none in the last
/// `quiet` (the Event finished; the store has no unfinished Matches, so
/// "finished" is "quiet for that long"). A refused or failed run publishes
/// nothing, so the next check finds it due again.
pub fn retrain_due(
    matches: &[StoredMatch],
    newest: Option<Published>,
    now: Timestamp,
    max_age: Timestamp,
    quiet: Timestamp,
) -> Due {
    let Some(newest) = newest else {
        return Due {
            due: true,
            reason: "no published model".into(),
        };
    };
    if now - newest.created_at >= max_age {
        return Due {
            due: true,
            reason: format!(
                "the newest model is {} days old",
                (now - newest.created_at) / 86_400_000_000
            ),
        };
    }
    let mut last: BTreeMap<i64, &StoredMatch> = BTreeMap::new();
    for m in matches {
        let e = last.entry(event_id(m)).or_insert(m);
        if m.finished_at > e.finished_at {
            *e = m;
        }
    }
    let finished = last.values().find(|m| {
        matches!(m.tier.as_deref(), Some("s" | "a"))
            && !m.event.as_deref().is_some_and(is_qualifier)
            && m.finished_at >= newest.cutoff
            && m.finished_at + quiet <= now
    });
    match finished {
        Some(m) => Due {
            due: true,
            reason: format!(
                "Event {} ({}) finished after the newest model's cutoff",
                event_id(m),
                m.event.as_deref().unwrap_or("untitled")
            ),
        },
        None => Due {
            due: false,
            reason: "the newest model is recent and no Event finished since its cutoff".into(),
        },
    }
}

/// `p3_all` of every request, `threads` at a time; each thread holds one
/// copy of the shared history and swaps in each request's own rows.
fn compute(
    shared: &FeatureRows,
    requests: &[FeatureRequest],
    own: Vec<FeatureRows>,
    threads: usize,
) -> Vec<Vec<f64>> {
    let chunk = requests.len().div_ceil(threads).max(1);
    let mut own = own;
    let mut parts = vec![];
    while !own.is_empty() {
        let rest = own.split_off(chunk.min(own.len()));
        parts.push(std::mem::replace(&mut own, rest));
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = parts
            .into_iter()
            .zip(requests.chunks(chunk))
            .map(|(own, requests)| {
                scope.spawn(move || {
                    let mut rows = shared.clone();
                    requests
                        .iter()
                        .zip(own)
                        .map(|(request, mine)| {
                            rows.market = mine.market;
                            rows.vrs = mine.vrs;
                            rows.pages = mine.pages;
                            p3_all(request, &rows)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("feature thread panicked"))
            .collect()
    })
}
