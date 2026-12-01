//! The exact-score suggestion: the most likely scoreline under independent
//! maps, from the series probability (research `SCORE_MVP.md` (a), branch
//! `Kulunchick/ml-score-mvp`: 41.4% exact-score hits on scored S/A Bo3).
//!
//! The series probability p is inverted for a per-map probability q
//! (Bo3: p = q²(3 − 2q); Bo5: p = q³(10 − 15q + 6q²), [`crate::vrs::series_probability`]),
//! every scoreline gets its iid probability, and the argmax is suggested. In a
//! Bo3 that is always the favourite 2-0; in a Bo5 the favourite 3-1 when
//! q < ⅔, else 3-0. A Bo1 has no score to suggest.
use crate::Format;
use crate::vrs::series_probability;
use serde::Serialize;

/// One scoreline, maps won by team A and team B, with its probability.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Scoreline {
    pub team_a: u8,
    pub team_b: u8,
    pub probability: f64,
}

impl Scoreline {
    /// `"2-0"`, team A first.
    pub fn label(&self) -> String {
        format!("{}-{}", self.team_a, self.team_b)
    }
}

/// The per-map probability q with `series_probability(q, format) = p`
/// (bisection; the series formula is increasing in q).
pub fn map_probability(p: f64, format: Format) -> f64 {
    if format == Format::Bo1 {
        return p;
    }
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if series_probability(mid, format) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

fn choose(n: u32, k: u32) -> f64 {
    (0..k).fold(1.0, |acc, i| acc * f64::from(n - i) / f64::from(i + 1))
}

/// Every scoreline of a Bo3 or Bo5 with its probability under iid maps at
/// per-map probability `q` for team A, team A's wins first; empty for a Bo1.
pub fn distribution(q: f64, format: Format) -> Vec<Scoreline> {
    let need: u32 = match format {
        Format::Bo1 => return vec![],
        Format::Bo3 => 2,
        Format::Bo5 => 3,
    };
    let mut out = vec![];
    // Team A wins the last map: the loser took `l` of the first need-1+l.
    for l in 0..need {
        let p = choose(need - 1 + l, l) * q.powi(need as i32) * (1.0 - q).powi(l as i32);
        out.push(Scoreline {
            team_a: need as u8,
            team_b: l as u8,
            probability: p,
        });
    }
    for l in (0..need).rev() {
        let p = choose(need - 1 + l, l) * (1.0 - q).powi(need as i32) * q.powi(l as i32);
        out.push(Scoreline {
            team_a: l as u8,
            team_b: need as u8,
            probability: p,
        });
    }
    out
}

/// The suggested scoreline for series probability `p` (team A): the most
/// likely one under iid maps, or `None` for a Bo1. A tie goes to the picked
/// side (team A when p ≥ 0.5, as the pick) and its cleaner win.
pub fn suggest(p: f64, format: Format) -> Option<Scoreline> {
    let q = map_probability(p, format);
    let mut lines = distribution(q, format);
    if p < 0.5 {
        lines.reverse();
    }
    lines
        .into_iter()
        .fold(None, |best: Option<Scoreline>, s| match best {
            Some(b) if b.probability >= s.probability => Some(b),
            _ => Some(s),
        })
}
