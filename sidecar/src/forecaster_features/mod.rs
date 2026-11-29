//! Point-in-time feature computation for the opt-in calibrated forecasters.

mod extended;
pub mod store;

use std::collections::{BTreeMap, HashMap};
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
struct TeamHistory<'a> {
    // Store ratings as absolute values so the rounding matches Python.
    series: Option<f64>,
    map_elo: Option<f64>,
    map_pool: BTreeMap<&'a str, f64>,
    results: Vec<f64>,
    rounds: Vec<f64>,
    finishes: Vec<i64>,
    venue: [(f64, f64); 2],
}

pub fn p3_rw(request: &FeatureRequest, rows: &FeatureRows) -> Vec<f64> {
    let cutoff = request.cutoff;
    let [a, b] = request.teams.each_ref().map(String::as_str);
    let page = page(request, rows);
    let market = latest(&rows.market, cutoff).map(|r| r.value);
    let vrs = latest(&rows.vrs, cutoff).map(|r| &r.value);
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
    let mut teams = HashMap::<&str, TeamHistory<'_>>::new();
    let mut h2h = [0.0, 0.0];
    let mut results: Vec<_> = rows
        .results
        .iter()
        .filter(|r| r.finished_at < cutoff)
        .collect();
    results.sort_by_key(|r| (r.finished_at, r.match_id));
    for row in results {
        let [x, y] = row.teams.each_ref().map(String::as_str);
        let ra = teams.entry(x).or_default().series.unwrap_or(1500.0);
        let rb = teams.entry(y).or_default().series.unwrap_or(1500.0);
        let margin = row.scores.map_or(1.0, |[x, y]| {
            1.0 + 0.25 * f64::from(x.abs_diff(y).saturating_sub(1))
        });
        let won = f64::from(row.a_won);
        let delta = 32.0 * margin * (won - expectation(ra - rb));
        for (key, change, win) in [(x, delta, won), (y, -delta, 1.0 - won)] {
            let state = teams.entry(key).or_default();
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
        h2h[0] += f64::from(winner == [a, b]);
        h2h[1] += f64::from(winner == [b, a]);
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
            let left = teams.entry(x).or_default();
            let (ra, ma) = (
                left.map_elo.unwrap_or(1500.0),
                *left.map_pool.get(name).unwrap_or(&1500.0),
            );
            let right = teams.entry(y).or_default();
            let (rb, mb) = (
                right.map_elo.unwrap_or(1500.0),
                *right.map_pool.get(name).unwrap_or(&1500.0),
            );
            let won = f64::from(map.a_won);
            let delta = 20.0 * (won - expectation(ra - rb));
            let map_delta = 24.0 * (won - expectation(ma - mb));
            for (key, sign) in [(x, 1.0), (y, -1.0)] {
                let state = teams.entry(key).or_default();
                *state.map_elo.get_or_insert(1500.0) += sign * delta;
                *state.map_pool.entry(name).or_insert(1500.0) += sign * map_delta;
                if let Some([left, right]) = map.scores {
                    state
                        .rounds
                        .push(sign * (f64::from(left) - f64::from(right)));
                }
            }
        }
    }
    let empty = TeamHistory::default();
    let (left, right) = (
        teams.get(a).unwrap_or(&empty),
        teams.get(b).unwrap_or(&empty),
    );
    let d = left.series.unwrap_or(1500.0) - right.series.unwrap_or(1500.0);
    let md = left.map_elo.unwrap_or(1500.0) - right.map_elo.unwrap_or(1500.0);
    let (sum, count) = left
        .map_pool
        .iter()
        .filter_map(|(map, rating)| right.map_pool.get(map).map(|other| rating - other))
        .fold((0.0, 0_u32), |(sum, count), v| (sum + v, count + 1));
    let form = |t: &TeamHistory<'_>| {
        (t.results.iter().rev().take(10).sum::<f64>() + 2.5)
            / (t.results.len().min(10) as f64 + 5.0)
    };
    let rounds = |t: &TeamHistory<'_>| {
        t.rounds.iter().rev().take(15).sum::<f64>() / (t.rounds.len().min(15) as f64 + 3.0)
    };
    let rest = |t: &TeamHistory<'_>| {
        t.finishes
            .last()
            .map_or(30.0, |f| ((cutoff - f) as f64 / DAY as f64).min(30.0))
    };
    let load = |t: &TeamHistory<'_>| {
        t.finishes
            .iter()
            .rev()
            .take(20)
            .filter(|&&f| cutoff - f <= 7 * DAY)
            .count() as f64
    };
    let (lan, venue_form) = page.and_then(|p| p.lan).map_or((0.5, 0.0), |lan| {
        let share = |t: &TeamHistory<'_>| {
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
    let weekly = latest(&rows.ranking_weeks, cutoff).filter(|w| cutoff - w.observed_at <= 35 * DAY);
    if let Some(week) = weekly {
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
