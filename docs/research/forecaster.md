# The calibrated forecaster (phase 4)

**Question.** Used as a pairwise forecaster (any two teams, a format, a cutoff), does the phase 3
best-log-loss model give better calibrated Pick'em slips and Match probabilities than the anchor?

**Code.** `kbml/forecaster.py` and `kbml/forecaster_report.py` under `research/ml/` on
`origin/Kulunchick/ml-forecaster` (`48ee8e2`), write-up `research/ml/FORECASTER.md` there. The
live port is in this repository: inference `sidecar/src/forecaster.rs` (#65), features
`sidecar/src/forecaster_features/` (#70), live wiring `sidecar/src/forecaster/live.rs` (#72),
retraining `sidecar/scripts/retrain/` (#71).

## Data

The extended archive ([archive.md](archive.md)). Per Match: the 2087 scored Matches,
walk-forward by Event as in phase 3. Pick'em: the 28 completed Swiss Stages of the Pick'em replay
([pickem.md](pickem.md)), each forecaster refitted on results known strictly before the Stage
opened; hypothetical pairings take the missing-data path for match-page features.

## Primary configuration (declared in `6c37831`, 2026-11-28)

- **Forecaster:** `lgbm-ext`: LightGBM on `p3_all`, trained on every non-qualifier Match of the
  extended archive known before the cutoff, hyperparameters by inner walk-forward.
- **Strategy:** B (maximise the simulated chance of at least 5 correct picks), 200,000 simulations
  per Stage, seed 33.
- **Rules** (paired Stage bootstrap, 28 Stages, 2000 resamples, 90%, seed 33):
  1. calibration: Brier of the "≥5 correct" event, `lgbm-ext` B − anchor B, wholly below zero;
  2. score: share of Stages with ≥5, `lgbm-ext` B − anchor B, wholly above zero.

## Results

| Forecaster, strategy B | Stages ≥5 | Mean predicted P(≥5) | Realised − predicted [90%] | Brier of ≥5 | Δ Brier vs anchor [90%] |
|---|---:|---:|---|---:|---|
| Anchor | 11/28 | 85.4% | −46.1 pp [−61.5, −30.4] | 0.465 | — |
| `lgbm-ext` | 14/28 | 38.7% | +11.3 pp [−5.2, +27.0] | 0.282 | −0.183 [−0.329, −0.037] |
| `logreg-ext` | 16/28 | 50.1% | +7.0 pp [−10.1, +23.0] | 0.281 | −0.183 [−0.317, −0.050] |

Stages with ≥5 for `lgbm-ext` B against anchor B: +3 [−2, +8].

Per Match, 2087 scored Matches:

| Forecaster | Log-loss | Brier | ECE | Over-confidence, mean(P favourite − favourite won) [90%] |
|---|---:|---:|---:|---|
| Anchor | 0.7943 | 0.2398 | 12.4 pp | +12.4 pp [+9.7, +15.0] |
| `lgbm-ext` | 0.6198 | 0.2152 | 1.3 pp | +0.6 pp [−1.4, +2.9] |
| `logreg-ext` | 0.6235 | 0.2158 | 2.5 pp | +2.4 pp [+0.7, +4.3] |

The anchor's 95-100% bin (414 Matches, predicted 98%) wins 76%; its 85-90% bin wins 65%.

## Verdict

1. **Better calibrated for Pick'em: yes**, by the declared rule. The anchor's slips claim an 85%
   chance of five and reach it on 39% of Stages.
2. **Reaches five more often: not measurably** on 28 Stages.
3. The gain is the calibration fix, not the extended archive: the in-scope models of the Pick'em
   replay are about as well calibrated (Brier 0.24 to 0.28).
4. `lgbm-ext` is the best-calibrated forecaster measured. Use its probabilities wherever a
   probability is shown or a decision depends on it (the Rationale's percentage, Pick'em P(≥5),
   Catch-up); its Match picks are as good as the anchor's, no better.

Exploratory: with `lgbm-ext` probabilities the fixed 40-60% catch-up window gets worse (−0.05 to
−0.11 in P(1st)): calibrated probabilities put twice as many Matches in that window. That led to
the DP ([catch-up.md](catch-up.md)).
