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
use crate::forecaster_features::{FEATURE_CODE_VERSION, P3_ALL, P3_RW, p3_all};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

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
    /// How the rows' features were obtained (not written to the file).
    #[serde(skip)]
    pub stats: DumpStats,
}

/// Feature rows computed now and taken from the cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DumpStats {
    pub computed: usize,
    pub cached: usize,
}

/// Whether [`dump`] uses the feature cache (`fs_feature_cache`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// Reuse rows whose inputs are unchanged; store the new ones.
    Use,
    /// Compute every row; read and write nothing.
    Off,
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
    cache: Cache,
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
    let (features, stats) =
        cached_compute(store, &shared, &requests, own, threads, cache).await?;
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
        stats,
    })
}

/// The cache key of the feature code: its version and p3_all's columns.
pub fn feature_key() -> String {
    let mut h = Sha256::new();
    h.update(format!("p3_all/{FEATURE_CODE_VERSION}\n").as_bytes());
    for f in LGBM_EXT_FEATURES {
        h.update(format!("{} {}\n", f.name, f.antisymmetric).as_bytes());
    }
    hex::encode(h.finalize())
}

/// Running hashes of the shared history in visibility order, so the digest
/// of "every history row visible before `cutoff`" is one binary search.
struct Prefix {
    times: Vec<Timestamp>,
    chain: Vec<[u8; 32]>,
}

impl Prefix {
    fn new(shared: &FeatureRows) -> Result<Self, StoreError> {
        let mut items: Vec<(Timestamp, u8, Vec<u8>)> = vec![];
        for r in &shared.results {
            items.push((r.finished_at, 0, serde_json::to_vec(r)?));
        }
        for r in &shared.hltv {
            items.push((r.finished_at, 1, serde_json::to_vec(r)?));
        }
        for w in &shared.ranking_weeks {
            items.push((w.observed_at, 2, serde_json::to_vec(w)?));
        }
        for b in &shared.rank_badges {
            items.push((b.observed_at, 3, serde_json::to_vec(b)?));
        }
        items.sort_unstable();
        let mut chain = Vec::with_capacity(items.len());
        let mut last = [0u8; 32];
        for (_, kind, bytes) in &items {
            let mut h = Sha256::new();
            h.update(last);
            h.update([*kind]);
            h.update((bytes.len() as u64).to_le_bytes());
            h.update(bytes);
            last = h.finalize().into();
            chain.push(last);
        }
        Ok(Self {
            times: items.iter().map(|(t, ..)| *t).collect(),
            chain,
        })
    }

    /// The hash of every history row visible strictly before `cutoff`.
    fn before(&self, cutoff: Timestamp) -> [u8; 32] {
        match self.times.partition_point(|&t| t < cutoff) {
            0 => [0; 32],
            n => self.chain[n - 1],
        }
    }
}

/// Everything a Match's feature row is computed from: the feature code, the
/// request, the visible history and the request's own rows.
fn request_digest(
    key: &str,
    prefix: &Prefix,
    request: &FeatureRequest,
    own: &FeatureRows,
) -> Result<String, StoreError> {
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    h.update(serde_json::to_vec(request)?);
    h.update(prefix.before(request.cutoff));
    h.update(serde_json::to_vec(own)?);
    Ok(hex::encode(h.finalize()))
}

/// The exact bits (NaN included): JSON text would not round-trip every f64.
fn to_blob(values: &[f64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn from_blob(bytes: &[u8]) -> Option<Vec<f64>> {
    (bytes.len() == 8 * P3_ALL.len()).then(|| {
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| f64::from_le_bytes(*c))
            .collect()
    })
}

/// p3_all of every request: from the cache where the digest of its inputs
/// matches the stored one, computed (and stored) otherwise.
async fn cached_compute(
    store: &SqliteFeatureStore,
    shared: &FeatureRows,
    requests: &[FeatureRequest],
    own: Vec<FeatureRows>,
    threads: usize,
    cache: Cache,
) -> Result<(Vec<Vec<f64>>, DumpStats), StoreError> {
    if cache == Cache::Off {
        let computed = requests.len();
        let features = compute(shared, requests, own, threads.max(1));
        return Ok((features, DumpStats { computed, cached: 0 }));
    }
    let key = feature_key();
    let prefix = Prefix::new(shared)?;
    let digests = requests
        .iter()
        .zip(&own)
        .map(|(r, o)| request_digest(&key, &prefix, r, o))
        .collect::<Result<Vec<_>, _>>()?;
    let mut stored: HashMap<i64, (String, Vec<u8>)> = HashMap::new();
    for (id, digest, blob) in sqlx::query_as::<_, (i64, String, Vec<u8>)>(
        "SELECT match_id, digest, features FROM fs_feature_cache WHERE feature_key = ?",
    )
    .bind(&key)
    .fetch_all(store.pool())
    .await?
    {
        stored.insert(id, (digest, blob));
    }
    let mut out: Vec<Option<Vec<f64>>> = vec![None; requests.len()];
    let (mut misses, mut todo, mut todo_own) = (vec![], vec![], vec![]);
    for (i, (request, mine)) in requests.iter().zip(own).enumerate() {
        let hit = request
            .match_id
            .and_then(|id| stored.get(&id))
            .filter(|(digest, _)| *digest == digests[i])
            .and_then(|(_, blob)| from_blob(blob));
        match hit {
            Some(values) => out[i] = Some(values),
            None => {
                misses.push(i);
                todo.push(request.clone());
                todo_own.push(mine);
            }
        }
    }
    let computed = compute(shared, &todo, todo_own, threads.max(1));
    let now = crate::Clock::now(&crate::adapters::baseline::SystemClock).timestamp_micros();
    let mut tx = store.pool().begin().await?;
    for (&i, values) in misses.iter().zip(&computed) {
        let Some(id) = requests[i].match_id else {
            continue;
        };
        sqlx::query(
            "INSERT INTO fs_feature_cache(match_id, feature_key, digest, features, computed_at)
             VALUES(?, ?, ?, ?, ?)
             ON CONFLICT(match_id, feature_key) DO UPDATE SET digest = excluded.digest,
               features = excluded.features, computed_at = excluded.computed_at",
        )
        .bind(id)
        .bind(&key)
        .bind(&digests[i])
        .bind(to_blob(values))
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let stats = DumpStats {
        computed: misses.len(),
        cached: requests.len() - misses.len(),
    };
    for (i, values) in misses.into_iter().zip(computed) {
        out[i] = Some(values);
    }
    Ok((
        out.into_iter()
            .map(|v| v.expect("every row filled"))
            .collect(),
        stats,
    ))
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
