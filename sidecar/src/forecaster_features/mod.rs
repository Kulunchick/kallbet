//! Point-in-time feature computation for the opt-in calibrated forecasters.

mod extended;
pub mod store;

use std::collections::{BTreeMap, HashMap, HashSet};
use store::{FeatureRequest, FeatureRows, FeatureStore, Observation};

use crate::forecaster::features::{LGBM_EXT_FEATURES, LOGREG_EXT_FEATURES, feature_names};
use crate::{Format, vrs::series_probability};

const DAY: i64 = 86_400_000_000;

/// Column names of [`p3_rw`]'s row, in order: the logreg-ext model's
/// columns, from the one list in [`crate::forecaster::features`].
pub const P3_RW: &[&str] = &feature_names(&LOGREG_EXT_FEATURES);

/// Column names of [`p3_all`]'s row, in order: the lgbm-ext model's columns.
pub const P3_ALL: &[&str] = &feature_names(&LGBM_EXT_FEATURES);

/// The version of what [`p3_rw`] and [`p3_all`] compute (guarded by
/// `tests/feature_golden.rs`). Bump it with any
/// change to the feature code that can change a value: the retrain dump's
/// feature cache (#71) is keyed by it (and by the column order), so cached
/// vectors of the old code are then recomputed.
pub const FEATURE_CODE_VERSION: u32 = 1;

pub async fn compute_rw<S: FeatureStore>(
    store: &S,
    request: &FeatureRequest,
) -> Result<Vec<f64>, S::Error> {
    Ok(p3_rw(request, &store.feature_rows(request).await?))
}

pub use extended::p3_all;

pub async fn compute_all<S: FeatureStore>(
    store: &S,
    request: &FeatureRequest,
) -> Result<Vec<f64>, S::Error> {
    Ok(p3_all(request, &store.feature_rows(request).await?))
}

fn page<'a>(request: &FeatureRequest, rows: &'a FeatureRows) -> Option<&'a store::PageFacts> {
    let id = request.match_id?;
    rows.pages
        .iter()
        .filter(|p| p.value.match_id == id && p.observed_at < request.cutoff)
        .max_by_key(|p| p.observed_at)
        .map(|p| &p.value)
}

fn latest<T>(rows: &[Observation<T>], cutoff: i64) -> Option<&Observation<T>> {
    rows.iter()
        .filter(|row| row.observed_at < cutoff)
        .max_by_key(|row| row.observed_at)
}

fn logit(p: f64) -> f64 {
    let p = p.clamp(1e-9, 1.0 - 1e-9);
    (p / (1.0 - p)).ln()
}

fn expectation(diff: f64) -> f64 {
    1.0 / (1.0 + 10_f64.powf(-diff / 400.0))
}

#[derive(Default)]
struct TeamHistory {
    // Store ratings as absolute values so the rounding matches Python.
    series: Option<f64>,
    map_elo: Option<f64>,
    map_pool: BTreeMap<String, f64>,
    results: Vec<f64>,
    rounds: Vec<f64>,
    finishes: Vec<i64>,
    venue: [(f64, f64); 2],
}

/// What [`p3_rw`] takes from the history prefix at one cutoff: the same for
/// every request at that cutoff, so it is computed once (#74).
struct Base {
    cutoff: i64,
    teams: HashMap<String, TeamHistory>,
    /// Finished series by (winner, loser).
    wins: HashMap<(String, String), f64>,
    /// Teams with a finished result before the cutoff.
    known: HashSet<String>,
    /// The newest ranking week before the cutoff, if at most 35 days old.
    weekly: Option<Observation<Vec<store::RankingEntry>>>,
}

fn entry<'m>(teams: &'m mut HashMap<String, TeamHistory>, key: &str) -> &'m mut TeamHistory {
    if !teams.contains_key(key) {
        teams.insert(key.to_owned(), TeamHistory::default());
    }
    teams.get_mut(key).expect("inserted above")
}

impl Base {
    fn new(rows: &FeatureRows, cutoff: i64) -> Self {
        let mut teams = HashMap::<String, TeamHistory>::new();
        let mut wins = HashMap::<(String, String), f64>::new();
        let mut known = HashSet::new();
        let mut results: Vec<_> = rows
            .results
            .iter()
            .filter(|r| r.finished_at < cutoff)
            .collect();
        results.sort_by_key(|r| (r.finished_at, r.match_id));
        for row in results {
            let [x, y] = row.teams.each_ref().map(String::as_str);
            known.insert(x.to_owned());
            known.insert(y.to_owned());
            let ra = entry(&mut teams, x).series.unwrap_or(1500.0);
            let rb = entry(&mut teams, y).series.unwrap_or(1500.0);
            let margin = row.scores.map_or(1.0, |[x, y]| {
                1.0 + 0.25 * f64::from(x.abs_diff(y).saturating_sub(1))
            });
            let won = f64::from(row.a_won);
            let delta = 32.0 * margin * (won - expectation(ra - rb));
            for (key, change, win) in [(x, delta, won), (y, -delta, 1.0 - won)] {
                let state = entry(&mut teams, key);
                *state.series.get_or_insert(1500.0) += change;
                state.results.push(win);
                state.finishes.push(row.finished_at);
                if let Some(lan) = row.lan {
                    let (wins, n) = &mut state.venue[usize::from(lan)];
                    *wins += win;
                    *n += 1.0;
                }
            }
            let winner = if row.a_won { [x, y] } else { [y, x] };
            *wins
                .entry((winner[0].to_owned(), winner[1].to_owned()))
                .or_insert(0.0) += 1.0;
        }
        let mut records: Vec<_> = rows
            .hltv
            .iter()
            .filter(|r| r.finished_at < cutoff)
            .collect();
        records.sort_by_key(|r| (r.finished_at, r.match_id));
        for row in records {
            let [x, y] = row.teams.each_ref().map(String::as_str);
            for map in &row.maps {
                let name = map.name.as_str();
                let left = entry(&mut teams, x);
                let (ra, ma) = (
                    left.map_elo.unwrap_or(1500.0),
                    *left.map_pool.get(name).unwrap_or(&1500.0),
                );
                let right = entry(&mut teams, y);
                let (rb, mb) = (
                    right.map_elo.unwrap_or(1500.0),
                    *right.map_pool.get(name).unwrap_or(&1500.0),
                );
                let won = f64::from(map.a_won);
                let delta = 20.0 * (won - expectation(ra - rb));
                let map_delta = 24.0 * (won - expectation(ma - mb));
                for (key, sign) in [(x, 1.0), (y, -1.0)] {
                    let state = entry(&mut teams, key);
                    *state.map_elo.get_or_insert(1500.0) += sign * delta;
                    *state
                        .map_pool
                        .entry(name.to_owned())
                        .or_insert(1500.0) += sign * map_delta;
                    if let Some([left, right]) = map.scores {
                        state
                            .rounds
                            .push(sign * (f64::from(left) - f64::from(right)));
                    }
                }
            }
        }
        let weekly = latest(&rows.ranking_weeks, cutoff)
            .filter(|w| cutoff - w.observed_at <= 35 * DAY)
            .cloned();
        Self {
            cutoff,
            teams,
            wins,
            known,
            weekly,
        }
    }

    /// The `p3_rw` row of `request` (at this cutoff): the history parts from
    /// here, the market, VRS and page rows from `own`.
    fn p3_rw(&self, request: &FeatureRequest, own: &FeatureRows) -> Vec<f64> {
        let cutoff = request.cutoff;
        assert_eq!(cutoff, self.cutoff, "a feature context serves one cutoff");
        let [a, b] = request.teams.each_ref().map(String::as_str);
        let page = page(request, own);
        let market = latest(&own.market, cutoff).map(|r| r.value);
        let vrs = latest(&own.vrs, cutoff).map(|r| &r.value);
        let lm = market.map_or(0.0, logit);
        let lv = vrs.map_or(0.0, |r| logit(r.series_p));
        let la = match (market, vrs) {
            (Some(_), Some(_)) => logit(1.0 / (1.0 + (-0.8 * lm - 0.2 * lv).exp())),
            _ => lm + lv,
        };
        let mut out = vec![
            la,
            lm,
            f64::from(market.is_some()),
            lv,
            f64::from(vrs.is_some()),
            vrs.map_or(0.0, |r| {
                (f64::from(r.points[0]) - f64::from(r.points[1])) / 100.0
            }),
        ];
        let count = |w: &str, l: &str| {
            self.wins
                .get(&(w.to_owned(), l.to_owned()))
                .copied()
                .unwrap_or(0.0)
        };
        let h2h = [count(a, b), count(b, a)];
        let empty = TeamHistory::default();
        let (left, right) = (
            self.teams.get(a).unwrap_or(&empty),
            self.teams.get(b).unwrap_or(&empty),
        );
        let d = left.series.unwrap_or(1500.0) - right.series.unwrap_or(1500.0);
        let md = left.map_elo.unwrap_or(1500.0) - right.map_elo.unwrap_or(1500.0);
        let (sum, count) = left
            .map_pool
            .iter()
            .filter_map(|(map, rating)| right.map_pool.get(map).map(|other| rating - other))
            .fold((0.0, 0_u32), |(sum, count), v| (sum + v, count + 1));
        let form = |t: &TeamHistory| {
            (t.results.iter().rev().take(10).sum::<f64>() + 2.5)
                / (t.results.len().min(10) as f64 + 5.0)
        };
        let rounds = |t: &TeamHistory| {
            t.rounds.iter().rev().take(15).sum::<f64>() / (t.rounds.len().min(15) as f64 + 3.0)
        };
        let rest = |t: &TeamHistory| {
            t.finishes
                .last()
                .map_or(30.0, |f| ((cutoff - f) as f64 / DAY as f64).min(30.0))
        };
        let load = |t: &TeamHistory| {
            t.finishes
                .iter()
                .rev()
                .take(20)
                .filter(|&&f| cutoff - f <= 7 * DAY)
                .count() as f64
        };
        let (lan, venue_form) = page.and_then(|p| p.lan).map_or((0.5, 0.0), |lan| {
            let share = |t: &TeamHistory| {
                let (w, n) = t.venue[usize::from(lan)];
                (w + 2.5) / (n + 5.0)
            };
            (f64::from(lan), share(left) - share(right))
        });
        let h2h_n = h2h[0] + h2h[1];
        out.extend([
            d / 100.0,
            d * std::f64::consts::LN_10 / 400.0,
            (left.results.len().min(right.results.len()) as f64).ln_1p(),
            md / 100.0,
            logit(series_probability(expectation(md), request.format)),
            sum / f64::from(count.max(1)) / 100.0,
            f64::from(count),
            form(left) - form(right),
            (rounds(left) - rounds(right)) / 5.0,
            (h2h[0] + 1.0) / (h2h_n + 2.0) - 0.5,
            h2h_n.ln_1p(),
            (rest(left) - rest(right)) / 10.0,
            load(left) - load(right),
            lan,
            venue_form,
        ]);
        out.extend([Format::Bo1, Format::Bo3, Format::Bo5].map(|v| f64::from(request.format == v)));
        if let Some(week) = &self.weekly {
            let [ra, rb] = [0, 1].map(|side| {
                let key = [a, b][side];
                page.and_then(|p| week.value.iter().rev().find(|r| r.id == p.team_ids[side]))
                    .or_else(|| week.value.iter().rev().find(|r| r.key == key))
            });
            let default_rank = (week.value.len() + 1) as f64;
            let [r1, r2] = [ra, rb].map(|r| r.map_or(default_rank, |r| f64::from(r.rank)));
            let [p1, p2] = [ra, rb].map(|r| r.map_or(0.0, |r| f64::from(r.points)));
            out.extend([
                r2.ln() - r1.ln(),
                (r2.min(150.0) - r1.min(150.0)) / 10.0,
                p1.ln_1p() - p2.ln_1p(),
                f64::from(rb.is_none()) - f64::from(ra.is_none()),
                1.0,
            ]);
        } else {
            out.extend([0.0; 5]);
        }
        let tier = request.tier.as_deref();
        out.extend(["s", "a", "b", "c"].map(|v| f64::from(tier == Some(v))));
        out.extend([
            f64::from(matches!(tier, Some("b" | "c"))) * la,
            f64::from(tier == Some("c")) * la,
        ]);
        debug_assert_eq!(out.len(), P3_RW.len());
        out
    }
}

/// The history prefix at one cutoff, prepared once for any number of
/// requests at that cutoff (#74): Elo and form states, head-to-head counts,
/// the ranking week, rank badges and the HLTV match history. Each request
/// then reads only its own market, VRS and page rows. It owns its data, so it
/// can be kept across a tick's awaits.
pub struct FeatureContext {
    base: Base,
    ext: extended::Ext,
}

impl FeatureContext {
    /// From the history rows (`results`, `hltv`, `ranking_weeks`,
    /// `rank_badges`) of a store answer at `cutoff` (µs); the request rows of
    /// `history` are not read.
    pub fn new(history: &FeatureRows, cutoff: i64) -> Self {
        Self {
            base: Base::new(history, cutoff),
            ext: extended::Ext::new(history, cutoff),
        }
    }

    pub fn cutoff(&self) -> i64 {
        self.base.cutoff
    }

    /// Whether the history has a finished result of `team` before the cutoff.
    pub fn knows(&self, team: &str) -> bool {
        self.base.known.contains(team)
    }

    /// [`p3_rw`] of `request` (whose cutoff must be this context's), with the
    /// request's own rows (`market`, `vrs`, `pages`) from `own`.
    pub fn p3_rw(&self, request: &FeatureRequest, own: &FeatureRows) -> Vec<f64> {
        self.base.p3_rw(request, own)
    }

    /// [`p3_all`] of `request`, as [`Self::p3_rw`].
    pub fn p3_all(&self, request: &FeatureRequest, own: &FeatureRows) -> Vec<f64> {
        self.ext.p3_all(self.base.p3_rw(request, own), request, own)
    }
}

pub fn p3_rw(request: &FeatureRequest, rows: &FeatureRows) -> Vec<f64> {
    Base::new(rows, request.cutoff).p3_rw(request, rows)
}
