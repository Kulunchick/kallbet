# Research findings

What the prediction research of November 2026 found, how it was measured, and what of it runs in
KallBet. KallBet is a free game among friends: a correct Prediction earns a Point, nobody bets
money. Every number below is on public data, point in time, with the protocol at the end of this
page. The research code (Python, `kbml`) stays on its branches; each topic page names the branch
and commit.

## Conclusions

1. **About 65.8% of winners is the ceiling.** The anchor (0.8 de-vigged market + 0.2 Valve rating,
   in logit) picks 65.8% of the 2087 scored tier S/A Matches. No learned model, feature group or
   add-on picks measurably more: Hansen SPA over 117 configurations, best +0.6 pp, p = 0.82
   ([learned-models.md](learned-models.md), [signals.md](signals.md)). The Signal Lab's 35
   Candidate Signals agree: none has an accuracy interval wholly above zero
   ([signal-lab/README.md](signal-lab/README.md)). The interval width (about 2 pp) is set by the
   number of evaluated Matches, so only time can narrow it.
2. **The gain is calibration.** The anchor is over-confident: +12.4 pp [+9.7, +15.0] on average,
   log-loss 0.794 (worse than a coin flip's 0.693); its 95-100% favourites win 76%. `lgbm-ext`
   (LightGBM on `p3_all`, trained on the extended archive) has log-loss 0.620 (−0.175
   [−0.239, −0.114]) and is over-confident by only +0.6 pp [−1.4, +2.9] (ECE 1.3 pp). For Pick'em it
   cuts the Brier score of "five or more correct" from 0.465 to 0.282 (−0.183 [−0.329, −0.037]),
   but reaches five on 14 of 28 Stages against 11, not measurably more
   ([forecaster.md](forecaster.md)).
3. **The one practical win is Catch-up by dynamic programming.** With calibrated probabilities a
   Bellman DP that flips a pick only when that raises the chance of finishing first wins 12-member
   Leagues 0.474 of the time against 0.290 for the plain bot: **+0.184 [+0.129, +0.239]** against
   simulated favourite followers, about **+0.08** (+0.075 to +0.086, intervals above zero) against
   opponents fitted on one real League's picks. With the anchor's probabilities it gains nothing
   ([catch-up.md](catch-up.md)).
4. **What failed** (no measurable gain, or worse): two-stage market fusion, de-vig method
   (power, Shin), liquidity and line movement, the Bo3 veto simulation with empirical-Bayes map
   strength (−1.7 pp blended), OpenSkill (−0.002 log-loss, did not survive SPA), travel (harmful
   in logreg), rolling Rating 3.0 player history ([signals.md](signals.md)); correlated
   tournament form, ensembles and regularised strategies in the Swiss simulator
   ([swiss.md](swiss.md)); demo round statistics, which made `lgbm-ext` worse by 0.020 nats
   ([demos.md](demos.md)); our veto simulators against a plain team-frequency rule
   ([veto.md](veto.md)); the fixed 40-60% catch-up window once probabilities are calibrated; MLPs
   and LightGBM on the tier S slice (−2 pp); in the Signal Lab, recent form, head-to-head, rest,
   stand-ins, player form, region and travel, and two roster signals that were slightly harmful.
5. **New prediction types:** an exact Bo3 score is guessed 41.4% of the time, all of it from the
   winner pick ("favourite 2-0" is the best guess); the Match MVP (highest series rating) 26.0% top-1
   ([score-mvp.md](score-mvp.md)). Neither is built.

## What is in production, and why

This release adds the following to the sidecar. All of it is opt-in per bot: the default profile
(the anchor's picks) does not change until the Holdout is scored and the operator selects the
forecaster.

| Piece | Why | Where |
|---|---|---|
| `Forecaster` policy: `lgbm-ext`, `logreg-ext` or `ensemble`, Rust inference with parity to Python (1e-6) | the honest probability for the Rationale and the inputs below; same picks as the anchor | `sidecar/src/forecaster*`, #65, #72 |
| Rust features with parity to `kbml` | no Python in the live path | `sidecar/src/forecaster_features/`, #70 |
| Feature store and collectors (PandaScore, HLTV match pages and weekly ranking, Valve, market) | every input collected on the server, point in time | `sidecar/src/adapters/feature_store/`, #69 |
| Shared guarded HLTV client with the Stop Rule | collect from the server without risking a ban | `hltv-client/`, `sidecar/src/adapters/hltv/`, #68 |
| Weekly retrain job (Python, the only Python in production) with a gate against the anchor | the model follows new results | `sidecar/scripts/retrain/`, `deploy/sidecar/`, #71 |
| DP Catch-up, only with a calibrated probability | the measured League gain | `sidecar/src/catchup.rs`, #73 |
| Pick'em with the forecaster (200,000 simulations, strategy B) | calibrated P(≥5) | `sidecar/src/adapters/pickem/forecast.rs`, #74 |
| Monitoring page for the operator (live calibration per model version, collector health) | see drift and stops | `/admin/monitoring`, #75 |
| "Where to pick" for the operator: `kallbet-ai forecast` and `scripts/kallbet-picks.ps1` (upcoming Matches with the forecaster's pick and %, coin-flip flag, likeliest exact score, MVP top 3) | the findings above as a tool: calibrated %, take the underdog of a coin flip only when behind ([catch-up.md](catch-up.md)), "favourite 2-0" and best-rated-player-on-the-winner ([score-mvp.md](score-mvp.md)) | `sidecar/src/adapters/picks/`, [`docs/sidecar.md`, section 6](../sidecar.md#6-where-to-pick-operator-tool) |
| Signal Lab (`kallbet-ai lab`) and the `Promoted` policy | the protocol that decides what may go live; only `rating_calibration` and `learned_weights` compute live | spec #33, [signal-lab/README.md](signal-lab/README.md) |

## Protocol

- **Point in time.** Every datum a prediction reads was observed strictly before the Match's cutoff
  (live: the Hard Lock, T−15 min). In code, `AsOf::new` refuses anything else and a leak aborts a
  run with `TemporalLeakError`; post-match fields (a Match's own veto, stats, MVP box) are never
  inputs. HLTV's VRS badge on match pages was found not point in time and is not used
  ([signal-lab/criteria-research.md](signal-lab/criteria-research.md#c1-leakage-audit-ticket-57)).
- **Walk-forward by Event.** A model for Event E is fitted only on Events that ended before E began;
  hyperparameters by an inner walk-forward on training Events. Qualifiers and RMRs are history and
  training rows, never scored.
- **Event bootstrap.** Differences are paired on the same Matches; 90% intervals resample whole
  Events (2000 resamples, seed 33). Pick'em studies resample Stages; Catch-up uses Hoeffding bounds
  over 2000 paired trials.
- **A declared primary.** Each study committed its primary configuration and decision rule before
  any evaluation; the topic pages give the commit. Everything else is exploratory and labelled so.
- **Multiple testing.** Hansen's SPA test over all configurations of phases 2 to 5b.
- **Holdout.** PGL Major Singapore 2026 Stage 2 onward, and everything completed after 2026-11-25
  23:46:46 UTC (spec #33's publication). No fit, selection or study reads it; the Signal Lab's frozen
  combination is evaluated on it once.

## Data sources

The archives and their collectors are described in [archive.md](archive.md).

| Source | What | Range |
|---|---|---|
| PandaScore | finished Matches, Stages, tiers | tier S/A 2024-07-29 to 2026-11-15 scored; training rows S/A from 2023-09, tier B and C 2024-08 to 2026-11-25 |
| Valve (GitHub) | dated global standings | 48 snapshots in the research archive |
| Liquipedia | daily roster revisions, post-Match maps, Pick'em opening revisions | 577 roster revisions; maps for 1974 paired Matches; openings for 6 Majors in the saved archive only |
| HLTV | match pages (vetoes, maps, player stats, lineups), weekly ranking | 11,214 pages, Matches 2023-08-30 to 2026-11-15; ranking 2023-09-25 to 2026-11-23 |
| HLTV demos | round-level demo statistics | 423 tier S/A Matches, 2025-11-03 to 2026-11-15 |
| Markets | Pinnacle (OddsPapi), Polymarket, Kalshi price histories | 777 scored Matches with a pre-cutoff line, 21 Events of 2026 |
| KallBet | one League's Stage 1 picks, read-only copy of a backup (2026-11-27), operator-approved | 271 picks; nothing per member is kept or reported |

## Open items

- **Holdout scoring after 2026-12-01.** Once Singapore's later Stages are collected: one run of the
  Signal Lab on an archive that holds them evaluates the frozen combination, and the forecasters'
  live results are read on the monitoring page. Only then may the operator select the forecaster
  as a default.
- **LLM track: prospective.** The lab's LLM track has no recorded answers; it can only be judged on
  Matches played after the providers' training data, under a Run Budget.
- **GRID Open Access:** waiting for GRID's reply. It covers only GRID-partnered events (no Majors,
  ESL or BLAST), so it cannot extend the tier S/A archive
  ([signal-lab/map-veto-player-research.md](signal-lab/map-veto-player-research.md)).
- **Re-tests, pre-registered, when more priced Events exist:** OpenSkill as an add-on and market
  fusion with one chain-market logit (`fund_market`).
- **HLTV Cloudflare:** on 2026-11-29 the HLTV demo CDN served Cloudflare challenges to the
  workstation and to the server's IP. Before enabling `SIDECAR_HLTV_ENABLED` on the server, check
  `/matches` with one careful request; the Stop Rule halts everything at the first challenge.

## Related work: what the literature says and untested ideas

[literature.md](literature.md) (in Russian, compiled 2026-12-01 from public sources) reviews 30
published works on pre-match prediction in pro Counter-Strike and related esports, sports and
prediction markets. In short: honest chronological pre-match results on public data lie at 57-64%
(the strongest reproducible benchmark, Glicko-2 on all CS tiers, 64.2%), so our 65.8% on tier S/A
is at the top of what is published, and no work shows a public-data model beating a sharp closing
line. It ranks ideas we have not tested by expected value per effort: recalibrating the anchor with
one or two parameters per segment, segments where the market is biased, Glicko-2 or a dynamic
Bradley-Terry rating in place of VRS, margin-of-victory updates, roster changes as rating
uncertainty, a hierarchical map model, a lean model instead of 76 features, and market
microstructure. None is tested here; each would need its own declared primary.

## Pages

| Topic | Page | Branch, commit |
|---|---|---|
| Signal Lab on the research archive (spec #33) | [signal-lab/README.md](signal-lab/README.md), [criteria](signal-lab/criteria-research.md), [data sources](signal-lab/map-veto-player-research.md), [Bo1 pool depth](signal-lab/bo1-pool-depth.md) | this repository |
| Learned models, phases 1 to 3 | [learned-models.md](learned-models.md) | `ml-core` `5ccc773` |
| Calibrated forecaster, phase 4 | [forecaster.md](forecaster.md) | `ml-forecaster` `48ee8e2` |
| Swiss Pick'em replay | [pickem.md](pickem.md) | `ml-forecaster` `48ee8e2` |
| Catch-up DP | [catch-up.md](catch-up.md) | `ml-catchup` `38f1be4` |
| Swiss simulator, phase 5 | [swiss.md](swiss.md) | `ml-swiss` `6ef98d1` |
| Add-on signals, phases 5 and 5b | [signals.md](signals.md) | `ml-signals` `28443db` |
| Veto prediction (W6) | [veto.md](veto.md) | `ml-veto` `98ef61d` |
| HLTV Rating 3.0 audit, link recovery, demo pilot (W5) | [hltv-data.md](hltv-data.md) | `ml-data2` `56e035e` |
| Demo features (W5b) | [demos.md](demos.md) | `ml-demos` `1f3569b` |
| Exact score and MVP | [score-mvp.md](score-mvp.md) | `ml-score-mvp` `68bce43` |
| Archives and collectors | [archive.md](archive.md) | `spec-67-live-forecaster` `b1021ca` |
| Literature review (Russian) | [literature.md](literature.md) | public sources |

Branches are `origin/Kulunchick/<name>`.
