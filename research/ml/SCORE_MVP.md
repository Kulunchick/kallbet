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
