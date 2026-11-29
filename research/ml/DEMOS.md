# Do CS2 demo features add to the forecaster? (W5b value test)

Status: **evaluated**. The primary was declared in commit `83bc04a` (pushed before any real-outcome run; the only earlier run was a
smoke test with permuted outcomes, `KB_DRY=1`). Verdict: **drop** (see Results). Raw numbers: `research/ml/demos/results/results.json`.

## Data inventory (counts seen before the declaration)

- Demos: 423 S/A Matches (417 local + 6 server), 934 maps, 19,689 rounds, 128,058 deaths, 134,385 clutch/advantage
  situations, 9,336 player-map rows, 1,868 team-map records, 52 teams; Matches finished 2025-11-03 .. 2026-11-15, almost all
  2026-05 .. 2026-11 (the demo CDN blocked both of our IPs on 2026-11-29; 469 of the 892 selected Matches were not fetched).
- Table: `derived/demos/demo_team_map_side.parquet` (match x map x team x side), `demo_team_map_situational.parquet`,
  `demo_player_map.parquet`, `demo_rounds.parquet`, `demo_deaths.parquet`, `demo_states.parquet`. Team ids are PandaScore ids
  (the same ids as the Match table); 10% of team-maps needed the clan-name fallback (`demofeat.team_map_records`).
- Baselines: walk-forward predictions of the 2,087 scored Matches in `ml-cache/research-archive-ext/signals/preds.parquet`
  (`lgbm-ext`, `logreg-ext`, `anchor`; ml-signals branch, FORECASTER.md / SIGNALS.md). The holdout (Singapore Stage 2+, anything
  after 2026-11-25) is not in these files and nothing here reads it.
- Eligibility counts (outcome-free; Matches of the 2,087 where both teams have >= N prior demo maps): 

| N prior demo maps per team | eligible Matches | Events |
|---:|---:|---:|
| 2 | 477 | 26 |
| 3 | 367 | 17 |
| 4 | 347 | 13 |
| 6 | 316 | 13 |
| 8 | 296 | 12 |

(the N=1/2 rows include 2025-11 Matches from the 6 server demos; they were not used to choose N beyond "6 rates are stable".)

## Primary declaration (committed before any evaluation)

- **Model:** logistic regression, `logit(P(team A wins)) = intercept + logit(p_lgbm-ext) + sum_j b_j z_j`, the offset has
  coefficient 1 (not fitted), intercept unpenalised, ridge penalty `lambda = 20` on the standardised team-difference features
  (`z_j = (A - B)_j / sd_j`, sd from the training rows). Newton fit (`demofeat.fit_ridge_offset`).
- **Features (12, all A minus B):** shrunk, time-decayed rates from the team's prior demo maps: `pistol` (pistol-round win),
  `r2_win` (second round after a won pistol), `anti_eco` (second round after a lost pistol), `force` (force vs full buy),
  `full` (full vs full), `clutch1` (1v1), `clutch2p` (1v2..1v5), `disadv` (4v5 and 3v5 states won), `opening` (opening duels),
  `pressure` (rounds at map point for or against), plus results-only `elim_wr` (win rate in Matches while facing elimination:
  Swiss with 2 losses in the Stage, playoff Matches whose name has no "upper") and `decider_wr` (deciding map of a series that was
  level). Rate = `(sum w*wins + k*p0) / (sum w*n + k)`, weights `w = 0.5^(age/60 days)` of the demo Match, `p0` = pooled prior rate,
  pseudo-counts k = 12, 12, 12, 15, 60, 8, 20, 25, 60, 25 (in the order above); results features k = 10, equal weights.
- **Point in time:** a demo map is used only if its Match finished strictly before the target Match's cutoff; results features
  likewise; team-level features only (the played map is not used, no veto).
- **Eligibility:** both teams have >= **N = 6** prior demo maps.
- **Fitting:** walk-forward by Event: for the target's Event, train on eligible Matches whose finish is strictly before the Event's
  first cutoff; **minimum 60 training Matches**, otherwise the Match is not evaluated (no fallback).
- **Evaluation set:** eligible Matches of the 2,087 scored ones with a fitted model (the same Matches for every comparison).
- **Metrics:** log-loss (primary), Brier, accuracy, ECE (5 bins over the favourite's confidence); gain = loss(baseline) - loss(model)
  per Match, 90% Event bootstrap (2,000 resamples, seed 33, kbml `stats.event_bootstrap`). n and Events are reported as they are.
- **Decision rule (written now):** *keep* if the 90% interval of the gain over `lgbm-ext` lies wholly above 0 **and** the interval of the
  gain over the recalibration-only control (same model with no features) lies wholly above 0; *drop* if the upper bound of the
  gain over `lgbm-ext` is below 0.005 nats; otherwise *need more data*, with `n = ((1.645 + 0.84) * sd / 0.005)^2` Matches
  (sd = sample sd of the per-Match loss difference), i.e. the n for 80% power at an effect of 0.005 nats.

## Pre-declared secondary configurations (Hansen SPA against the `lgbm-ext` loss, Event block bootstrap, seed 33)

Same evaluation set; `kbml/spa.py` (ml-signals): only_econ, only_clutch, only_opening, only_pressure_rounds, only_results_pressure,
demo_features_only (no results features), recalibration_only (control), lambda 5, lambda 80, half-life 30 days, half-life 120 days,
offset on `logreg-ext` instead of `lgbm-ext`. Every other idea (other windows, N, k, more models) is exploratory and will be labelled so.
The recalibration-only control is expected to beat the raw benchmark when `lgbm-ext` is mis-calibrated on this subset; the primary is
therefore also read against that control (decision rule above).

## Pre-declared separate line L2: results-only pressure over the full history

Features `elim_wr`, `decider_wr` only, offset `lgbm-ext`, lambda 20, walk-forward by Event on all 2,087 scored Matches (2023-24
Matches included where in the table), minimum 150 training Matches, same bootstrap. Reported separately; not part of the SPA family.

## Code

`research/ml/demos/demofeat.py` (features and model), `research/ml/demos/run_eval.py` (evaluation). Python from the ml-core venv;
`kbml` imported from the ml-signals worktree. Demo aggregation: `sidecar/scripts/demos/` (branch ml-data2).

## Results (primary as declared; `run_eval.py`, 243 Matches, 10 Events, cutoffs 2026-07-21 .. 2026-11-15)

Eligible Matches 316 (both teams >= 6 prior demo maps); 243 had >= 60 prior eligible Matches to train on.

| Model (same 243 Matches) | log-loss | Brier | accuracy | ECE |
|---|---:|---:|---:|---:|
| **primary** (lgbm-ext offset + demo + results features) | 0.6406 | 0.2239 | 64.2% | 3.7 pp |
| lgbm-ext (baseline) | 0.6210 | 0.2154 | 65.0% | 3.1 pp |
| logreg-ext | 0.6195 | 0.2127 | 66.7% | 3.7 pp |
| anchor | 0.6352 | 0.2189 | 65.8% | 5.6 pp |

Gain in log-loss (baseline minus model, positive = the primary is better; 90% Event bootstrap, seed 33):

| vs | gain | 90% interval |
|---|---:|---|
| lgbm-ext | **-0.0196** | [-0.0350, -0.0040] |
| logreg-ext | -0.0211 | [-0.0368, -0.0029] |
| anchor | -0.0054 | [-0.0330, +0.0248] |
| recalibration-only control (same model, no features) | -0.0150 | [-0.0299, +0.0003] |

The primary is **worse** than the baseline it was meant to improve; the whole interval is below zero. The control row says the loss is
caused by the features (adding 12 noisy differences costs 0.015 nats), not by recalibrating the offset.

### Secondary configurations (gain over lgbm-ext, same Matches)

| Configuration | log-loss | gain vs lgbm-ext [90%] |
|---|---:|---|
| only_opening | 0.6206 | +0.0003 [-0.0054, +0.0059] |
| only_pressure_rounds | 0.6244 | -0.0034 [-0.0107, +0.0032] |
| recalibration_only (control) | 0.6256 | -0.0047 [-0.0079, -0.0010] |
| only_clutch | 0.6301 | -0.0091 [-0.0123, -0.0059] |
| only_results_pressure (elimination / decider) | 0.6301 | -0.0091 [-0.0139, -0.0040] |
| lambda 80 | 0.6301 | -0.0092 [-0.0168, -0.0016] |
| only_econ | 0.6364 | -0.0155 [-0.0249, -0.0043] |
| demo_features_only | 0.6369 | -0.0159 [-0.0284, -0.0035] |
| half-life 30 days | 0.6374 | -0.0164 [-0.0336, -0.0002] |
| offset logreg-ext | 0.6400 | -0.0191 [-0.0484, +0.0137] |
| half-life 120 days | 0.6432 | -0.0222 [-0.0370, -0.0062] |
| lambda 5 | 0.6577 | -0.0368 [-0.0633, -0.0084] |

**Hansen SPA** (12 secondaries against lgbm-ext, Event block bootstrap, 2,000, seed 33): T = 0.097, p = **0.70** (consistent),
0.52 lower, 0.88 upper; no survivors. The best configuration (opening duels only) beats the benchmark by 0.0003 nats: nothing.

### Separate line L2: results-only pressure over the full history

1,922 Matches, 52 Events (walk-forward, >= 150 training Matches): log-loss 0.6229 against 0.6216 for lgbm-ext, gain **-0.0012
[-0.0035, +0.0009]**; ECE 0.8 pp for both. Elimination-match and decider-map records add nothing measurable beyond lgbm-ext.

### What the final fit looked like (all 316 eligible Matches, per standardised unit; for reading only)

Largest coefficients: opening duels -0.17, pressure rounds -0.12, anti-eco -0.11, elimination record -0.11, decider record +0.11.
Signs flip between the signal families and are not stable in any reading (e.g. a team that wins opening duels more is not
predicted to win more once lgbm-ext is in), the usual picture of fitting noise.

## Verdict

**Drop (for the value test as run).** By the declared rule: the interval of the gain over lgbm-ext is wholly below zero and its upper
bound (-0.004) is below the 0.005-nat threshold. Plain words: with 243 Matches, ~9 months of demos and teams that have 6+ maps of
history, round-level demo statistics do not improve a calibrated forecaster that already knows ratings, form, map pool and
players; adding them makes it worse (-0.020 nats), and no single family (economy, clutch, opening, pressure rounds, elimination /
decider records) helps beyond noise. The L2 line on 1,922 Matches says the same for the results-only pressure features
(-0.001, interval includes zero).

**What more data would do:** the per-Match standard deviation of the loss difference is 0.120. To detect a gain of 0.005 nats
with 80% power at the 90% level you need about **3,570 Matches** with demo features for both teams, 15 times the 243 evaluated here and
more than the whole scored set (2,087). A 0.01-nat gain needs about 890. So the question "is there a small real effect" cannot be
answered with this archive; the question "is it a big win" can: no. Demos of the other ~470 selected Matches would raise n from 243
to perhaps 450 and would still be too few for small effects. Recommendation: do not spend more demo downloads (and no further
IP-risking collection) for the forecaster; keep the tables for descriptive use (team profiles in the Rationale) only.

## Caveats

- Only 10 Events and 243 Matches in the evaluation set; the demo window is short (rates are built from a handful of maps per team);
  the effect size that could be detected at this n is about 0.02-0.03 nats.
- Team ids of 10% of team-maps came from a clan-name similarity fallback; the team-level rates are noisy by construction.
- `lgbm-ext` predictions were fitted by Event on the full extended archive; the demo model is stacked on its predictions, so any
  overlap with information it already holds (ratings, form, players) is by design removed.
- 469 of the 892 selected Matches have no demo (the demo CDN blocked our IPs on 2026-11-29); the evaluated Matches are those whose teams
  appear in the 423 parsed ones.
- No holdout data were read; no download was made for this step.
