# Swiss Pick'em replay

**Question.** On completed Swiss Stages, how many of the ten Pick'em picks (two 3-0, two 0-3, six
advance) does each forecaster and slip strategy get right, and how often does it reach five?

**Code.** `kbml/pickem_check.py` under `research/ml/` on `origin/Kulunchick/ml-forecaster`
(`48ee8e2`; the replay was added in `26db204`), write-up `research/ml/PICKEM.md` there. The live
Pick'em with the forecaster (#74) ports its simulator and strategy B:
`sidecar/src/adapters/pickem/forecast.rs`, checked against `sidecar/tests/fixtures/pickem_forecast/`.

## Data

28 completed 16-team Swiss Stages, Perfect World Major Shanghai 2024 to PGL Major Singapore 2026
Stage 1, from the research snapshot; Singapore Stage 1 from the saved fixture plus its last nine
results from PandaScore. RMR and qualifier Swiss Stages are left out. Holdout Stages are not read.

## Method

At each Stage's opening time every input (ratings, lines, rank badges, match history) is frozen
for all 120 possible pairings in both formats; each learned model is fitted on results finished
strictly before that time. 200,000 simulated Stages per model, seed 33, with the real round-one
pairings, the observed formats by win/loss bucket, Buchholz ranking and rematch rules; seeds from
published tables where they exist (12 Majors, where replaying the real results reproduced every
pairing), else by summed Bo1 strength. Strategy A maximises expected correct picks (exact
assignment); strategy B searches for the highest simulated chance of at least five (role swaps
from A and two random slips; a local optimum). Intervals: 28 whole Stages resampled 20,000 times,
seed 33, 95%.

**No primary was declared:** this replay is descriptive. The pre-registered comparison on it is
phase 4 ([forecaster.md](forecaster.md)).

## Results

| Model | Strategy | Mean correct (95%) | Stages ≥5 |
|---|---|---|---:|
| Anchor | A | 4.25 (3.64–4.86) | 13/28 |
| Anchor | B | 4.25 (3.64–4.86) | 11/28 |
| Valve rating only | B | 4.21 (3.61–4.86) | 11/28 |
| Anchor + Bo1 map-pool veto | B | 4.43 (3.82–5.04) | 14/28 |
| logreg baseline | B | 4.43 (3.86–5.04) | 14/28 |
| lgbm all | B | 4.57 (3.96–5.18) | 14/28 |
| HLTV top six as advance | — | 3.61 (3.18–4.07) | 8/28 |
| Random legal slip | — | 2.57 (2.25–2.93) | 1/28 |

A uniform random slip has an exact mean of 2.75 correct and a 7.95% chance of at least five.

## Verdict

Every forecaster beats the HLTV-rank rule and chance by a wide margin, and they are within noise
of each other: the intervals overlap fully, and Stages of the same Major share teams, which makes
the Stage bootstrap optimistic. What separates them is calibration (the anchor claims P(≥5) of
85% and reaches 39%), tested in [forecaster.md](forecaster.md). Attempts to improve the simulator
itself are in [swiss.md](swiss.md).
