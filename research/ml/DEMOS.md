# Do CS2 demo features add to the forecaster? (W5b value test)

Status: **primary declared, not yet evaluated** (this section is committed before `run_eval.py` is run on real outcomes).
The only run so far was a smoke test with permuted outcomes (`KB_DRY=1`, results meaningless), to catch crashes.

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
