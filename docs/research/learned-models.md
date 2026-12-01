# Can a learned model pick more Match winners than the anchor? (phases 1 to 3)

**Question.** KallBet scores the picked winner. Does a model trained on public data (ratings,
results, HLTV pages, the weekly HLTV ranking) pick more winners than the anchor (0.8 market + 0.2
Valve rating, in logit)?

**Code.** Python package `kbml` under `research/ml/` on `origin/Kulunchick/ml-core` (`5ccc773`),
full write-up `research/ml/REPORT.md` there. Not in this repository.

## Data

- Phases 1 and 2: the frozen research archive snapshot (`research-archive-t48-snapshot2`,
  [archive.md](archive.md)). Evaluated on the 2087 in-scope Matches with an anchor (tier S/A,
  2024-07-29 to 2026-11-15, qualifiers and RMRs left out), 56 Events.
- Phase 3: the extended archive (`research-archive-ext`). The scored set is exactly the same 2087
  Matches; the 8,800 new rows (tier S/A 2023-09 to 2024-07, tier B, tier C, qualifiers) are
  training and history only, always walk-forward. Rows by block: 2126 in scope, 572 S/A 2023-24,
  316 tier B, 8032 tier C, 1890 qualifier.

## Method

Logistic regression (`logreg`), LightGBM (`lgbm`) and a small MLP, both team orientations,
hyperparameters by inner walk-forward on training Events only, walk-forward by Event (a model for
Event E is fitted on Events that ended before E began). Feature groups: phase 1 `baseline` (the
anchor's inputs, Elo, form, head-to-head, rest, stakes), phase 2 HLTV groups (`rank`, `opp_form`,
`past_form`, `hltv_h2h`, `players`, `map_pool`, `sides`, `standin`, `roster`, `stakes`), phase 3
`hltv_rank_weekly` and `tier`. Intervals: Event bootstrap, 2000 resamples, seed 33, 90%.

## Primary configurations and rule

| Phase | Primary | Declared in |
|---|---|---|
| 2 | `logreg` on `full` (baseline + every HLTV group) | `28b1944` (2026-11-27) |
| 3 | `logreg` on `p3_rw` (baseline + weekly HLTV rank + tier), trained on in-scope + S/A 2023-24 + B + C | `4404cd6` (2026-11-28) |

Rule for both: the model "picks more winners" only if the 90% interval of (model − anchor)
accuracy on the same Matches lies wholly above zero. Everything else is exploratory.

## Results

Anchor on the 2087 Matches: accuracy 65.84%, log-loss 0.7943.

| Configuration | Accuracy | Δ accuracy [90%] | Log-loss | Δ log-loss [90%] |
|---|---:|---|---:|---|
| Phase 2 primary, logreg full | 65.4% | −0.4 pp [−1.5, +0.6] | 0.6605 | −0.134 [−0.203, −0.068] |
| Phase 2 best accuracy, logreg baseline + map_pool | 66.3% | +0.5 pp [−0.5, +1.5] | 0.6417 | −0.153 [−0.220, −0.092] |
| Phase 2 mlp full | 63.6% | −2.3 pp [−3.6, −1.0] | 0.7135 | −0.081 [−0.152, −0.012] |
| Phase 3 primary, logreg p3_rw, all rows (`logreg-ext`) | 65.8% | −0.0 pp [−1.1, +1.0] | 0.6235 | −0.171 [−0.231, −0.114] |
| Phase 3 best accuracy, logreg p3_all, all rows | 66.5% | +0.6 pp [−0.5, +1.7] | 0.6229 | −0.171 [−0.233, −0.114] |
| Phase 3 best log-loss, lgbm p3_all, all rows (`lgbm-ext`) | 65.3% | −0.6 pp [−2.0, +0.8] | 0.6198 | −0.175 [−0.239, −0.114] |

- Of 36 phase 2 and 45 phase 3 configurations, none has an accuracy interval wholly above zero;
  several are measurably worse (mlp, lgbm on the tier S slice −2.0 pp [−3.5, −0.6]).
- More training rows improve probabilities, not picks: the phase 3 primary against the same model
  trained on in-scope rows only, paired: log-loss −0.0205 [−0.0415, −0.0027], accuracy
  −0.05 pp [−0.99, +0.93].
- The width of the accuracy interval stays at about 2 pp (1.8 to 2.35) whatever the training set:
  it is set by the 2087 evaluated Matches in 56 Events. Narrower intervals need more evaluated
  Matches, that is, time.
- LightGBM leans on the HLTV rank (phase 3: weekly rank ratio and points ratio together 39% of
  gain), but the rank says what the market and the Valve rating already say.
- Down-weighting tier C to 0.3 changes nothing measurable.
- Hansen SPA over all 117 configurations of phases 2 to 5 ([signals.md](signals.md)): every one
  beats the anchor on log-loss (p < 0.001); none picks more winners (best +0.6 pp, p = 0.82).

## Verdict

**No, in three phases.** About 65.8% of winners is the ceiling with these public data; the
anchor's pick is as good as any learned pick measured. What a model does learn is the fix of the
over-confident Valve rating: log-loss 0.794 → about 0.62. That gain is what the live forecaster
ships ([forecaster.md](forecaster.md)): better probabilities for the Rationale, Pick'em and
Catch-up, the same Match picks.
