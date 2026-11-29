//! Scoring math for the live forecaster (#75): accuracy, log-loss, Brier, ECE
//! with a 10-bin reliability table, and a bootstrap interval for the difference
//! against the anchor. Pure: rows in, numbers out.
//!
//! A row is `(p, a_won)`: the probability that team A wins and whether it did.
//! The pick is team A when `p >= 0.5`, as in the live Rationale.

use serde::Serialize;

pub const BINS: usize = 10;
/// The smallest paired sample a bootstrap interval is shown for.
pub const MIN_PAIRED_FOR_INTERVAL: usize = 30;
const RESAMPLES: usize = 2000;
const SEED: u64 = 0x5EED_0075;
const EPS: f64 = 1e-15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub p: f64,
    pub a_won: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bin {
    pub lo: f64,
    pub hi: f64,
    pub n: usize,
    /// Mean predicted P(team A wins) in the bin; `None` when empty.
    pub mean_p: Option<f64>,
    /// Share of the bin's Matches that team A won; `None` when empty.
    pub observed: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scores {
    pub n: usize,
    pub accuracy: f64,
    pub log_loss: f64,
    pub brier: f64,
    pub ece: f64,
    pub reliability: Vec<Bin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Interval {
    pub low: f64,
    pub high: f64,
}

pub fn correct(row: Row) -> f64 {
    f64::from((row.p >= 0.5) == row.a_won)
}

pub fn log_loss(row: Row) -> f64 {
    let p = row.p.clamp(EPS, 1.0 - EPS);
    -(if row.a_won { p } else { 1.0 - p }).ln()
}

fn bin_of(p: f64) -> usize {
    ((p * BINS as f64) as usize).min(BINS - 1)
}

/// `None` for no rows.
pub fn scores(rows: &[Row]) -> Option<Scores> {
    if rows.is_empty() {
        return None;
    }
    let n = rows.len() as f64;
    let mut sum_p = [0.0; BINS];
    let mut won = [0usize; BINS];
    let mut count = [0usize; BINS];
    let (mut acc, mut ll, mut brier) = (0.0, 0.0, 0.0);
    for &row in rows {
        acc += correct(row);
        ll += log_loss(row);
        let y = f64::from(row.a_won);
        brier += (row.p - y).powi(2);
        let b = bin_of(row.p);
        count[b] += 1;
        sum_p[b] += row.p;
        won[b] += usize::from(row.a_won);
    }
    let mut ece = 0.0;
    let reliability = (0..BINS)
        .map(|b| {
            let (mean_p, observed) = if count[b] == 0 {
                (None, None)
            } else {
                let c = count[b] as f64;
                let (m, o) = (sum_p[b] / c, won[b] as f64 / c);
                ece += c / n * (m - o).abs();
                (Some(m), Some(o))
            };
            Bin {
                lo: b as f64 / BINS as f64,
                hi: (b + 1) as f64 / BINS as f64,
                n: count[b],
                mean_p,
                observed,
            }
        })
        .collect();
    Some(Scores {
        n: rows.len(),
        accuracy: acc / n,
        log_loss: ll / n,
        brier: brier / n,
        ece,
        reliability,
    })
}

/// The model against the anchor on the same Matches.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Versus {
    pub paired: usize,
    /// Model minus anchor.
    pub accuracy_diff: f64,
    /// Model minus anchor; negative means the model is better.
    pub log_loss_diff: f64,
    /// 90% bootstrap intervals, only from `MIN_PAIRED_FOR_INTERVAL` Matches.
    pub accuracy_diff_interval: Option<Interval>,
    pub log_loss_diff_interval: Option<Interval>,
}

/// `pairs`: (model row, anchor row) of the same Match. `None` when empty.
pub fn versus(pairs: &[(Row, Row)]) -> Option<Versus> {
    if pairs.is_empty() {
        return None;
    }
    let acc: Vec<f64> = pairs.iter().map(|&(m, a)| correct(m) - correct(a)).collect();
    let ll: Vec<f64> = pairs.iter().map(|&(m, a)| log_loss(m) - log_loss(a)).collect();
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (accuracy_diff_interval, log_loss_diff_interval) = if pairs.len() >= MIN_PAIRED_FOR_INTERVAL
    {
        let (a, l) = bootstrap(&acc, &ll);
        (Some(a), Some(l))
    } else {
        (None, None)
    };
    Some(Versus {
        paired: pairs.len(),
        accuracy_diff: mean(&acc),
        log_loss_diff: mean(&ll),
        accuracy_diff_interval,
        log_loss_diff_interval,
    })
}

/// SplitMix64: a fixed stream, so the report is the same for the same rows.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Percentile bootstrap over Matches: the same resampled Matches for both
/// differences.
fn bootstrap(a: &[f64], b: &[f64]) -> (Interval, Interval) {
    let n = a.len();
    let mut rng = Rng(SEED);
    let (mut ma, mut mb) = (Vec::with_capacity(RESAMPLES), Vec::with_capacity(RESAMPLES));
    for _ in 0..RESAMPLES {
        let (mut sa, mut sb) = (0.0, 0.0);
        for _ in 0..n {
            let i = (rng.next() % n as u64) as usize;
            sa += a[i];
            sb += b[i];
        }
        ma.push(sa / n as f64);
        mb.push(sb / n as f64);
    }
    (interval(ma), interval(mb))
}

fn interval(mut v: Vec<f64>) -> Interval {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Interval {
        low: v[(n as f64 * 0.05) as usize],
        high: v[(n as f64 * 0.95).ceil() as usize - 1],
    }
}
