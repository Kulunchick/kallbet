# Pick'em Swiss simulator with correlated tournament form (phase 5)

**Question.** The Pick'em simulator draws every Match of a Swiss Stage independently. Real teams
peak or collapse for a whole Stage, which fattens the tails. Do correlated per-team form shocks, an
ensemble of the two forecasters, a regularised strategy B or a between-Stage update give better
calibrated or better scoring slips? (Four ideas from an external review; its synthetic effect
sizes were not reused.)

**Code.** `kbml/swiss_form.py`, `kbml/swiss_report.py`, `kbml/swiss_gpu.py` under `research/ml/`
on `origin/Kulunchick/ml-swiss` (`6ef98d1`), write-up `research/ml/SWISS.md` there. Nothing was
ported.

## Data and method

The 28 Stages of the Pick'em replay ([pickem.md](pickem.md)) with phase 4's cached pairwise
probabilities (no refit). Per run, team i gets one logit shock η_i ~ N(0, σ_form² + σ_i²) for all
its Matches; σ_i = 0.3 × a point-in-time uncertainty score (thin recent play, new roster,
isolation); σ_form ∈ {0, 0.15, 0.30, 0.45} chosen walk-forward per Stage by the Brier of "≥5
correct" on earlier Stages. 200,000 runs per Stage, seed 33, GPU simulator.

## Primary (declared in `0ef57da`, 2026-11-28)

Logit ensemble 0.5 `logreg-ext` + 0.5 `lgbm-ext`, walk-forward σ_form, strategy B. Rules (paired
Stage bootstrap, 2000 resamples, 90%, seed 33): (1) Brier of ≥5 below `logreg-ext` B's: interval
wholly below zero; (2) Stages with ≥5 above the anchor's: interval wholly above zero.

## Results

| Variant | Stages ≥5 | Predicted P(≥5) | Brier of ≥5 | Δ Brier vs `logreg-ext` B [90%] | Δ Stages ≥5 vs anchor B [90%] |
|---|---:|---:|---:|---|---|
| Anchor B | 11/28 | 85.4% | 0.465 | +0.183 [+0.050, +0.317] | — |
| `logreg-ext` B | 16/28 | 50.1% | 0.281 | — | +5 [+0, +10] |
| **Primary** | 15/28 | 43.6% | 0.290 | +0.009 [−0.019, +0.036] | +4 [+0, +8] |
| Ensemble 0.5, independent | 15/28 | 44.9% | 0.282 | +0.001 [−0.022, +0.024] | +4 [+0, +8] |
| Ensemble weight walk-forward | 14/28 | 43.9% | 0.265 | −0.016 [−0.046, +0.013] | +3 [−2, +8] |

Same verdicts without Singapore Stage 1 (27 Stages).

- Correlated form lowers the predicted P(≥5) (the shocks spread the score, whose mean is below 5),
  moving the under-confident forecasters further from the 50% realised; Brier is flat or worse as
  σ_form grows (0.282, 0.283, 0.288, 0.292). Walk-forward picks σ_form = 0 for `lgbm-ext` in 22 of
  28 Stages.
- Regularised B: λ = 0 was chosen in every Stage, a no-op. Between-Stage update: κ = 0.2 in 6
  Stages, no change in Stages ≥5 or Brier.
- Noise floor: re-drawing the same slips changes the ≥5 count by ±1 Stage.

## Verdict

**Neither rule is met; nothing here beats `logreg-ext` B or the independent simulator
measurably.** The live Pick'em (#74) keeps the independent simulator and strategy B.
