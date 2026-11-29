# Exact map score and match MVP: can we guess them? (candidate prediction types)

KallBet is a points-only game among friends. Two new prediction types are being considered: the
exact map score of a Bo3 / Bo5 series (2-0, 2-1, 1-2, 0-2; 3-0 … 0-3) and the match MVP. This page
measures, honestly and point in time, how often each can be guessed. Python only, no new
collection, no HLTV requests; the archive and the derived player table are read only.

## Primary declarations (written and committed before any evaluation)

Nothing about scorelines or MVPs had been looked at when this section was committed: only the
column layout of the table, the player-stats parquet and the fact that saved HLTV match pages carry
a highlighted-player box (`potm-container`, headed "Player of the match" with a vote share, or
"Top player in match"). Holdout (PGL Singapore 2026 Stage 2 onward and anything at or after
2026-11-25 23:46:46 UTC) is never read: the Match table drops it, and every HLTV record or page
used here is filtered to `started_at` before that instant.

Common protocol: point in time (only results whose finish is strictly before the Match's cutoff;
an HLTV record not linked to the Match table counts as finished 12 h after its start), walk-forward
by Event (a model or frequency table for Event E uses only Events that ended before E began), 90%
intervals by the Event-level paired bootstrap of `kbml.stats` (2000 resamples, seed 33). Series
probability p = `lgbm-ext` walk-forward prediction (the saved phase 4 predictions for the 2087
scored Matches; the same procedure re-run with every non-duplicate Match evaluated for the other
tiers). Favourite = the team with p ≥ 0.5.

Primary evaluation set: the scored tier S/A Matches (in scope, with an anchor; 2087 in all). All
other tiers (S/A 2023-24, B, C, qualifiers) are reported separately and are exploratory.

### (a) Exact score

- **Primary model:** invert the series formula for an iid per-map probability q (Bo3:
  p = q²(3 − 2q); Bo5: p = q³(10 − 15q + 6q²)), compute P(each scoreline) under iid maps, predict the
  argmax. Note, by algebra before any data: in a Bo3 the iid argmax is always "favourite 2-0"
  (P(2-0) = q² > P(2-1) = 2q²(1 − q) whenever q > ½), so its hit rate equals the naive baseline
  "lgbm-ext favourite 2-0"; in a Bo5 it is favourite 3-1 when q < ⅔, else 3-0.
- **Primary question:** the exact-score hit rate of the primary model on the scored S/A **Bo3**
  Matches, with its 90% interval. That is the headline number.
- **Primary comparison and rule:** quality of the scoreline distribution, mean Bo3 scoreline
  log-loss of the iid model minus that of the empirical baseline (scoreline frequencies by
  favourite-strength bucket, p_fav in [.50, .55), [.55, .60), [.60, .65), [.65, .70), [.70, .80),
  [.80, 1], from Bo3 Matches of all tiers in Events that ended before the Event began, +0.5
  smoothing, pooled over buckets when a bucket has fewer than 30 Matches). The iid model "gives a
  better scoreline distribution" only if the interval lies wholly below zero; "worse" if wholly
  above.
- Exploratory: anchor-favourite 2-0, uniform (25% / 1⁄6), the bucket baseline's argmax, a direct
  multinomial model on the favourite-oriented scoreline (logit p_fav and the point-in-time
  `map_pool` features; never the Match's own veto), a map-level pick-advantage model (own pick
  won with logit q + δ, opponent pick logit q − δ, decider logit q; δ fitted walk-forward on earlier
  played maps with their veto), RPS, calibration of P(predicted scoreline), confusion matrices, hit
  rate given the right winner, share of Bo3 that go to three maps by bucket against iid, Bo5.

### (b) Match MVP

- **Label (primary):** the player in the HLTV match page's highlighted-player box (HLTV's "Player
  of the match", decided by user vote, or "Top player in match" on pages without a vote). Matches
  whose page has no box, or whose series stats lack ten players, are left out (count reported).
  Secondary labels, because the rating changed version (Rating 2.0 until 2023-10-08, 3.0 from
  2023-10-16, recomputed): highest series rating (ties: higher ADR, then higher kills − deaths, then
  lower player id), highest ADR (ties: kills − deaths, player id) and highest kills − deaths (ties:
  ADR, player id), the last two date-stable.
- **Candidates (primary):** for each team, the five players of its previous HLTV match (by HLTV
  team id, finished before the cutoff); if the team has none, the lineup listed on the page. The
  page lineup (as HLTV lists it; the saved page was fetched after the Match, so it may have been
  corrected) is reported as the alternative, with how often the two differ and how often the MVP
  is not among the candidates (an automatic miss).
- **Primary model:** P(MVP = i on team T) = P(MVP on T) × s(i | T), with P(MVP on T) =
  p_T·r + (1 − p_T)(1 − r), r = share of earlier labelled Matches whose MVP was on the winning team,
  and s a conditional logit over T's five candidates on rolling point-in-time player form (decayed
  rating, ADR, kills − deaths per round, log maps played, AWP pill on the listed lineup, earlier
  share of matches as MVP, no history / stand-in flags), fitted walk-forward by Event on earlier
  labelled Matches of all tiers. Predict the argmax (top-1) and the three most likely (top-3).
- **Primary question:** top-1 hit rate of the primary model on the scored S/A Matches (all formats)
  with the primary label and candidates, with its 90% interval.
- **Primary comparison and rule:** top-1 hit rate minus that of "best prior-rated player (decayed
  rating) on the predicted winner"; the model "beats the simple rule" only if the interval lies
  wholly above zero.
- Exploratory: uniform 1/10, best prior-rated player overall, top-3, calibration of P(top-1),
  the share of MVPs from the winning team, the other labels, page-lineup candidates, other tiers,
  by format.

Verdicts on "worth adding as a prediction type" are judgement, not a declared test.

Declared in commit `2175c92` (pushed before any code of this study existed or ran). After the
first run two things were changed: method names in the Bo5 table, and rows whose conditional
logit had fewer than 200 earlier Matches (32% of "S/A other" and 31% of qualifiers, none of the
scored S/A Matches) now rank a team's candidates by decayed rating instead of in arbitrary order.
Neither changed a primary number.

### (b′) MVP re-declared: highest series rating (operator decision, 2026-11-29)

The operator defined KallBet's match MVP as the player with the highest rating over the whole
series, not the HLTV viewer vote. This replaces (b)'s primary. The vote-based (b) stays below as
the earlier analysis. **Not blind:** the first run already reported a "rating / prev"
row (exploratory, tie rule ADR → kills − deaths → id). The rule below was fixed after
seeing that row, so read its result as a confirmation on the same data, not a fresh test.

- **Primary label `rating`:** the highest series rating over all maps of the series (HLTV's
  series total, scope "all"). That is Rating 3.0 for Matches from 2023-10-16 (HLTV recomputed them) and
  Rating 2.0 before 2023-10-08. The two are not on one scale, but every scored S/A Match (from
  2024-07-29) and nearly all of its history are 3.0; the 2.0 pages are the 93 earliest HLTV
  records (2023-08-30 to 2023-10-08) and only feed player history. **Tie rule:** more maps played
  in the series (per-map stat rows), then higher series ADR, then higher kills − deaths, then
  lower HLTV player id. How often the top rating is tied, and how often each step settles it, is
  reported.
- **Secondary label `adr` (date-stable):** the highest series ADR. Ties: more maps played, then
  higher kills − deaths, then higher rating, then lower player id.
- Everything else as declared in (b): candidates are the previous match's five (page lineup as
  fallback). The model is P(MVP on T) × conditional logit, with its "earlier MVP share" feature
  computed for the same label. Baselines are uniform, best prior-rated overall and best
  prior-rated on the predicted winner. Metrics are top-1 and top-3 with 90% Event-bootstrap
  intervals (2000 resamples, seed 33), calibration of P(top-1) and the share of MVPs from the
  winning team. Evaluation is on the scored S/A Matches (all formats); other tiers are reported
  separately. Holdout stays untouched.
- **Primary question:** top-1 hit rate of the model, `rating` label, previous-five candidates.
  **Rule:** the model "beats the simple rule" only if the 90% interval of its top-1 minus "best
  prior-rated player on the predicted winner" lies wholly above zero. The same comparison on `adr`
  is secondary.

## Answers (written after the run)

Data: 11,064 Bo3/Bo5 Matches of the extended table with a valid map score, 10,929 with an
out-of-sample p; 1,774 scored S/A Bo3 and 53 scored S/A Bo5. 7,412 Matches with ten-player HLTV
series stats for the MVP part, 1,756 of them scored S/A with a highlighted player. The `lgbm-ext`
re-run for the other tiers reproduces the phase 4 predictions on the 2087 scored Matches to a mean
|Δp| of 0.005 (same favourite on 98.9%).

**(a) Exact score.** We guess the exact Bo3 score **41.4% [39.5, 43.3]** of the time on scored
S/A Matches, against 25% at random. The naive "favourite 2-0" *is* the best guess: under iid maps
the most likely Bo3 scoreline is always the favourite 2-0 (algebra, declared), and none of the
richer models (bucket frequencies, a multinomial on the map pool, a pick-advantage map model)
picks anything else often enough to matter. Their hit rates are 40.8% to 41.3%, all within noise
of the primary, and "anchor favourite 2-0" gets 42.1% (+0.7 pp [−0.2, +1.6]). So the skill in
the score is all in picking the winner (the favourite won 66.1%). Given the right winner, 2-0
lands 62.6% of the time. The other tiers give 39.7% to 42.5%.

- Declared rule: the iid distribution is not measurably better than the bucket frequencies
  (log-loss −0.0034 [−0.0090, +0.0020]).
- Maps are not independent, but the error runs the other way from the usual worry. Only 41.7% of
  S/A Bo3 went to three maps, while iid predicts 46.5%, and iid over-predicts deciders in every
  strength bucket. Map wins are positively correlated: a team that wins map 1 tends to win the
  series 2-0. A pick advantage exists (the picker won 53.5% of picked maps, δ ≈ +0.14 logit), but
  modelling it adds deciders and makes things slightly worse. The practical effect: iid
  *under-states* P(favourite 2-0). For example, its 45-50% bin hits 57%. If KallBet shows scoreline
  odds, use the bucket frequencies: they are better calibrated on P(2-0), and their overall
  log-loss is within noise of iid.
- Bo5: 53 Matches only. "Favourite 3-0" 34.0% [24.5, 45.3], the iid argmax (mostly 3-1) 24.5%,
  random 16.7%. No conclusion.

**(b) MVP.** The label is HLTV's "Player of the match" box: on 98% of scored S/A pages it is a
user vote, and it matches the top series rating 78% of the time. With previous-match lineups we
guess the MVP **top-1 23.7% [21.8, 25.9]** and **top-3 51.9% [49.4, 54.5]**, against 10% and 30%
at random. The simple rule "best prior-rated player on the predicted winner" gets 22.8% top-1, and
the model's +0.9 pp [−0.5, +2.3] does **not** beat it by the declared rule. 93.7% of MVPs come from
the winning team. As a result the MVP guess mostly rides on the winner pick: top-1 is 32.3% when
the favourite wins and 7.4% when it loses. The model's P(top-1) is well calibrated (its 35%+ bin
hits 47%).

- Date-stable labels are a little easier to guess: highest ADR 28.5% top-1, highest kills −
  deaths 26.0%, highest rating 26.0%.
- Lineup risk: the previous match's five differ from who actually played in 18.0% of Matches
  (10.2% of teams). The MVP was still among the ten candidates 99.0% of the time, so lineups cost
  about 1 pp. The saved page lineup differs in only 0.8%, but those pages were fetched after the
  Match.

**Recommendation.**

- *Exact score:* worth adding only as a **bonus on top of the winner pick** (e.g. +1 Point when
  the winner and the exact score are both right), not as a separate prediction type. The best
  strategy is mechanical ("favourite 2-0" every time), so a standalone score pick adds no skill:
  whoever knows the winner and always says 2-0 does as well as any model here. As a bonus it adds
  real but modest variance: about 2 in 5 Bo3 picks land, and a 2-1 call is a fun contrarian
  gamble that pays about 25% of the time. Skip Bo5 scores until there is more data, or treat them
  the same way.
- *MVP:* **mostly luck with one obvious heuristic** (pick the star of the team you think wins). It
  is fun as a low-stakes side pick, but expect about 1 hit in 4. A "top-3" format (name three
  players, score if the MVP is among them) lands about half the time and feels less random. Live
  use needs the HLTV page after the vote settles (label) and a lineup at pick time; the
  previous-match five are good enough (−1 pp). Neither needs a model: "best-rated player on the
  favourite" is as good as the conditional logit.

<!-- generated by kbml.score_mvp_report: everything below is rewritten -->

## (a) Exact score: results

Bo3/Bo5 Matches of the extended table: 11064; with an invalid map score (forfeit, partial): 0; without an out-of-sample p (too little earlier training): 135. Evaluated:

| Group | Bo3 | Bo5 |
|---|---:|---:|
| S/A scored | 1774 | 53 |
| S/A other | 351 | 6 |
| tier B | 261 | 9 |
| tier C | 6914 | 33 |
| qualifier | 1512 | 16 |

Bucket baseline fell back to iid (fewer than 30 earlier Matches) on 51 Bo3 and 34 Bo5 Matches; the multinomial on 216 (fewer than 200 earlier Bo3). Pick-advantage δ fitted on 13726 earlier picked maps: on the scored Matches δ ranges +0.124 to +0.163 (mean +0.142, logit); over all picked maps the picker won 53.5%.

### BO3, S/A scored (1774 Matches)

| Method | Exact-score hit rate [90%] | Hit rate given the right winner | Log-loss | RPS | Δ log-loss vs bucket [90%] | Δ hit vs primary [90%] |
|---|---|---:|---:|---:|---|---|
| iid from lgbm-ext (primary) = lgbm-ext favourite 2-0 (1774) | 41.4% [39.5, 43.3] | 62.6% | 1.2883 | 0.1948 | -0.0034 [-0.0090, +0.0020] | — |
| empirical bucket frequencies (1774) | 41.3% [39.4, 43.3] | 62.4% | 1.2917 | 0.1957 | — | -0.1 pp [-0.2, +0.0] |
| anchor favourite 2-0 (1774) | 42.1% [40.2, 44.0] | 63.3% | — | 0.3591 | — | +0.7 pp [-0.2, +1.6] |
| uniform (no information) | 25.0% (expected) | 50.0% | 1.3863 | 0.2221 | +0.0946 [+0.0755, +0.1143] | — |
| multinomial (logit p + map pool) (1774) | 41.1% [39.3, 43.1] | 62.6% | 1.2899 | 0.1953 | -0.0018 [-0.0055, +0.0016] | -0.2 pp [-1.0, +0.5] |
| map-level pick advantage (1774) | 40.8% [38.8, 42.7] | 61.6% | 1.2888 | 0.1948 | -0.0029 [-0.0087, +0.0026] | -0.6 pp [-1.0, -0.2] |

**Primary rule (Δ Bo3 scoreline log-loss, iid − bucket): -0.0034 [-0.0090, +0.0020] → no measurable difference.**

Actual favourite-oriented Bo3 scorelines (S/A scored): 2-0 41.4%, 2-1 24.7%, 1-2 17.0%, 0-2 16.9%; mean iid prediction: 2-0 37.8%, 2-1 28.1%, 1-2 18.4%, 0-2 15.7%.

Confusion, empirical bucket frequencies (rows predicted, columns actual):

| Predicted \ actual | 2-0 | 2-1 | 1-2 | 0-2 |
|---|---:|---:|---:|---:|
| 2-0 | 731 | 436 | 295 | 298 |
| 0-2 | 3 | 3 | 6 | 2 |

Confusion, multinomial (logit p + map pool) (rows predicted, columns actual):

| Predicted \ actual | 2-0 | 2-1 | 1-2 | 0-2 |
|---|---:|---:|---:|---:|
| 2-0 | 700 | 420 | 285 | 268 |
| 2-1 | 0 | 0 | 0 | 1 |
| 1-2 | 1 | 0 | 0 | 1 |
| 0-2 | 33 | 19 | 16 | 30 |

Confusion, map-level pick advantage (rows predicted, columns actual):

| Predicted \ actual | 2-0 | 2-1 | 1-2 | 0-2 |
|---|---:|---:|---:|---:|
| 2-0 | 719 | 435 | 297 | 285 |
| 2-1 | 15 | 4 | 4 | 15 |

Calibration of P(predicted scoreline):

| P(predicted) | iid: n, mean P → hit | multinomial: n, mean P → hit | bucket: n, mean P → hit |
|---|---|---|---|
| 0.00–0.30 | 411, 27.5% → 29.2% | 282, 28.5% → 29.4% | 33, 29.6% → 21.2% |
| 0.30–0.35 | 366, 32.5% → 34.2% | 377, 32.4% → 32.4% | 507, 31.8% → 31.8% |
| 0.35–0.40 | 373, 37.4% → 43.4% | 325, 37.4% → 36.9% | 397, 37.4% → 38.0% |
| 0.40–0.45 | 264, 42.3% → 46.6% | 289, 42.3% → 48.8% | 244, 43.1% → 43.4% |
| 0.45–0.50 | 158, 47.3% → 57.0% | 169, 47.1% → 47.9% | 50, 49.3% → 52.0% |
| 0.50–0.60 | 165, 54.2% → 55.8% | 206, 54.4% → 53.9% | 388, 52.2% → 50.5% |
| 0.60–1.00 | 37, 62.4% → 59.5% | 126, 67.8% → 57.1% | 155, 62.8% → 55.5% |

Share of Bo3 going to three maps by favourite strength (checks the iid assumption):

| p_fav bucket | Matches | Mean p_fav | Favourite won | Three maps, observed [90%] | iid predicts | pick model predicts |
|---|---:|---:|---:|---|---:|---:|
| 50-55% | 277 | 52.6% | 49.1% | 43.3% [38.5, 48.4] | 49.9% | 50.2% |
| 55-60% | 299 | 57.4% | 58.9% | 42.8% [38.5, 47.0] | 49.5% | 49.7% |
| 60-65% | 288 | 62.7% | 66.0% | 45.8% [40.2, 51.8] | 48.5% | 48.8% |
| 65-70% | 315 | 67.4% | 68.9% | 42.5% [38.8, 46.9] | 47.2% | 47.4% |
| 70-80% | 412 | 74.3% | 72.8% | 39.3% [35.7, 42.7] | 44.2% | 44.5% |
| 80-100% | 183 | 84.3% | 84.2% | 35.0% [29.3, 40.7] | 37.4% | 37.6% |

All S/A scored Bo3: 41.7% went to three maps; iid predicts 46.5%, the pick model 46.8%.

BO3 by group (exploratory):

| Group | Matches | Favourite won | iid hit [90%] | Bucket hit | Multinomial hit | iid log-loss | Bucket log-loss |
|---|---:|---:|---|---:|---:|---:|---:|
| S/A scored | 1774 | 66.1% | 41.4% [39.5, 43.3] | 41.3% | 41.1% | 1.2883 | 1.2917 |
| S/A other | 351 | 64.4% | 41.3% [37.7, 45.4] | 39.6% | 39.3% | 1.3110 | 1.3494 |
| tier B | 261 | 60.2% | 40.2% [35.2, 44.9] | 40.2% | 39.1% | 1.3142 | 1.3096 |
| tier C | 6914 | 62.9% | 39.7% [38.5, 40.9] | 39.4% | 39.8% | 1.3144 | 1.3088 |
| qualifier | 1512 | 67.1% | 42.5% [39.1, 46.0] | 42.0% | 42.2% | 1.2761 | 1.2744 |

### BO5, S/A scored (53 Matches)

| Method | Exact-score hit rate [90%] | Hit rate given the right winner | Log-loss | RPS | Δ log-loss vs bucket [90%] | Δ hit vs primary [90%] |
|---|---|---:|---:|---:|---|---|
| iid from lgbm-ext (primary): favourite 3-1 if q < 2/3, else 3-0 (53) | 24.5% [15.1, 34.0] | 35.1% | 1.7088 | 0.1921 | -0.0252 [-0.0883, +0.0436] | — |
| empirical bucket frequencies (53) | 28.3% [18.9, 37.7] | 40.5% | 1.7340 | 0.1976 | — | +3.8 pp [-9.4, +17.0] |
| anchor favourite 3-1 (53) | 24.5% [15.1, 34.0] | 33.3% | — | 0.2679 | — | +0.0 pp [-9.4, +9.4] |
| uniform (no information) | 16.7% (expected) | 33.3% | 1.7918 | 0.2188 | +0.0578 [-0.0216, +0.1342] | — |
| lgbm-ext favourite 3-0 (53) | 34.0% [24.5, 45.3] | 48.6% | — | 0.3547 | — | +9.4 pp [-5.7, +24.5] |

Actual Bo5 scorelines (favourite first): 3-0: 18, 3-1: 11, 3-2: 8, 2-3: 3, 1-3: 7, 0-3: 6. Too few Bo5 for any conclusion.

BO5 by group (exploratory):

| Group | Matches | Favourite won | iid hit [90%] | Bucket hit | Multinomial hit | iid log-loss | Bucket log-loss |
|---|---:|---:|---|---:|---:|---:|---:|
| S/A scored | 53 | 69.8% | 24.5% [15.1, 34.0] | 28.3% | — | 1.7088 | 1.7340 |
| S/A other | 6 | 66.7% | 33.3% [0.0, 66.7] | 33.3% | — | 1.8274 | 1.8274 |
| tier B | 9 | 33.3% | 11.1% [0.0, 33.3] | 11.1% | — | 1.8527 | 1.9738 |
| tier C | 33 | 63.6% | 27.3% [15.2, 39.4] | 24.2% | — | 1.6956 | 1.7568 |
| qualifier | 16 | 37.5% | 12.5% [0.0, 25.0] | 6.2% | — | 1.8402 | 1.9525 |

## (b) Match MVP: results

Linked, non-duplicate table Matches with ten-player series stats and an out-of-sample p: 7412 (left out: {'no series p': 130, 'no ten-player series stats': 99}). By group: S/A scored 1757, S/A other 366, tier B 221, tier C 4790, qualifier 278.
With a highlighted player on the page who is among the ten: 7329 ({'top': 5002, 'vote': 2327}: 'vote' = "Player of the match" chosen by HLTV users, 'top' = "Top player in match").

Label agreement on S/A scored: POTM = top series rating in 78.2% of Matches ('vote' pages 77.9% of 1727, 'top' pages 96.6% of 29); POTM = top ADR 59.3%; POTM = top kills − deaths 66.4%.

Lineup risk (all groups): the previous match's five differ from the five who played in 18.0% of Matches (at least one team; 10.2% of teams); the lineup listed on the saved page differs in 0.8% (the page was fetched after the Match, so it mostly shows the five who played). 2.3% of teams had no previous HLTV match and used the page lineup.

### Primary: POTM label, previous-five candidates, S/A scored (1756 Matches, all formats)

| Method | Top-1 [90%] | Top-3 [90%] | Δ top-1 vs best-rated on predicted winner [90%] |
|---|---|---|---|
| model (primary) | 23.7% [21.8, 25.9] | 51.9% [49.4, 54.5] | +0.9 pp [-0.5, +2.3] |
| best prior-rated on predicted winner | 22.8% [21.0, 24.8] | 49.0% [46.8, 51.4] | — |
| best prior-rated overall | 22.7% [21.1, 24.4] | 49.2% [47.3, 51.3] | -0.2 pp [-1.4, +0.9] |
| uniform 1/10 (expected) | 9.9% [9.9, 9.9] | 29.7% [29.6, 29.8] | -12.9 pp [-14.9, -11.1] |

**Primary rule (Δ top-1, model − best prior-rated on predicted winner): +0.9 pp [-0.5, +2.3] → the model does not beat the simple rule measurably.**

MVP on the winning team: 93.7%; MVP among the candidates: 99.0%; top-1 when the favourite won: 32.3%, when it lost: 7.4%; the model's pick is on the favourite in 89.9%.

Calibration of the model's P(top-1 pick):

| P(top-1) | Matches | Mean P | Hit |
|---|---:|---:|---:|
| 0.00–0.15 | 119 | 14.3% | 12.6% |
| 0.15–0.20 | 788 | 17.5% | 17.1% |
| 0.20–0.25 | 384 | 21.9% | 19.5% |
| 0.25–0.30 | 121 | 27.1% | 35.5% |
| 0.30–0.35 | 84 | 32.7% | 32.1% |
| 0.35–1.00 | 260 | 44.7% | 46.9% |

Mean log-loss of P(true MVP) (0 → 1e-6 when the MVP was not a candidate): 2.216 against uniform 2.303.

By format (primary variant):

| Format | Matches | Model top-1 | Best-rated on predicted winner top-1 | Model top-3 |
|---|---:|---:|---:|---:|
| bo1 | 240 | 17.9% | 19.2% | 46.7% |
| bo3 | 1466 | 24.4% | 23.3% | 52.4% |
| bo5 | 50 | 32.0% | 28.0% | 62.0% |

### Label and candidate variants (exploratory)

| Label / candidates | Group | Matches | MVP on winner | Model top-1 [90%] | Best-rated on predicted winner | Best-rated overall | Model top-3 | Δ top-1 vs best-rated on winner [90%] |
|---|---|---:|---:|---|---:|---:|---:|---|
| potm / prev | S/A scored | 1756 | 93.7% | 23.7% [21.8, 25.9] | 22.8% | 22.7% | 51.9% | +0.9 pp [-0.5, +2.3] |
| potm / prev | S/A other | 366 | 92.1% | 22.1% [18.3, 27.0] | 21.9% | 23.5% | 47.0% | +0.3 pp [-2.2, +3.4] |
| potm / prev | tier B | 221 | 87.8% | 22.6% [18.5, 28.9] | 20.4% | 15.8% | 52.0% | +2.3 pp [-1.2, +6.4] |
| potm / prev | tier C | 4709 | 86.9% | 17.8% [16.8, 18.8] | 18.0% | 17.8% | 45.4% | -0.1 pp [-0.9, +0.6] |
| potm / prev | qualifier | 277 | 91.7% | 22.0% [17.8, 26.1] | 20.2% | 19.1% | 52.0% | +1.8 pp [-1.1, +4.5] |
| potm / page | S/A scored | 1756 | 93.7% | 24.0% [22.0, 26.1] | 22.8% | 22.7% | 52.6% | +1.2 pp [-0.1, +2.6] |
| potm / page | S/A other | 366 | 92.1% | 23.0% [18.7, 28.3] | 22.4% | 23.8% | 49.2% | +0.5 pp [-1.9, +3.8] |
| potm / page | tier B | 221 | 87.8% | 21.3% [16.8, 27.6] | 20.8% | 17.2% | 52.5% | +0.5 pp [-2.9, +4.7] |
| potm / page | tier C | 4709 | 86.9% | 18.3% [17.3, 19.3] | 18.3% | 18.2% | 46.3% | +0.0 pp [-0.8, +0.8] |
| potm / page | qualifier | 277 | 91.7% | 22.0% [18.0, 26.0] | 20.6% | 19.5% | 52.3% | +1.4 pp [-1.4, +4.2] |
| rating / prev | S/A scored | 1757 | 88.3% | 26.0% [24.3, 27.8] | 24.8% | 24.9% | 52.9% | +1.2 pp [+0.1, +2.2] |
| rating / prev | S/A other | 366 | 88.3% | 21.6% [18.4, 24.5] | 23.0% | 24.0% | 50.0% | -1.4 pp [-3.2, +1.1] |
| rating / prev | tier B | 221 | 85.1% | 21.7% [17.2, 28.5] | 20.4% | 15.8% | 52.9% | +1.4 pp [-1.4, +5.0] |
| rating / prev | tier C | 4790 | 86.8% | 18.3% [17.3, 19.2] | 17.9% | 17.9% | 45.3% | +0.4 pp [-0.3, +1.2] |
| rating / prev | qualifier | 278 | 86.7% | 20.1% [16.2, 24.2] | 21.6% | 20.1% | 48.6% | -1.4 pp [-3.5, +0.8] |
| adr / prev | S/A scored | 1757 | 80.9% | 28.5% [26.7, 30.3] | 24.4% | 24.5% | 58.8% | +4.1 pp [+2.5, +5.7] |
| adr / prev | S/A other | 366 | 82.0% | 26.0% [23.2, 29.1] | 24.9% | 25.1% | 54.1% | +1.1 pp [-1.6, +4.8] |
| adr / prev | tier B | 221 | 80.1% | 27.6% [23.4, 32.8] | 19.9% | 18.1% | 56.1% | +7.7 pp [+5.1, +10.0] |
| adr / prev | tier C | 4790 | 78.7% | 23.5% [22.3, 24.6] | 19.2% | 19.4% | 52.4% | +4.2 pp [+3.1, +5.3] |
| adr / prev | qualifier | 278 | 80.6% | 24.5% [20.6, 28.1] | 24.5% | 22.3% | 56.5% | +0.0 pp [-2.9, +2.8] |
| kd / prev | S/A scored | 1757 | 88.1% | 26.0% [23.8, 28.4] | 24.0% | 23.1% | 58.9% | +2.0 pp [+0.5, +3.6] |
| kd / prev | S/A other | 366 | 87.7% | 22.4% [17.8, 26.6] | 20.5% | 21.3% | 52.7% | +1.9 pp [+0.0, +3.9] |
| kd / prev | tier B | 221 | 85.5% | 25.8% [21.3, 30.5] | 19.5% | 15.8% | 53.4% | +6.3 pp [+0.7, +12.1] |
| kd / prev | tier C | 4790 | 85.8% | 23.4% [22.4, 24.4] | 20.1% | 19.2% | 52.3% | +3.4 pp [+2.2, +4.6] |
| kd / prev | qualifier | 278 | 84.2% | 24.8% [20.8, 29.1] | 21.9% | 18.7% | 54.3% | +2.9 pp [-0.7, +7.0] |

Rows where the conditional logit had fewer than 200 earlier labelled Matches (early Events) rank a team's candidates by decayed rating instead (softmax of 10 × rating): S/A other 32.0%, S/A scored 0.0%, qualifier 31.4%, tier B 0.0%, tier C 0.0%.

