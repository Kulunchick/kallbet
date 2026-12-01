# Catch-up in Leagues: the Bellman DP

**Question.** A bot in a League wants to finish first, not to maximise Points. The Signal Lab's
fixed rule (take the underdog of a 50-60% favourite whenever trailing) stopped helping once the
probabilities were calibrated ([forecaster.md](forecaster.md)). Does a policy that decides each
flip by backward induction on the chance of finishing first do better?

**Code.** `kbml/catchup.py` (port of the lab's `leagues.rs`, reproducing its 24 numbers),
`kbml/catchup_dp.py`, `kbml/catchup_report.py`, `kbml/league_report.py` under `research/ml/` on
`origin/Kulunchick/ml-catchup` (`38f1be4`), write-up `research/ml/CATCHUP.md` there. The live port
(#73) is `sidecar/src/catchup.rs`, opt-in per bot (`catch_up` in the sidecar config), only for a
bot whose policy gives a calibrated probability (`Forecaster` or `Promoted`); it refuses the raw
anchor unless `allow_raw_anchor`.

## What a live bot can know

The published Leaderboard (equal Points share first place), the League's size, the Matches left
(from the Match list and the format: 33 per 16-team Swiss Stage, 7 per 8-team bracket). It does not
see anyone's pick of a Match before its Hard Lock (ADR-0003), so the policy uses only the
standings.

## Method

State before a Match: r = Matches whose result is not yet published, d = the bot's Points minus the
leader's (±10), the numbers of opponents tied for the lead and one behind. V_r = P(finish with at
least the leader's Points); V_0 = [d ≥ 0]; each V_r is the expectation over the next Match's type
of the better of the two picks. Opponents take the consensus side (anchor or market favourite) and
reverse it with a noise probability. Match types are drawn from the walk-forward distribution of
P(consensus side wins) on Events that ended before. At a real Match the bot takes the underdog only
if that has strictly higher value.

## Data

The 57 in-scope Events of the research archive, 2000 paired trials (both bots face identical
opponents), seed 33. Probabilities: `lgbm-ext` walk-forward on the 2087 scored Matches.

## Primary (declared in `b89ff83`, 2026-11-28)

DP with `lgbm-ext` probabilities against the plain `lgbm-ext` bot (always its favourite), 12
members, opponents favourite followers with 10% noise. Rule: the 90% Hoeffding interval of the
paired difference in P(first) lies wholly above zero.

## Results

**Primary: yes.** P(first) 0.474 against 0.290: **+0.184 [+0.129, +0.239]** (Event-clustered
bootstrap +0.184 [+0.122, +0.244]).

| Opponents | Members | plain P(1st) | 40-60 window | re-tuned window | DP |
|---|---:|---:|---|---|---|
| favourite, 10% noise | 4 | 0.568 | +0.004 [−0.051, +0.058] | +0.008 [−0.047, +0.063] | **+0.135 [+0.080, +0.190]** |
| favourite, 10% noise | 12 | 0.290 | +0.006 [−0.048, +0.061] | +0.025 [−0.030, +0.080] | **+0.184 [+0.129, +0.239]** |
| favourite, 25% noise | 4 | 0.699 | −0.011 [−0.066, +0.043] | −0.005 [−0.060, +0.050] | +0.034 [−0.021, +0.089] |
| favourite, 25% noise | 12 | 0.418 | −0.035 [−0.090, +0.019] | −0.019 [−0.074, +0.036] | +0.049 [−0.006, +0.103] |
| market follower | 4 or 12 | 0.875 | +0.041 [−0.014, +0.096] | +0.048 [−0.007, +0.103] | **+0.105 [+0.050, +0.160]** |

All with `lgbm-ext` probabilities; Δ against plain, 90% Hoeffding over the trials (Monte Carlo
only, conditional on these Events and opponent models).

- **It needs honest probabilities.** With the over-confident anchor the DP is no better than the
  40-60 rule (and −0.021 against market followers).
- **It pays in mean place, as it should** (+0.43 places in 12-member Leagues, 10% noise).
- **Robust to the wrong noise.** A DP built for 25% noise playing 10% followers still gains +0.147
  [+0.092, +0.202]; built for 10% playing 25%, +0.060 [+0.006, +0.115].
- **Few flips:** 0.8 to 5.5 picks per Event.

### Against opponents fitted on a real League (exploratory)

With the operator's approval, one real League's Stage 1 picks were read from a read-only copy of
the production backup (2026-11-27): one League, one Event, 271 human picks on 33 Matches. No names,
Telegram ids or per-member rows left the database, and none are reported here. A pick model was
fitted to those picks: P(member picks the anchor favourite) = σ(α + β·logit p_fav + member lean +
per-Match swing).

- Humans took the anchor favourite on 70% [64%, 76%] of picks, not the 90% a 10%-noise follower
  assumes; close Matches split almost evenly; two members agreed on 63% of Matches, and no herding
  on the leader was seen. β = 1.28 [0.69, 2.22]; the member lean and the per-Match swing are both
  compatible with zero. One League over one Stage is a sketch, not a population estimate.
- Against opponents drawn from that model on the 57 archived Events, the DP still gains, about
  half as much: **+0.086 [+0.031, +0.141]** (10 members) and **+0.075 [+0.020, +0.130]** (12
  members); with parameter uncertainty +0.069 and +0.087, all above zero. The DP built for 10% noise
  does as well (+0.086 to +0.102), so the live default of 10% noise stands.
- Replaying that League itself (n = 1) says little: the DP flipped three close Matches late in the
  Stage and lost all three, in a Stage where `lgbm-ext`'s favourite won only 48%.

## Verdict

**The DP is the one measured way for a bot to win more Leagues: +0.18 P(first) against simulated
favourite followers, about +0.08 against opponents fitted on real members.** It works only with
calibrated probabilities, so it ships with the forecaster, opt-in per bot.
