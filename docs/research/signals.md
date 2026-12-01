# Add-on signals for the forecaster (phases 5 and 5b)

**Question.** Do any of six ideas improve `lgbm-ext`? A: two-stage market fusion; B: Bo3 veto
simulation with empirical-Bayes map strength; C: OpenSkill player ratings; D: travel; E: a
multiple-testing check over everything so far (Hansen SPA); F: rolling player history from HLTV
Rating 3.0 pages. (A to D came from an external review whose effect sizes were synthetic; every
factual claim, such as map-pool change dates, was derived from our own archive.)

**Code.** `kbml/features_signals.py`, `kbml/signals_report.py`, `kbml/spa.py` under `research/ml/`
on `origin/Kulunchick/ml-signals` (`28443db`), write-up `research/ml/SIGNALS.md` there. Nothing was
ported.

## Data

The extended archive, the 2087 scored Matches, walk-forward by Event as in phase 3. A: the 777
priced scored Matches (21 Events, 2026). F: the W5 data ([hltv-data.md](hltv-data.md)): 11,214 HLTV
pages and a Match → page list of 9,306 links.

## Primaries and rules

| Phase | Primary | Rule | Declared in |
|---|---|---|---|
| 5 | `lgbm-ext` + A (stage 1: `lgbm-ext` without market columns, out of sample; stage 2: logistic regression on logit(p_fund) and the logits of Pinnacle (power de-vig), Polymarket and Kalshi) on the 777 priced Matches | Δ log-loss interval wholly below zero | `edc8310` (2026-11-28) |
| 5b | `lgbm-ext` + F (per player the last 20 maps of Rating 3.0, Swing, eK−eD, eADR, eKAST shrunk to the team mean; per lineup mean, max, core-five continuity) on the 2087 Matches | Δ log-loss interval wholly below zero | `9370ca4` (2026-11-28) |

Event bootstrap, 2000 resamples, seed 33, 90%. Everything else is exploratory.

## Results

| Signal | Δ log-loss [90%] | Other |
|---|---|---|
| **A, primary** (777 priced) | +0.0083 [−0.0098, +0.0331] | accuracy +1.2 pp [+0.2, +2.2], does not survive SPA |
| A `fund_market` (one chain-market logit, exploratory) | −0.0058 [−0.0135, +0.0018] | best A variant |
| De-vig power or Shin vs proportional (301 Pinnacle prices) | within ±0.001 | overround 1.050 |
| Line movement in the last ~12 h | close no better than early price: +0.0008 [−0.0026, +0.0040] | mean CLV toward the model +0.016 logit [+0.006, +0.026] |
| B, Bo3 veto EB, alone vs anchor (1,774 Bo3) | — | accuracy −2.1 pp [−3.6, −0.7]; blended 0.8/0.2 −1.7 pp [−3.0, −0.5]; without shrinkage −4.0 pp |
| B as add-on to `lgbm-ext` | +0.0006 [−0.0010, +0.0022] | accuracy +0.6 pp [+0.1, +1.1], does not survive SPA |
| C, OpenSkill add-on | −0.0019 [−0.0036, −0.0001] | the only interval below zero; SPA p = 0.30 for the family |
| D, travel, on `lgbm-ext` / `logreg-ext` | +0.0010 [−0.0006, +0.0027] / +0.0031 [+0.0006, +0.0057] | harmful in logreg; team location is not dated |
| **F, primary** | −0.0004 [−0.0019, +0.0011] | accuracy +0.4 pp [−0.1, +0.9] |

**E, Hansen SPA** (Event block bootstrap) over 117 configurations of phases 2 to 5b against the
anchor: every configuration beats the anchor on log-loss (p < 0.001); **none picks more winners
(best +0.6 pp, p = 0.82)**. Add-ons against their own base: none survives (log-loss p = 0.35,
accuracy p = 0.29 with F).

The recovered HLTV links (9,306 instead of 7,641) barely move the bases (`lgbm-ext` −0.0013
[−0.0041, +0.0014]), so earlier comparisons were not distorted by missing pages.

## Verdict

**No add-on earns a change to `lgbm-ext`.** Market fusion, de-vig method, liquidity, line
movement, the Bo3 veto simulation, travel and rolling Rating 3.0 history add nothing measurable;
`lgbm-ext` already reads the chain's market logit and a decayed per-player rating. Worth a
pre-registered re-test when more priced Events exist: OpenSkill as an add-on (C) and fusion with a
single chain-market logit (A `fund_market`).
