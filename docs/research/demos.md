# Do CS2 demo features add to the forecaster? (W5b)

**Question.** Round-level statistics from demos (economy, clutches, opening duels, pressure
rounds) and results-based pressure records: do they improve `lgbm-ext`?

**Code.** `research/ml/demos/demofeat.py` and `run_eval.py` on `origin/Kulunchick/ml-demos`
(`1f3569b`), write-up `research/ml/DEMOS.md` there; demo aggregation in
`sidecar/scripts/demos/` on `origin/Kulunchick/ml-data2`. Nothing was ported.

## Data

423 tier S/A Matches with a parsed demo (934 maps, 19,689 rounds), finished 2025-11-03 to
2026-11-15, almost all 2026-05 to 2026-11. 469 of the 892 selected Matches were not fetched: the
demo CDN served Cloudflare challenges to both IPs on 2026-11-29. Baselines: the walk-forward
predictions of the 2087 scored Matches (phase 4). No Holdout data were read and no download was made
for the evaluation.

## Primary (declared in `83bc04a`, 2026-11-29)

- **Model:** logistic regression with `logit(p_lgbm-ext)` as a fixed offset plus a ridge
  (λ = 20) on 12 standardised team differences: pistol, second round after a won or lost pistol,
  force vs full buy, full vs full, 1v1 and 1vN clutches, 4v5/3v5 states won, opening duels, map
  point rounds, elimination-match win rate, decider-map win rate. Shrunk, time-decayed
  (half-life 60 days) rates from prior demo maps only.
- **Eligibility:** both teams with at least 6 prior demo maps; walk-forward by Event with at least
  60 training Matches.
- **Rule:** keep if the 90% interval of the log-loss gain over `lgbm-ext` and over the
  recalibration-only control both lie wholly above zero; drop if the upper bound of the gain over
  `lgbm-ext` is below 0.005 nats; else "need more data". Twelve secondaries pre-declared for a
  Hansen SPA; a separate results-only line (L2) on all 2087 Matches.

## Results

243 Matches, 10 Events (cutoffs 2026-07-21 to 2026-11-15).

| Model | Log-loss | Accuracy | ECE |
|---|---:|---:|---:|
| Primary | 0.6406 | 64.2% | 3.7 pp |
| `lgbm-ext` | 0.6210 | 65.0% | 3.1 pp |
| `logreg-ext` | 0.6195 | 66.7% | 3.7 pp |
| Anchor | 0.6352 | 65.8% | 5.6 pp |

- Gain over `lgbm-ext`: **−0.0196 [−0.0350, −0.0040]** (the primary is worse); over the
  recalibration-only control −0.0150 [−0.0299, +0.0003]: the loss comes from the features.
- Secondaries: none helps (best, opening duels only, +0.0003 [−0.0054, +0.0059]); SPA p = 0.70, no
  survivor.
- L2, results-only pressure on 1,922 Matches: −0.0012 [−0.0035, +0.0009].

## Verdict

**Drop.** Demo statistics make a calibrated forecaster worse at this sample size, and no family
helps beyond noise. Detecting a 0.005-nat gain with 80% power would need about 3,570 Matches with
demos for both teams, more than the whole scored set. No more demo downloads for the forecaster;
the tables may serve descriptive uses only.
