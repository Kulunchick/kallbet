//! Catch-up by backward induction (Bellman DP) in KallBet Leagues: a port of
//! `research/ml/kbml/catchup_dp.py` (branch `Kulunchick/ml-catchup`, see its
//! `CATCHUP.md`). Pure code: the live sidecar (`scheduler`) and the Signal Lab
//! (`adapters::lab::leagues`) both call it.
//!
//! State before a Match: `r` = results not yet published (this Match
//! included), `d` = bot − leader in published Points (clipped to ±[`D`]),
//! `c0` = opponents tied for the lead, `c1` = opponents one Point behind (the
//! rest count as two behind). `V_r(d, c0, c1)` = P(final Points ≥ every
//! opponent's), ties shared as in `scoring::leaderboard`. Each opponent
//! independently takes the consensus side and reverses it with probability
//! `eps`; no consensus means every opponent misses.
//!
//! A live bot knows only the standings and the remaining Matches: other
//! Members' picks are hidden before Hard Lock, so nothing here reads them.

use crate::Instant;
use serde::Deserialize;
use std::collections::HashMap;

/// |bot − leader| beyond this is clipped.
pub const D: i64 = 10;
const ROWS: usize = (2 * D + 1) as usize;

/// Opponent states (c0, c1): c0 ≥ 1 tied for the lead, c1 one behind.
pub fn states(n_opp: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for c0 in 1..=n_opp {
        for c1 in 0..=(n_opp - c0) {
            out.push((c0, c1));
        }
    }
    out
}

fn binom(n: usize, p: f64) -> Vec<f64> {
    let mut row = vec![1.0_f64; n + 1];
    // C(n, k) as f64, built multiplicatively (exact for the sizes used).
    let mut c = 1.0_f64;
    for (k, slot) in row.iter_mut().enumerate() {
        if k > 0 {
            c = c * (n - k + 1) as f64 / k as f64;
        }
        *slot = c.round() * p.powi(k as i32) * (1.0 - p).powi((n - k) as i32);
    }
    row
}

/// `P[outcome][inc][i * S + j]`: P(the leader gains `inc` and the field moves
/// from state i to j), outcome 1 = the consensus side wins, 0 = it loses.
pub struct Transitions {
    pub states: Vec<(usize, usize)>,
    index: HashMap<(usize, usize), usize>,
    p: [[Vec<f64>; 2]; 2],
}

impl Transitions {
    pub fn new(n_opp: usize, eps: f64) -> Self {
        let st = states(n_opp);
        let s = st.len();
        let index: HashMap<_, _> = st.iter().enumerate().map(|(i, &x)| (x, i)).collect();
        let mk = |outcome: usize| -> [Vec<f64>; 2] {
            let pc = if outcome == 1 { 1.0 - eps } else { eps };
            let mut p = [vec![0.0; s * s], vec![0.0; s * s]];
            for (i, &(c0, c1)) in st.iter().enumerate() {
                let c2 = n_opp - c0 - c1;
                let (b0, b1, b2) = (binom(c0, pc), binom(c1, pc), binom(c2, pc));
                for x0 in 0..=c0 {
                    for x1 in 0..=c1 {
                        if x0 > 0 {
                            // Leader +1: the rest of the old top and the risers from L-1 are one behind.
                            let ns = index[&(x0, c0 - x0 + x1)];
                            p[1][i * s + ns] += b0[x0] * b1[x1];
                            continue;
                        }
                        for (x2, b2x) in b2.iter().enumerate() {
                            let ns = if x1 > 0 {
                                (c0 + x1, c1 - x1 + x2)
                            } else {
                                (c0, c1 + x2)
                            };
                            p[0][i * s + index[&ns]] += b0[x0] * b1[x1] * b2x;
                        }
                    }
                }
            }
            p
        };
        // outcome index 1 first, as in the reference.
        let (win, lose) = (mk(1), mk(0));
        Self {
            states: st,
            index,
            p: [lose, win],
        }
    }
}

/// V with d → clip(d + k), row-wise over a (ROWS × S) table.
fn shift(v: &[f64], s: usize, k: i64) -> Vec<f64> {
    let mut out = vec![0.0; v.len()];
    for row in 0..ROWS {
        let src = (row as i64 + k).clamp(0, ROWS as i64 - 1) as usize;
        out[row * s..(row + 1) * s].copy_from_slice(&v[src * s..(src + 1) * s]);
    }
    out
}

/// `V (ROWS × S) @ P^T`, i.e. out[d, s] = Σ_j V[d, j] · P[s, j].
fn apply(v: &[f64], p: &[f64], s: usize) -> Vec<f64> {
    let mut out = vec![0.0; ROWS * s];
    for d in 0..ROWS {
        for i in 0..s {
            let mut acc = 0.0;
            for j in 0..s {
                acc += v[d * s + j] * p[i * s + j];
            }
            out[d * s + i] = acc;
        }
    }
    out
}

/// What the Matches ahead look like: types of Matches with a consensus side
/// (`q` = P(consensus side wins) under our probability, with a weight) and the
/// weight of Matches with none, where our favourite wins with mean `f_none`.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchTypes {
    pub q: Vec<f64>,
    pub w: Vec<f64>,
    pub w_none: f64,
    pub f_none: f64,
}

impl MatchTypes {
    /// The reference's uniform 50-90% favourite, either side.
    pub fn prior() -> Self {
        Self {
            q: (0..17).map(|i| 0.1 + 0.8 * i as f64 / 16.0).collect(),
            w: vec![1.0; 17],
            w_none: 0.0,
            f_none: 0.75,
        }
    }

    /// Histogram of `qs` in `bins` equal bins on [0, 1], each at its mean
    /// (as `catchup_dp.match_types`); the prior when `qs` is empty.
    pub fn from_q(qs: &[f64], none_favourites: &[f64], bins: usize) -> Self {
        let f_none = if none_favourites.is_empty() {
            0.75
        } else {
            none_favourites.iter().sum::<f64>() / none_favourites.len() as f64
        };
        let mut count = vec![0.0; bins];
        let mut sum = vec![0.0; bins];
        for &q in qs {
            let b = ((q * bins as f64) as usize).min(bins - 1);
            count[b] += 1.0;
            sum[b] += q;
        }
        let (mut q, mut w) = (Vec::new(), Vec::new());
        for b in 0..bins {
            if count[b] > 0.0 {
                q.push(sum[b] / count[b]);
                w.push(count[b]);
            }
        }
        if q.is_empty() && none_favourites.is_empty() {
            return Self::prior();
        }
        Self {
            q,
            w,
            w_none: none_favourites.len() as f64,
            f_none,
        }
    }
}

impl MatchTypes {
    /// The Matches ahead as a live bot sees them: `qs` of the remaining Matches
    /// it can compute, `none_favourites` of those with no consensus, and
    /// `unknown` more Matches (later rounds, empty slots) taken from the
    /// [`prior`](Self::prior).
    pub fn from_schedule(qs: &[f64], none_favourites: &[f64], unknown: usize) -> Self {
        let mut types = Self::from_q(qs, none_favourites, 40);
        if unknown == 0 {
            return types;
        }
        if qs.is_empty() && none_favourites.is_empty() {
            return Self::prior();
        }
        let prior = Self::prior();
        let share = unknown as f64 / prior.q.len() as f64;
        types.q.extend(&prior.q);
        types.w.extend(prior.w.iter().map(|w| w * share));
        types
    }
}

/// The value tables V_0..V_rmax of one League (size, noise, Match types).
pub struct Tables {
    /// `v[r]`: ROWS × S.
    pub v: Vec<Vec<f64>>,
    t: Transitions,
}

impl Tables {
    #[allow(clippy::needless_range_loop)] // dense numeric tables, indexed as in the reference
    pub fn build(n_opp: usize, eps: f64, types: &MatchTypes, rmax: usize) -> Self {
        let t = Transitions::new(n_opp, eps);
        let s = t.states.len();
        let mut v0 = vec![0.0; ROWS * s];
        for d in D as usize..ROWS {
            for j in 0..s {
                v0[d * s + j] = 1.0;
            }
        }
        let mut vs = vec![v0];
        let wsum: f64 = types.w.iter().sum::<f64>() + types.w_none;
        for _ in 0..rmax {
            let v = vs.last().unwrap();
            let mut u = [[vec![], vec![]], [vec![], vec![]]]; // u[outcome][ours]
            for outcome in 0..2 {
                for ours in 0..2 {
                    let mut acc = vec![0.0; ROWS * s];
                    for inc in 0..2 {
                        let part = apply(
                            &shift(v, s, ours as i64 - inc as i64),
                            &t.p[outcome][inc],
                            s,
                        );
                        for (a, b) in acc.iter_mut().zip(part) {
                            *a += b;
                        }
                    }
                    u[outcome][ours] = acc;
                }
            }
            let mut vn = vec![0.0; ROWS * s];
            for (&q, &w) in types.q.iter().zip(&types.w) {
                for k in 0..ROWS * s {
                    let cons = q * u[1][1][k] + (1.0 - q) * u[0][0][k];
                    let other = q * u[1][0][k] + (1.0 - q) * u[0][1][k];
                    vn[k] += w * cons.max(other);
                }
            }
            if types.w_none > 0.0 {
                let up = shift(v, s, 1);
                for k in 0..ROWS * s {
                    vn[k] += types.w_none * (types.f_none * up[k] + (1.0 - types.f_none) * v[k]);
                }
            }
            for x in &mut vn {
                *x /= wsum;
            }
            vs.push(vn);
        }
        Self { v: vs, t }
    }

    /// E[V_{r-1} | outcome, ours] from (d, s).
    #[allow(clippy::needless_range_loop)]
    fn after(&self, r: usize, d: i64, s: usize, outcome: usize, ours: i64) -> f64 {
        let v = &self.v[(r - 1).min(self.v.len() - 1)];
        let n = self.t.states.len();
        let mut total = 0.0;
        for inc in 0..2 {
            let di = (d + ours - inc as i64 + D).clamp(0, 2 * D) as usize;
            let p = &self.t.p[outcome][inc][s * n..(s + 1) * n];
            for j in 0..n {
                total += p[j] * v[di * n + j];
            }
        }
        total
    }

    /// (V if we take the consensus side, V if we take the other side).
    pub fn values(&self, r: usize, d: i64, c0: usize, c1: usize, q: f64) -> (f64, f64) {
        let s = self.t.index[&(c0, c1)];
        let cons = q * self.after(r, d, s, 1, 1) + (1.0 - q) * self.after(r, d, s, 0, 0);
        let other = q * self.after(r, d, s, 1, 0) + (1.0 - q) * self.after(r, d, s, 0, 1);
        (cons, other)
    }

    pub fn n_states(&self) -> usize {
        self.t.states.len()
    }
}

/// What the bot knows about the League before a Match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Situation {
    pub own: i64,
    pub leader: i64,
    pub c0: usize,
    pub c1: usize,
    /// Results not yet published, this Match included.
    pub r: usize,
}

impl Situation {
    /// From published Points: the bot's own and every other Member's.
    pub fn of(own: i64, opponents: &[i64], r: usize) -> Option<Self> {
        let leader = *opponents.iter().max()?;
        Some(Self {
            own,
            leader,
            c0: opponents.iter().filter(|&&o| o == leader).count(),
            c1: opponents.iter().filter(|&&o| o == leader - 1).count(),
            r,
        })
    }
}

/// `true` when taking the underdog is strictly better (ties: the favourite).
/// `p` is team A's probability, `consensus_a` whether the consensus side is
/// team A (`None`: no consensus, the DP does not run).
pub fn flips(tables: &Tables, sit: &Situation, p: f64, consensus_a: Option<bool>) -> bool {
    let Some(consensus_a) = consensus_a else {
        return false;
    };
    if sit.r < 1 {
        return false;
    }
    let fav_a = p >= 0.5;
    let q = if consensus_a { p } else { 1.0 - p };
    let d = (sit.own - sit.leader).clamp(-D, D);
    let (cons, other) = tables.values(sit.r, d, sit.c0, sit.c1, q);
    let (v_fav, v_dog) = if consensus_a == fav_a {
        (cons, other)
    } else {
        (other, cons)
    };
    v_dog > v_fav + 1e-12
}

// ---------------------------------------------------------------- live policy

/// Opponent model and options of a bot's catch-up policy. Absent from a bot's
/// config = off. The default model is the research's: favourite followers with
/// 10% noise.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CatchUpConfig {
    /// How often an opponent reverses the consensus side.
    #[serde(default = "default_noise")]
    pub noise: f64,
    /// Run the DP on a raw anchor probability too (a Match the promoted signal
    /// had no data for). The research: it then gains nothing. Off by default.
    #[serde(default)]
    pub allow_raw_anchor: bool,
    /// Matches of the Event the League's Match list does not show yet (later
    /// Swiss rounds, Playoff slots): the format's remaining Matches.
    #[serde(default)]
    pub unlisted_matches: usize,
}

fn default_noise() -> f64 {
    0.10
}

impl Default for CatchUpConfig {
    fn default() -> Self {
        Self {
            noise: default_noise(),
            allow_raw_anchor: false,
            unlisted_matches: 0,
        }
    }
}

impl CatchUpConfig {
    pub fn check(&self) -> Result<(), String> {
        if !(0.0..=0.5).contains(&self.noise) {
            return Err(format!("catch_up.noise {} is outside 0..=0.5", self.noise));
        }
        Ok(())
    }
}

/// How trustworthy a probability is as the DP's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calibration {
    /// A fitted signal's probability (the promoted signal; later the #72 forecaster).
    Calibrated,
    /// The Valve-rating anchor as it is: over-confident (90% favourites win ~74%).
    RawAnchor,
}

/// A Match's input to the DP: team A's win probability, the anchor's (whose
/// favourite the other Members most likely follow), and what kind of
/// probability `p` is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Input {
    pub p: f64,
    pub anchor: Option<f64>,
    pub calibration: Calibration,
}

/// The interface the DP's probability comes through. Until the forecaster
/// (#72) lands, its implementor is the promoted signal's live probability.
#[async_trait::async_trait]
pub trait ProbabilityInput: Send + Sync {
    async fn input(
        &self,
        game: &crate::Match,
        now: Instant,
    ) -> crate::Result<Option<Input>>;
}

/// Why the DP did not decide a Match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    RawAnchor,
    NoConsensus,
    NoStanding,
    NoOpponents,
    NothingLeft,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub flip: bool,
    pub v_favourite: f64,
    pub v_underdog: f64,
}

/// One League's decision: tables built from the remaining schedule's Match
/// types, then `decide` for the Match at hand.
pub fn decide(
    cfg: &CatchUpConfig,
    input: &Input,
    sit: &Situation,
    n_opp: usize,
    types: &MatchTypes,
) -> Result<Verdict, Refused> {
    if input.calibration == Calibration::RawAnchor && !cfg.allow_raw_anchor {
        return Err(Refused::RawAnchor);
    }
    let Some(anchor) = input.anchor else {
        return Err(Refused::NoConsensus);
    };
    if n_opp == 0 {
        return Err(Refused::NoOpponents);
    }
    if sit.r < 1 {
        return Err(Refused::NothingLeft);
    }
    let tables = Tables::build(n_opp, cfg.noise, types, sit.r);
    let consensus_a = anchor >= 0.5;
    let fav_a = input.p >= 0.5;
    let q = if consensus_a { input.p } else { 1.0 - input.p };
    let d = (sit.own - sit.leader).clamp(-D, D);
    let (cons, other) = tables.values(sit.r, d, sit.c0, sit.c1, q);
    let (v_favourite, v_underdog) = if consensus_a == fav_a {
        (cons, other)
    } else {
        (other, cons)
    };
    Ok(Verdict {
        flip: v_underdog > v_favourite + 1e-12,
        v_favourite,
        v_underdog,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binom_rows_sum_to_one() {
        for n in 0..8 {
            let s: f64 = binom(n, 0.9).iter().sum();
            assert!((s - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    #[allow(clippy::needless_range_loop)]
    fn transitions_are_stochastic() {
        let t = Transitions::new(4, 0.1);
        let s = t.states.len();
        for outcome in 0..2 {
            for i in 0..s {
                let total: f64 = (0..2)
                    .map(|inc| t.p[outcome][inc][i * s..(i + 1) * s].iter().sum::<f64>())
                    .sum();
                assert!((total - 1.0).abs() < 1e-12, "outcome {outcome} state {i}");
            }
        }
    }

    #[test]
    fn nothing_left_means_lead_or_tie_wins() {
        let tables = Tables::build(3, 0.1, &MatchTypes::prior(), 0);
        let s = tables.t.states.len();
        assert_eq!(tables.v[0][(D as usize) * s], 1.0);
        assert_eq!(tables.v[0][(D as usize - 1) * s], 0.0);
    }

    #[test]
    fn a_trailing_bot_with_one_match_left_takes_the_underdog() {
        // One behind, one Match left, the leader group takes the favourite:
        // only a win on the other side can tie, so the underdog is right.
        let cfg = CatchUpConfig::default();
        let input = Input {
            p: 0.55,
            anchor: Some(0.55),
            calibration: Calibration::Calibrated,
        };
        let sit = Situation::of(4, &[5, 3, 2], 1).unwrap();
        let v = decide(&cfg, &input, &sit, 3, &MatchTypes::prior()).unwrap();
        assert!(v.flip, "{v:?}");
        // Leading: stay with the favourite.
        let sit = Situation::of(6, &[5, 3, 2], 1).unwrap();
        assert!(!decide(&cfg, &input, &sit, 3, &MatchTypes::prior()).unwrap().flip);
    }

    #[test]
    fn raw_anchor_is_refused_unless_configured() {
        let input = Input {
            p: 0.55,
            anchor: Some(0.55),
            calibration: Calibration::RawAnchor,
        };
        let sit = Situation::of(4, &[5, 3, 2], 1).unwrap();
        let mut cfg = CatchUpConfig::default();
        assert_eq!(
            decide(&cfg, &input, &sit, 3, &MatchTypes::prior()).unwrap_err(),
            Refused::RawAnchor
        );
        cfg.allow_raw_anchor = true;
        assert!(decide(&cfg, &input, &sit, 3, &MatchTypes::prior()).is_ok());
    }

    #[test]
    fn no_consensus_and_no_opponents_do_not_run() {
        let cfg = CatchUpConfig::default();
        let mut input = Input {
            p: 0.5,
            anchor: None,
            calibration: Calibration::Calibrated,
        };
        let sit = Situation::of(0, &[1], 3).unwrap();
        assert_eq!(
            decide(&cfg, &input, &sit, 1, &MatchTypes::prior()).unwrap_err(),
            Refused::NoConsensus
        );
        input.anchor = Some(0.6);
        assert_eq!(
            decide(&cfg, &input, &sit, 0, &MatchTypes::prior()).unwrap_err(),
            Refused::NoOpponents
        );
        assert!(Situation::of(0, &[], 3).is_none());
    }

    #[test]
    fn match_types_use_bin_means_and_fall_back_to_the_prior() {
        assert_eq!(MatchTypes::from_q(&[], &[], 40), MatchTypes::prior());
        let t = MatchTypes::from_q(&[0.61, 0.62, 0.9], &[0.7, 0.8], 40);
        assert_eq!(t.w, vec![2.0, 1.0]);
        assert!((t.q[0] - 0.615).abs() < 1e-12);
        assert_eq!(t.w_none, 2.0);
        assert!((t.f_none - 0.75).abs() < 1e-12);
    }
}
