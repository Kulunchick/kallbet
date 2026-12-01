# PGL Major Singapore 2026 Stage 3 — Pick'em forecast (live use)

**Made 2026-12-01T17:26:10.100178Z** (machine clock, UTC) at git `68bce43373d3628b24483759d76ab0684e974342`, before Stage 3 begins (2026-12-02T04:00:00Z, PandaScore tournament 22475; every Stage 3 Match `not_started`). Live use for the League's Stage 3 Pick'em, **not part of the Holdout evaluation** and not pre-registered.

Reproduce: `uv run --no-default-groups --group gpu python -m kbml.pickem_stage3 --runs 5000000` from `research/ml/` (GPU environment, see README). The model refit uses the machine clock as its cutoff, so a rerun after new results would differ only if new rows enter the archives.

## Recommended slip

**lgbm-ext strategy B** (the research primary: 14/28 historical stages reached five vs anchor B 11/28; FORECASTER.md, the intervals overlap):

- **3–0**: MOUZ, FURIA
- **0–3**: NIP, 100 Thieves
- **advance**: Vitality, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports

P(≥5) = **34.5%**, P(≥6) = 14.7%, expected correct 3.95 under lgbm-ext (in-sample on its 5,000,000 simulated Stages); under the anchor P(≥5) = 79.7%.

### Robustness of each pick

Probability the pick comes true under each set (advance scores only on 3–1 / 3–2), how many of the six slips below make the same pick, and the closest swap under lgbm-ext: exchanging this team's role with another team's (an unpicked team, or one picked in another role) that loses the least expected correct. *Coin-flip* = that swap costs under 0.03 expected correct, or the pick is in at most 3 of the 6 slips.

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor | Same pick in slips | Closest swap (lgbm-ext) | Cost | Flag |
|---|---|---:|---:|---:|---:|---:|---|---:|---|
| 3–0 | FURIA | 30.7% | 30.0% | 30.4% | 40.2% | 4/6 | Vitality (advance) | 0.025 | coin-flip |
| 3–0 | MOUZ | 30.0% | 29.2% | 29.6% | 60.5% | 4/6 | Vitality (advance) | 0.016 | coin-flip |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% | 6/6 | Astralis (unpicked) | 0.051 | — |
| 0–3 | NIP | 23.7% | 21.7% | 22.7% | 32.1% | 5/6 | Astralis (unpicked) | 0.005 | coin-flip |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% | 6/6 | MOUZ (3–0) | 0.051 | — |
| advance | Vitality | 50.2% | 50.1% | 50.1% | 49.5% | 2/6 | MOUZ (3–0) | 0.016 | coin-flip |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% | 6/6 | Natus Vincere (unpicked) | 0.112 | — |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% | 6/6 | Natus Vincere (unpicked) | 0.081 | — |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% | 6/6 | Natus Vincere (unpicked) | 0.059 | — |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% | 6/6 | Natus Vincere (unpicked) | 0.035 | — |

### Reading (hand-written after the run)

- **Submit lgbm-ext B.** Its own strategy A is the same slip, and it is the best or near-best slip under every set: 34.5% P(≥5) under lgbm-ext, 31.5% under the ensemble (ensemble B 31.8%), 28.3% under logreg-ext. Under each of the three model sets the six slips' P(≥5) span at most 2.8 points (1.3 under lgbm-ext), so the choice among them matters little; the anchor's 80% is the Valve rating's overconfidence (it gives the invited teams 90–99% to advance), not a forecast to trust.
- **Firm in every slip (6/6):** 100 Thieves 0–3; Spirit, Team Falcons, Aurora Gaming, BetBoom Team, FUT Esports advance.
- **Coin-flips:** the 3–0 pair among MOUZ, FURIA and Vitality (the models give the three 28–31% each; ensemble picks Vitality + FURIA, anchor MOUZ + Vitality) and, with it, which of the three takes the advance slot; NIP vs Astralis (or Legacy under the ensemble A) for the second 0–3 (23.7% vs 23.2% under lgbm-ext, a 0.005 expected-correct swap).
- FUT Esports is the weakest advance pick (41% under the ext models); Natus Vincere is the nearest unpicked alternative, a 0.035 swap under lgbm-ext but slightly ahead under logreg-ext (the models make it a 65% round-1 favourite over Legacy; the anchor has it at 35%).

## Slips

| Set | Strategy | 3–0 | 0–3 | Advance (3–1 / 3–2) |
|---|---|---|---|---|
| **lgbm-ext** | B | MOUZ, FURIA | NIP, 100 Thieves | Vitality, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports |
| lgbm-ext | A | MOUZ, FURIA | NIP, 100 Thieves | Vitality, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports |
| ensemble | B | Vitality, FURIA | NIP, 100 Thieves | MOUZ, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports |
| ensemble | A | Vitality, FURIA | Legacy, 100 Thieves | MOUZ, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports |
| Anchor | B | MOUZ, Vitality | NIP, 100 Thieves | FURIA, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports |
| Anchor | A | MOUZ, Vitality | NIP, 100 Thieves | FURIA, Aurora Gaming, Spirit, BetBoom Team, Team Falcons, FUT Esports |

Each slip judged under each probability set (expected correct / P(≥5) / P(≥6); 5,000,000 runs each; a slip's own set is in-sample):

| Slip | under lgbm-ext | under logreg-ext | under ensemble | under Anchor |
|---|---:|---:|---:|---:|
| lgbm-ext B | 3.95 / 34.5% / 14.7% | 3.71 / 28.3% / 10.9% | 3.84 / 31.5% / 12.8% | 5.67 / 79.7% / 55.7% |
| lgbm-ext A | 3.95 / 34.5% / 14.7% | 3.71 / 28.3% / 10.9% | 3.84 / 31.5% / 12.8% | 5.67 / 79.7% / 55.7% |
| ensemble B | 3.94 / 34.4% / 14.2% | 3.73 / 29.0% / 11.0% | 3.84 / 31.8% / 12.6% | 5.43 / 75.7% / 49.4% |
| ensemble A | 3.90 / 33.2% / 13.2% | 3.79 / 30.1% / 11.3% | 3.85 / 31.8% / 12.3% | 5.15 / 70.2% / 40.6% |
| Anchor B | 3.93 / 33.2% / 13.8% | 3.70 / 27.3% / 10.3% | 3.82 / 30.3% / 12.0% | 5.82 / 80.6% / 58.2% |
| Anchor A | 3.93 / 33.2% / 13.8% | 3.70 / 27.3% / 10.3% | 3.82 / 30.3% / 12.0% | 5.82 / 80.6% / 58.2% |

### Per-pick probabilities of every slip

Probability each pick comes true under each set.

**lgbm-ext B**

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 3–0 | MOUZ | 30.0% | 29.2% | 29.6% | 60.5% |
| 3–0 | FURIA | 30.7% | 30.0% | 30.4% | 40.2% |
| 0–3 | NIP | 23.7% | 21.7% | 22.7% | 32.1% |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% |
| advance | Vitality | 50.2% | 50.1% | 50.1% | 49.5% |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% |

**lgbm-ext A**

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 3–0 | MOUZ | 30.0% | 29.2% | 29.6% | 60.5% |
| 3–0 | FURIA | 30.7% | 30.0% | 30.4% | 40.2% |
| 0–3 | NIP | 23.7% | 21.7% | 22.7% | 32.1% |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% |
| advance | Vitality | 50.2% | 50.1% | 50.1% | 49.5% |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% |

**ensemble B**

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 3–0 | Vitality | 27.9% | 28.2% | 28.1% | 48.4% |
| 3–0 | FURIA | 30.7% | 30.0% | 30.4% | 40.2% |
| 0–3 | NIP | 23.7% | 21.7% | 22.7% | 32.1% |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% |
| advance | MOUZ | 50.7% | 52.8% | 51.7% | 38.5% |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% |

**ensemble A**

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 3–0 | Vitality | 27.9% | 28.2% | 28.1% | 48.4% |
| 3–0 | FURIA | 30.7% | 30.0% | 30.4% | 40.2% |
| 0–3 | Legacy | 20.6% | 27.2% | 23.9% | 4.0% |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% |
| advance | MOUZ | 50.7% | 52.8% | 51.7% | 38.5% |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% |

**Anchor B**

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 3–0 | MOUZ | 30.0% | 29.2% | 29.6% | 60.5% |
| 3–0 | Vitality | 27.9% | 28.2% | 28.1% | 48.4% |
| 0–3 | NIP | 23.7% | 21.7% | 22.7% | 32.1% |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% |
| advance | FURIA | 50.5% | 50.4% | 50.4% | 57.1% |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% |

**Anchor A**

| Pick | Team | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 3–0 | MOUZ | 30.0% | 29.2% | 29.6% | 60.5% |
| 3–0 | Vitality | 27.9% | 28.2% | 28.1% | 48.4% |
| 0–3 | NIP | 23.7% | 21.7% | 22.7% | 32.1% |
| 0–3 | 100 Thieves | 28.3% | 23.9% | 26.1% | 50.8% |
| advance | FURIA | 50.5% | 50.4% | 50.4% | 57.1% |
| advance | Aurora Gaming | 46.0% | 37.7% | 42.1% | 71.0% |
| advance | Spirit | 51.9% | 50.3% | 51.1% | 73.4% |
| advance | BetBoom Team | 43.8% | 40.8% | 42.3% | 71.2% |
| advance | Team Falcons | 49.1% | 46.4% | 47.8% | 67.8% |
| advance | FUT Esports | 41.4% | 41.4% | 41.4% | 50.0% |

## Team probabilities

P(3–0), P(0–3) and P(advance) = P(3–0, 3–1 or 3–2) per set, from 5,000,000 simulated Stages each. Seed = Liquipedia initial seed.

| Seed | Team | lgbm-ext 3–0 | lgbm-ext 0–3 | lgbm-ext adv | logreg-ext 3–0 | logreg-ext 0–3 | logreg-ext adv | ensemble 3–0 | ensemble 0–3 | ensemble adv | Anchor 3–0 | Anchor 0–3 | Anchor adv |
|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 3 | FURIA | 30.7% | 2.5% | 81.1% | 30.0% | 2.5% | 80.3% | 30.4% | 2.5% | 80.8% | 40.2% | 0.0% | 97.3% |
| 1 | MOUZ | 30.0% | 2.8% | 80.6% | 29.2% | 2.5% | 82.0% | 29.6% | 2.7% | 81.3% | 60.5% | 0.0% | 99.0% |
| 2 | Vitality | 27.9% | 2.9% | 78.1% | 28.2% | 2.9% | 78.3% | 28.1% | 2.9% | 78.2% | 48.4% | 0.0% | 97.9% |
| 5 | Spirit | 26.1% | 2.8% | 78.0% | 25.0% | 3.3% | 75.4% | 25.7% | 3.0% | 76.7% | 16.6% | 0.1% | 90.0% |
| 7 | Team Falcons | 15.9% | 4.4% | 65.1% | 15.7% | 5.8% | 62.1% | 15.9% | 5.1% | 63.7% | 4.8% | 0.5% | 72.6% |
| 4 | Aurora Gaming | 16.1% | 5.3% | 62.2% | 10.8% | 9.4% | 48.5% | 13.4% | 7.2% | 55.4% | 21.5% | 0.1% | 92.6% |
| 6 | BetBoom Team | 10.4% | 7.7% | 54.3% | 10.0% | 9.5% | 50.8% | 10.3% | 8.6% | 52.6% | 6.2% | 0.5% | 77.4% |
| 9 | FUT Esports | 6.6% | 11.6% | 48.0% | 8.2% | 11.8% | 49.6% | 7.4% | 11.8% | 48.8% | 0.5% | 4.8% | 50.5% |
| 16 | Natus Vincere | 8.8% | 10.2% | 46.7% | 11.6% | 7.8% | 55.1% | 10.1% | 9.0% | 50.9% | 0.1% | 28.0% | 11.1% |
| 14 | Nemiga | 6.0% | 14.1% | 40.5% | 8.6% | 11.6% | 48.2% | 7.2% | 12.8% | 44.3% | 0.2% | 12.7% | 26.3% |
| 10 | G2 | 4.5% | 17.5% | 35.2% | 4.4% | 19.9% | 32.4% | 4.5% | 18.7% | 33.8% | 0.1% | 15.7% | 17.7% |
| 13 | Astralis | 3.5% | 23.2% | 28.0% | 3.8% | 21.7% | 30.2% | 3.7% | 22.5% | 29.1% | 0.0% | 29.5% | 9.1% |
| 8 | Legacy | 3.7% | 20.6% | 27.6% | 2.5% | 27.2% | 20.0% | 3.0% | 23.9% | 23.6% | 0.7% | 4.0% | 34.0% |
| 12 | 1WIN | 3.4% | 22.5% | 26.3% | 4.6% | 18.7% | 30.7% | 4.0% | 20.6% | 28.4% | 0.1% | 21.2% | 13.9% |
| 11 | NIP | 3.4% | 23.7% | 26.2% | 3.9% | 21.7% | 29.6% | 3.6% | 22.7% | 27.9% | 0.0% | 32.1% | 7.8% |
| 15 | 100 Thieves | 2.9% | 28.3% | 22.2% | 3.5% | 23.9% | 26.8% | 3.2% | 26.1% | 24.4% | 0.0% | 50.8% | 2.9% |

## Round 1 (all BO3)

| Time (UTC) | Match | lgbm-ext | logreg-ext | ensemble | Anchor |
|---|---|---:|---:|---:|---:|
| 12-02 04:00 | 6. BetBoom Team vs 14. Nemiga | 54% | 51% | 53% | 76% |
| 12-02 04:00 | 7. Team Falcons vs 15. 100 Thieves | 69% | 64% | 67% | 90% |
| 12-02 06:30 | 1. MOUZ vs 9. FUT Esports | 69% | 66% | 67% | 89% |
| 12-02 06:30 | 5. Spirit vs 13. Astralis | 71% | 70% | 71% | 91% |
| 12-02 09:00 | 2. Vitality vs 10. G2 | 70% | 71% | 71% | 94% |
| 12-02 09:00 | 8. Legacy vs 16. Natus Vincere | 35% | 32% | 34% | 65% |
| 12-02 11:30 | 3. FURIA vs 11. NIP | 72% | 72% | 72% | 96% |
| 12-02 11:30 | 4. Aurora Gaming vs 12. 1WIN | 67% | 58% | 63% | 91% |

## Pairwise probabilities (BO3)

P(row team beats column team) in BO3, lgbm-ext / anchor. BO1 and all sets are in `forecasts/data/stage3-pairwise-*.json.gz`.

| | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 | 15 | 16 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1. MOUZ | — | 54/58 | 51/60 | 66/70 | 57/73 | 68/82 | 65/84 | 72/93 | 69/89 | 70/96 | 72/97 | 72/96 | 72/97 | 70/94 | 73/98 | 68/97 |
| 2. Vitality | 46/42 | — | 47/52 | 60/63 | 51/66 | 65/76 | 61/79 | 71/91 | 65/85 | 70/94 | 71/96 | 72/95 | 70/96 | 69/92 | 73/98 | 66/95 |
| 3. FURIA | 49/40 | 53/48 | — | 64/61 | 54/64 | 68/74 | 66/78 | 73/90 | 68/84 | 72/93 | 72/96 | 73/94 | 71/95 | 72/91 | 73/97 | 67/95 |
| 4. Aurora Gaming | 34/30 | 40/37 | 36/39 | — | 38/54 | 54/65 | 47/69 | 68/85 | 55/77 | 61/89 | 65/93 | 67/91 | 63/93 | 57/86 | 65/96 | 57/91 |
| 5. Spirit | 43/27 | 49/34 | 46/36 | 62/46 | — | 64/62 | 62/66 | 71/82 | 66/74 | 68/88 | 73/92 | 73/89 | 71/91 | 68/84 | 74/95 | 68/90 |
| 6. BetBoom Team | 32/18 | 35/24 | 32/26 | 46/35 | 36/38 | — | 47/55 | 66/74 | 51/63 | 61/81 | 62/87 | 64/83 | 61/86 | 54/76 | 64/92 | 56/84 |
| 7. Team Falcons | 35/16 | 39/21 | 34/22 | 53/31 | 38/34 | 53/45 | — | 68/70 | 56/59 | 63/78 | 68/85 | 71/81 | 66/84 | 62/72 | 69/90 | 60/82 |
| 8. Legacy | 28/7 | 29/9 | 27/10 | 32/15 | 29/18 | 34/26 | 32/30 | — | 37/38 | 42/60 | 51/70 | 52/63 | 50/68 | 37/53 | 56/78 | 35/65 |
| 9. FUT Esports | 31/11 | 35/15 | 32/16 | 45/23 | 34/26 | 49/37 | 44/41 | 63/62 | — | 57/71 | 67/79 | 63/74 | 65/78 | 54/65 | 67/86 | 55/75 |
| 10. G2 | 30/4 | 30/6 | 28/7 | 39/11 | 32/12 | 39/19 | 37/22 | 58/40 | 43/29 | — | 56/61 | 58/54 | 57/59 | 46/43 | 58/71 | 42/56 |
| 11. NIP | 28/3 | 29/4 | 28/4 | 35/7 | 27/8 | 38/13 | 32/15 | 49/30 | 33/21 | 44/39 | — | 48/43 | 47/48 | 39/33 | 54/61 | 38/45 |
| 12. 1WIN | 28/4 | 28/5 | 27/6 | 33/9 | 27/11 | 36/17 | 29/19 | 48/37 | 37/26 | 42/46 | 52/57 | — | 49/55 | 37/39 | 55/68 | 35/52 |
| 13. Astralis | 28/3 | 30/4 | 29/5 | 37/7 | 29/9 | 39/14 | 34/16 | 50/32 | 35/22 | 43/41 | 53/52 | 51/45 | — | 45/34 | 56/63 | 39/46 |
| 14. Nemiga | 30/6 | 31/8 | 28/9 | 43/14 | 32/16 | 46/24 | 38/28 | 63/47 | 46/35 | 54/57 | 61/67 | 63/61 | 55/66 | — | 60/77 | 47/63 |
| 15. 100 Thieves | 27/2 | 27/2 | 27/3 | 35/4 | 26/5 | 36/8 | 31/10 | 44/22 | 33/14 | 42/29 | 46/39 | 45/32 | 44/37 | 40/23 | — | 36/34 |
| 16. Natus Vincere | 32/3 | 34/5 | 33/5 | 43/9 | 32/10 | 44/16 | 40/18 | 65/35 | 45/25 | 58/44 | 62/55 | 65/48 | 61/54 | 53/37 | 64/66 | — |

## Inputs

- Stage 2 final (PandaScore tournament 22473, `forecasts/data/panda-22473-matches-live-2026-12-01T172110Z.json.gz`, fetched 2026-12-01T17:21:10Z, latest listing change 2026-12-01T15:12:04Z): all 33 Matches finished. Records: fut 3–0, g2 3–0, 1win 3–1, astralis 3–1, ninjasinpyjamas 3–1, 100thieves 3–2, natusvincere 3–2, nemiga 3–2, flyquest 2–3, mibr 2–3, themongolz 2–3, eternalfire 1–3, liquid 1–3, parivision 1–3, imperial 0–3, lynnvision 0–3. The eight 3–x teams are Stage 3's seeds 9–16.
- Stage 3 listing (PandaScore tournament 22475, serie 11176, `forecasts/data/panda-22475-matches-2026-12-01T172126Z.json.gz`, fetched 2026-12-01T17:21:26Z, latest listing change 2026-12-01T15:42:51Z): 33 Matches, all BO3, all `not_started`; round 1 pairs seed k with seed k+8 (asserted). Serie listing: `forecasts/data/panda-serie-11176-tournaments-2026-12-01T172126Z.json.gz`.
- Seeds: Liquipedia revision of `PGL/2026/Singapore/Stage 3` at 2026-12-01T15:30:10Z (revid 3477459, `forecasts/data/lp-22475-2026-12-01T172140Z.json.gz`, fetched 2026-12-01T17:21:40Z via the MediaWiki API with the project's User-Agent): 1. MOUZ, 2. Vitality, 3. FURIA, 4. Aurora Gaming, 5. Spirit, 6. BetBoom Team, 7. Team Falcons, 8. Legacy, 9. FUT Esports, 10. G2, 11. NIP, 12. 1WIN, 13. Astralis, 14. Nemiga, 15. 100 Thieves, 16. Natus Vincere. Invited teams 1–8 by Valve global standing; Stage 2 teams 9–16 by Stage 2 record and Buchholz. The page says "All matches are Bo3".
- Training for the ext models: 11,112 non-qualifier Matches known before the cutoff (extended archive, Singapore Stage 1 and all 33 Stage 2 results from the saved listings); latest result 2026-12-01T15:01:52Z; latest weekly HLTV ranking 2026-11-23. Every training row finishes strictly before the cutoff (asserted). Stage 1/2 Matches have no HLTV page in the archive and enter through results (Elo, form, head-to-head, rest).
- Anchor: Valve global standings of 2026-11-02 (the latest published; none since), all 240/240 pair-format rows rated. No Stage 3 market line is saved, so no market blend.
- HLTV rank badges at the cutoff known on 330/480 team slots of the requests. No HLTV request was made for this file.
- No KallBet League Member's or bot's Pick'em was read.

## Method

- Pairwise: `PairwiseForecaster` (kbml/forecaster.py) refitted at the cutoff on the history above, 120 pairs in BO1 and BO3 as hypothetical pairings (page features missing). Ensemble = equal-weight average of lgbm-ext and logreg-ext in logit space. THE ONE (Stage 2 name) = 1WIN.
- Swiss: `kbml/swiss_gpu.py` (torch 2.15.0+cu132 on cuda (NVIDIA GeForce RTX 3060 Laptop GPU)), 5,000,000 runs per set, seed 33, from the actual round-1 pairs, Buchholz-and-seed pairing of rounds 2–5 with the sidecar's rematch-avoiding tables and Liquipedia's initial seeds, every Match BO3.
- Slips (Pick'em: two 3–0, two 0–3, six advance; one Point per correct Pick, advance correct only on 3–1 / 3–2): strategy A = exact expected-points optimum; strategy B = best-improving swap search for P(≥5) from A and 8 seeded random slips (`pickem_forecast.analyse`). In-sample estimates; a better B slip the local search did not reach can exist.

