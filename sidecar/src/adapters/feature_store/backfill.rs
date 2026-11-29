//! One-time backfill of the feature store from the research archive
//! (`target/research-archive-ext`): PandaScore Match lists, HLTV records and
//! their raw pages, weekly ranking pages, Valve standings and the archived
//! market histories. The archive is only read. Idempotent: a second run
//! inserts nothing and reports every row as already there.
use super::hltv_pages::{parse_page, parse_ranking};
use super::records::{
    badges, end_of_day, finished_match_from_replay, stored_page, stored_record, week_entries,
};
use super::store::{
    NewObservation, ObservationKind, SqliteFeatureStore, StoreError, Upsert, format_name, micros,
};
use crate::adapters::backtest::archive::{ReplayArchive, read_file};
use crate::adapters::backtest::feeds::{MarketSource, ReplayOdds};
use crate::forecaster_features::store::Timestamp;
use serde_json::{Value, json};
use std::{collections::HashMap, fmt, path::Path};

#[derive(Debug, Default, Clone)]
pub struct BackfillReport {
    pub matches: Upsert,
    pub records: Upsert,
    pub records_linked: u64,
    pub pages_unparsed: u64,
    pub pages: Upsert,
    pub badges: Upsert,
    pub ranking_weeks: Upsert,
    pub ranking_unparsed: u64,
    pub vrs_snapshots: Upsert,
    pub market: Upsert,
}

impl fmt::Display for BackfillReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line = |f: &mut fmt::Formatter<'_>, name: &str, u: &Upsert| {
            writeln!(
                f,
                "{name:<16} {:>7} new {:>7} already stored",
                u.inserted, u.updated
            )
        };
        line(f, "matches", &self.matches)?;
        line(f, "hltv records", &self.records)?;
        writeln!(f, "{:<16} {:>7} newly linked", "", self.records_linked)?;
        line(f, "pre-match pages", &self.pages)?;
        writeln!(
            f,
            "{:<16} {:>7} raw pages unparsed",
            "", self.pages_unparsed
        )?;
        line(f, "rank badges", &self.badges)?;
        line(f, "ranking weeks", &self.ranking_weeks)?;
        writeln!(
            f,
            "{:<16} {:>7} ranking pages unparsed",
            "", self.ranking_unparsed
        )?;
        line(f, "vrs snapshots", &self.vrs_snapshots)?;
        line(f, "market quotes", &self.market)
    }
}

/// Parses raw pages on a few threads; a page that fails to read or parse
/// yields `None` (coverage, not an error, as in the research).
fn parse_pages(paths: Vec<(i64, std::path::PathBuf)>) -> HashMap<i64, Value> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
    let chunk = paths.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|(id, path)| {
                            let html = String::from_utf8(read_file(path).ok()?).ok()?;
                            Some((*id, parse_page(&html)))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

pub async fn backfill(
    store: &SqliteFeatureStore,
    dir: &Path,
    now: Timestamp,
) -> Result<BackfillReport, Box<dyn std::error::Error + Send + Sync>> {
    backfill_only(store, dir, now, None).await
}

/// `backfill`, importing only the HLTV records whose ids are in `only_hltv`
/// (to reproduce a research snapshot, e.g. the ids of an older `manifest.json`).
pub async fn backfill_only(
    store: &SqliteFeatureStore,
    dir: &Path,
    now: Timestamp,
    only_hltv: Option<&std::collections::BTreeSet<i64>>,
) -> Result<BackfillReport, Box<dyn std::error::Error + Send + Sync>> {
    let mut report = BackfillReport::default();
    let started = std::time::Instant::now();
    let phase = |name: &str| {
        tracing::info!(
            phase = name,
            seconds = started.elapsed().as_secs(),
            "backfill"
        )
    };
    let mut archive = ReplayArchive::load(dir)?;
    phase("archive read");
    if let Some(ids) = only_hltv {
        archive.hltv_matches.retain(|r| ids.contains(&r.match_id));
    }

    // Finished Matches of every tier (a Match listed by two Stages is stored once).
    let mut matches = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for stage in &archive.stages {
        for m in &stage.matches {
            if seen.insert(m.game.id) {
                matches.push(finished_match_from_replay(stage, m));
            }
        }
    }
    report.matches = store.upsert_matches(&matches, now).await?;
    phase("matches");

    // HLTV records, their raw pages, then links to the Matches.
    let pages_dir = dir.join("hltv").join("matches");
    let paths = archive
        .hltv_matches
        .iter()
        .map(|r| {
            (
                r.match_id,
                pages_dir.join(format!("hltv-match-{}.html.gz", r.match_id)),
            )
        })
        .filter(|(_, p)| p.is_file())
        .collect();
    let pages = parse_pages(paths);
    phase("pages parsed");
    let records: Vec<_> = archive
        .hltv_matches
        .iter()
        .map(|r| {
            let page = pages.get(&r.match_id);
            if page.is_none() {
                report.pages_unparsed += 1;
            }
            (stored_record(r, page), micros(r.fetched_at))
        })
        .collect();
    report.records = store.upsert_records(&records).await?;
    report.records_linked = store.link().await?;
    phase("records linked");

    // Linked records: rank badges and the pre-match projection at cutoff - 1 us.
    type Linked = (i64, Timestamp, [String; 2]);
    let linked: HashMap<i64, Linked> = sqlx::query_as::<_, (i64, i64, i64, String, String)>(
        "SELECT r.hltv_match_id, r.match_id, m.cutoff, m.team_a_key, m.team_b_key FROM fs_hltv_records r
         JOIN fs_matches m ON m.match_id = r.match_id",
    )
    .fetch_all(store.pool())
    .await
    .map_err(StoreError::from)?
    .into_iter()
    .map(|(h, m, c, a, b)| (h, (m, c, [a, b])))
    .collect();
    let mut all_badges = vec![];
    let mut projections = vec![];
    for (rec, _) in &records {
        let Some((match_id, cutoff, keys)) = linked.get(&rec.hltv_match_id) else {
            continue;
        };
        let (match_id, cutoff) = (*match_id, *cutoff);
        let page = pages.get(&rec.hltv_match_id);
        all_badges.extend(badges(rec, page, keys));
        let mut rec = rec.clone();
        rec.match_id = Some(match_id);
        projections.extend(stored_page(&rec, page, cutoff - 1, true));
    }
    report.badges = store.upsert_badges(&all_badges, now).await?;
    report.pages = store.upsert_pages(&projections, now).await?;

    phase("pages and badges");
    // Weekly rankings, in file order (a later page of the same date wins).
    let ranking_dir = dir.join("hltv").join("ranking");
    if ranking_dir.is_dir() {
        let mut files: Vec<_> = std::fs::read_dir(&ranking_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("hltv-ranking-") && n.ends_with(".html.gz"))
            })
            .collect();
        files.sort();
        for path in files {
            let html = String::from_utf8(read_file(&path)?)?;
            let Ok(page) = parse_ranking(&html) else {
                report.ranking_unparsed += 1;
                continue;
            };
            let Some(known) = end_of_day(&page.date) else {
                report.ranking_unparsed += 1;
                continue;
            };
            let new = store
                .upsert_ranking_week(&page.date, known, &week_entries(&page), now)
                .await?;
            report.ranking_weeks.add_all(Upsert {
                inserted: u64::from(new),
                updated: u64::from(!new),
            });
        }
    }

    // Valve standings into the existing snapshot table.
    for markdown in &archive.standings {
        let (observed, _) = crate::vrs::snapshot_rows(markdown)?;
        let done = sqlx::query(
            "INSERT INTO vrs_snapshots(observed_at, content_hash, markdown) VALUES(?,?,?) ON CONFLICT DO NOTHING",
        )
        .bind(observed)
        .bind(crate::digest(markdown.as_bytes()))
        .bind(markdown)
        .execute(store.pool())
        .await
        .map_err(StoreError::from)?;
        report.vrs_snapshots.add_all(Upsert {
            inserted: done.rows_affected(),
            updated: 1 - done.rows_affected().min(1),
        });
    }

    phase("rankings and standings");
    // Market quotes as the replay chain reads them at each Match cutoff.
    let odds = ReplayOdds::new(&archive);
    let mut quotes = vec![];
    for stage in &archive.stages {
        for m in &stage.matches {
            let cutoff = m.cutoff();
            for source in MarketSource::ALL {
                // A source whose saved feed does not parse is skipped, as no quote.
                if let Ok(Some(q)) = odds.quote_from(source, &m.game, cutoff) {
                    let p = *q.at(cutoff)?;
                    quotes.push(NewObservation {
                        kind: ObservationKind::Market,
                        match_id: Some(m.game.id),
                        teams: [
                            crate::team_names::team_key(&m.game.team_a.name),
                            crate::team_names::team_key(&m.game.team_b.name),
                        ],
                        format: m.game.format,
                        observed_at: micros(q.observed_at()),
                        value: json!(p),
                        source: format!("archive:{}", source.name()),
                    });
                    break;
                }
            }
        }
    }
    quotes.sort_by_key(|q| (q.match_id, q.observed_at));
    quotes.dedup_by_key(|q| (q.match_id, q.observed_at, format_name(q.format)));
    report.market = store.record_observations(&quotes, now).await?;
    phase("market");
    Ok(report)
}
