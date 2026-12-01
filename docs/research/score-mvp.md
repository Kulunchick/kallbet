# Exact map score and Match MVP as prediction types

**Question.** Two new prediction types are being considered: the exact map score of a Bo3/Bo5
series and the Match MVP. How often can each be guessed, honestly and point in time?

**Code.** `kbml/score_mvp_data.py`, `kbml/score_mvp_report.py` under `research/ml/` on
`origin/Kulunchick/ml-score-mvp` (`68bce43`), write-up `research/ml/SCORE_MVP.md` there. Python
only, no new collection, no HLTV request. Nothing was ported.

## Data

The extended table: 11,064 Bo3/Bo5 Matches with a valid map score (1,774 scored S/A Bo3, 53 scored
S/A Bo5); 7,412 Matches with ten-player HLTV series stats, 1,757 of them scored S/A. Series
probability: `lgbm-ext` walk-forward. Holdout (Singapore Stage 2 onward, and anything from
2026-11-25 23:46:46 UTC) never read. Event bootstrap, 2000 resamples, seed 33, 90%.

## Primaries

- **Exact score** (declared in `2175c92`, 2026-11-29): the argmax of the scoreline distribution
  under independent maps with the per-map probability that reproduces `lgbm-ext`'s series
  probability. Headline: its Bo3 hit rate. Rule: its scoreline log-loss against the empirical
  bucket frequencies, "better" only if the interval lies wholly below zero. By algebra, declared in
  advance, the Bo3 argmax is always "favourite 2-0".
- **MVP** (re-declared in `a181826`, 2026-11-29, operator decision; results in `68bce43`): the MVP is
  the player with the highest series rating (ties: maps played, ADR, kills − deaths, player id).
  Candidates: the five of each team's previous HLTV Match. Model: P(MVP on team T) × a conditional
  logit on rolling player form. Rule: top-1 minus "best prior-rated player on the predicted
  winner", wholly above zero. **Not blind:** an exploratory row of the first run (`2175c92`, label
  = HLTV's viewer vote) had already shown this label.

## Results

**Exact score.** Bo3 hit rate **41.4% [39.5, 43.3]** (random 25%); "anchor favourite 2-0" 42.1%;
richer models 40.8% to 41.3%. The iid distribution is not better than the bucket frequencies
(log-loss −0.0034 [−0.0090, +0.0020]). Only 41.7% of S/A Bo3 went to three maps against 46.5%
under iid: map wins are positively correlated, so iid under-states P(favourite 2-0). Given the
right winner, 2-0 lands 62.6%. Bo5 (53 Matches): no conclusion.

**MVP (highest series rating).** Top-1 **26.0% [24.3, 27.8]**, top-3 52.9% [50.8, 55.3] (random 10%
and 30%). The simple rule gets 24.8% top-1: margin **+1.2 pp [+0.1, +2.2]**, above zero, so the
model beats it by the rule, about one extra hit per 100 Matches. 88.3% of rating MVPs come from the
winning team; top-1 is 32.8% when the favourite wins, 13.0% when it loses. The previous Match's
five contained the MVP 99.4% of the time. Highest ADR (date-stable secondary): 28.5% top-1, +4.1 pp
[+2.5, +5.7] over the simple rule. The earlier HLTV viewer-vote label: 23.7% top-1, no margin over
the simple rule (+0.9 pp [−0.5, +2.3]).

## Verdict

- **Exact score:** worth adding only as a bonus on top of the winner pick, not as its own type: the
  best strategy is mechanical ("favourite 2-0"), about 2 in 5 Bo3 picks land, and a 2-1 call pays
  about 25% of the time. If odds are shown, use the bucket frequencies.
- **MVP:** mostly luck with one obvious heuristic (the best player of the team you think wins):
  about 1 in 4. A "name three" format lands about half the time. The game does not need a model to
  set or explain the pick. Not built; a product decision for the operator.
