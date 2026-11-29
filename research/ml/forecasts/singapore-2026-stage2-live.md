# PGL Major Singapore 2026 Stage 2 — LIVE tracking (post-start)

**Live, made 2026-11-29T13:38:32Z during Stage 2** at git `f9efe270d52f8104608b471d1621edf166c27f31` from the PandaScore listing saved as `forecasts/data/panda-22473-matches-live-2026-11-29T133423Z.json.gz` (latest listing change 2026-11-29T13:31:25Z). This is live tracking, separate from the Holdout evaluation, which scores only the pre-registered forecast (`singapore-2026-stage2.md`, unchanged). Probabilities of the remaining Matches come from the pre-Stage models only (inputs as of the cutoff 2026-11-28T04:00:00Z, no refit on any Stage 2 result); finished Matches are fixed, running ones count as unplayed. 5,000,000 GPU runs per model, seed 33.

## Results so far

| Round | Match | Winner | Status |
|---:|---|---|---|
| 1 | Nemiga vs NIP | NIP | finished |
| 1 | FUT Esports vs FlyQuest | FUT Esports | finished |
| 1 | THE ONE vs Eternal Fire | THE ONE | finished |
| 1 | G2 vs Liquid | G2 | finished |
| 1 | Natus Vincere vs PARIVISION | Natus Vincere | finished |
| 1 | Astralis vs Imperial | Astralis | finished |
| 1 | MIBR vs 100 Thieves | 100 Thieves | finished |
| 1 | TheMongolz vs Lynn Vision | TheMongolz | finished |
| 2 | G2 vs NIP | G2 | finished |
| 2 | Nemiga vs Lynn Vision | Nemiga | finished |
| 2 | THE ONE vs TheMongolz | THE ONE | finished |
| 2 | Liquid vs Eternal Fire | Liquid | finished |
| 2 | FUT Esports vs 100 Thieves | FUT Esports | finished |
| 2 | MIBR vs Imperial | MIBR | finished |
| 2 | Natus Vincere vs Astralis | Astralis | finished |
| 2 | FlyQuest vs PARIVISION | FlyQuest | finished |
| 3 | 100 Thieves vs Nemiga | Nemiga | finished |
| 3 | NIP vs MIBR | NIP | finished |
| 3 | Natus Vincere vs Liquid | Natus Vincere | finished |
| 3 | TheMongolz vs FlyQuest | TheMongolz | finished |
| 3 | G2 vs THE ONE | G2 | finished |
| 3 | Eternal Fire vs Lynn Vision | Eternal Fire | finished |
| 3 | FUT Esports vs Astralis | FUT Esports | finished |
| 3 | Imperial vs PARIVISION | PARIVISION | finished |

Pairing checks: round 2: listed pairing = simulator's pairing; round 3: listed pairing = simulator's pairing.

## Current records

| Team | Record |
|---|---|
| FUT Esports | 3–0 |
| G2 | 3–0 |
| Astralis | 2–1 |
| NIP | 2–1 |
| Natus Vincere | 2–1 |
| Nemiga | 2–1 |
| THE ONE | 2–1 |
| TheMongolz | 2–1 |
| 100 Thieves | 1–2 |
| Eternal Fire | 1–2 |
| FlyQuest | 1–2 |
| Liquid | 1–2 |
| MIBR | 1–2 |
| PARIVISION | 1–2 |
| Imperial | 0–3 |
| Lynn Vision | 0–3 |

## lgbm all B (pre-registered)

3–0: FUT Esports, TheMongolz; 0–3: FlyQuest, Lynn Vision; advance: Nemiga, G2, THE ONE, Natus Vincere, Liquid, PARIVISION.

| Model | P(≥5) | P(≥6) | P(≥7) | Expected correct | Score distribution 0…10 |
|---|---:|---:|---:|---:|---|
| lgbm all | 74.7% | 23.7% | 0.6% | 4.98 | 3: 1.5% · 4: 23.8% · 5: 50.9% · 6: 23.2% · 7: 0.6% |
| lgbm-ext | 73.7% | 21.2% | 0.5% | 4.94 | 3: 1.5% · 4: 24.8% · 5: 52.5% · 6: 20.7% · 7: 0.5% |
| logreg-ext | 73.6% | 22.3% | 0.5% | 4.95 | 3: 1.7% · 4: 24.8% · 5: 51.3% · 6: 21.9% · 7: 0.5% |
| Anchor | 76.0% | 21.7% | 0.2% | 4.96 | 3: 1.6% · 4: 22.5% · 5: 54.2% · 6: 21.5% · 7: 0.2% |

Per pick (probability it comes true; settled = 0% or 100% under every model):

| Pick | Team | Record | lgbm all | lgbm-ext | logreg-ext | Anchor | State |
|---|---|---|---:|---:|---:|---:|---|
| 3–0 | FUT Esports | 3–0 | 100.0% | 100.0% | 100.0% | 100.0% | correct |
| 3–0 | TheMongolz | 2–1 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| 0–3 | FlyQuest | 1–2 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| 0–3 | Lynn Vision | 0–3 | 100.0% | 100.0% | 100.0% | 100.0% | correct |
| advance | Nemiga | 2–1 | 78.2% | 86.4% | 85.8% | 89.5% | open |
| advance | G2 | 3–0 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| advance | THE ONE | 2–1 | 72.4% | 65.2% | 63.0% | 75.9% | open |
| advance | Natus Vincere | 2–1 | 85.9% | 88.3% | 87.3% | 83.3% | open |
| advance | Liquid | 1–2 | 28.1% | 24.9% | 31.9% | 20.4% | open |
| advance | PARIVISION | 1–2 | 32.9% | 29.1% | 26.7% | 27.4% | open |

## Anchor A (pre-registered file)

3–0: FUT Esports, Nemiga; 0–3: FlyQuest, Lynn Vision; advance: G2, THE ONE, Natus Vincere, Astralis, TheMongolz, NIP.

| Model | P(≥5) | P(≥6) | P(≥7) | Expected correct | Score distribution 0…10 |
|---|---:|---:|---:|---:|---|
| lgbm all | 95.5% | 65.4% | 19.9% | 5.81 | 4: 4.5% · 5: 30.1% · 6: 45.5% · 7: 19.9% |
| lgbm-ext | 94.9% | 63.6% | 18.9% | 5.77 | 4: 5.1% · 5: 31.3% · 6: 44.7% · 7: 18.9% |
| logreg-ext | 93.6% | 59.9% | 16.6% | 5.70 | 4: 6.4% · 5: 33.7% · 6: 43.3% · 7: 16.6% |
| Anchor | 96.9% | 71.1% | 23.5% | 5.91 | 4: 3.1% · 5: 25.7% · 6: 47.6% · 7: 23.5% |

Per pick (probability it comes true; settled = 0% or 100% under every model):

| Pick | Team | Record | lgbm all | lgbm-ext | logreg-ext | Anchor | State |
|---|---|---|---:|---:|---:|---:|---|
| 3–0 | FUT Esports | 3–0 | 100.0% | 100.0% | 100.0% | 100.0% | correct |
| 3–0 | Nemiga | 2–1 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| 0–3 | FlyQuest | 1–2 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| 0–3 | Lynn Vision | 0–3 | 100.0% | 100.0% | 100.0% | 100.0% | correct |
| advance | G2 | 3–0 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| advance | THE ONE | 2–1 | 72.4% | 65.2% | 63.0% | 75.9% | open |
| advance | Natus Vincere | 2–1 | 85.9% | 88.3% | 87.3% | 83.3% | open |
| advance | Astralis | 2–1 | 72.1% | 71.2% | 67.8% | 81.4% | open |
| advance | TheMongolz | 2–1 | 80.5% | 83.6% | 82.4% | 73.3% | open |
| advance | NIP | 2–1 | 69.8% | 69.1% | 69.5% | 77.6% | open |

## logreg-ext B (not pre-registered)

3–0: FUT Esports, TheMongolz; 0–3: FlyQuest, Lynn Vision; advance: Nemiga, Natus Vincere, NIP, Liquid, PARIVISION, 100 Thieves.

| Model | P(≥5) | P(≥6) | P(≥7) | Expected correct | Score distribution 0…10 |
|---|---:|---:|---:|---:|---|
| lgbm all | 80.0% | 28.6% | 3.5% | 5.11 | 3: 0.8% · 4: 19.1% · 5: 51.4% · 6: 25.1% · 7: 3.5% |
| lgbm-ext | 84.0% | 32.3% | 4.0% | 5.20 | 3: 0.5% · 4: 15.5% · 5: 51.7% · 6: 28.3% · 7: 4.0% |
| logreg-ext | 85.8% | 36.8% | 5.6% | 5.28 | 3: 0.4% · 4: 13.8% · 5: 49.1% · 6: 31.1% · 7: 5.6% |
| Anchor | 83.2% | 28.6% | 2.8% | 5.14 | 3: 0.5% · 4: 16.3% · 5: 54.6% · 6: 25.8% · 7: 2.8% |

Per pick (probability it comes true; settled = 0% or 100% under every model):

| Pick | Team | Record | lgbm all | lgbm-ext | logreg-ext | Anchor | State |
|---|---|---|---:|---:|---:|---:|---|
| 3–0 | FUT Esports | 3–0 | 100.0% | 100.0% | 100.0% | 100.0% | correct |
| 3–0 | TheMongolz | 2–1 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| 0–3 | FlyQuest | 1–2 | 0.0% | 0.0% | 0.0% | 0.0% | wrong |
| 0–3 | Lynn Vision | 0–3 | 100.0% | 100.0% | 100.0% | 100.0% | correct |
| advance | Nemiga | 2–1 | 78.2% | 86.4% | 85.8% | 89.5% | open |
| advance | Natus Vincere | 2–1 | 85.9% | 88.3% | 87.3% | 83.3% | open |
| advance | NIP | 2–1 | 69.8% | 69.1% | 69.5% | 77.6% | open |
| advance | Liquid | 1–2 | 28.1% | 24.9% | 31.9% | 20.4% | open |
| advance | PARIVISION | 1–2 | 32.9% | 29.1% | 26.7% | 27.4% | open |
| advance | 100 Thieves | 1–2 | 16.4% | 22.0% | 26.5% | 16.1% | open |

## Method

- Models and inputs: as in `singapore-2026-stage2.md` (`lgbm all`, anchor) and `singapore-2026-stage2-ext.md` (`lgbm-ext`, `logreg-ext`), rebuilt from the same saved pre-Stage files; the code refuses to run if those show a started Match.
- Conditioning: each finished Match's pair gets probability 1 (or 0) in both formats; the Swiss simulator (`kbml/swiss_gpu.py`) then forms every later pairing from the results by its Buchholz rule. Round 1 is checked against the opening, each listed later round against the simulator's own pairing, and no simulated run contradicts a known result (asserted).

## All our slips after 24 Matches (live, 2026-11-29T13:42:37Z)

Live, made 2026-11-29T13:42:37Z from `forecasts/data/panda-22473-matches-live-2026-11-29T133423Z.json.gz` (latest listing change 2026-11-29T13:31:25Z): 24 of 33 Stage 2 Matches finished and fixed, the rest simulated (5,000,000 GPU runs per probability set, seed 33). Live ensemble = equal-weight logit average of lgbm-ext and logreg-ext refitted on every result known at 2026-11-29T13:34:23Z (11,103 training Matches, Stage 2 included; Stage 2 Matches have no HLTV page, so they enter through results only). lgbm all and the anchor are the frozen pre-Stage forecasts. Live tracking only, not the Holdout evaluation.

Records: FUT Esports 3–0, G2 3–0, Astralis 2–1, NIP 2–1, Natus Vincere 2–1, Nemiga 2–1, THE ONE 2–1, TheMongolz 2–1, 100 Thieves 1–2, Eternal Fire 1–2, FlyQuest 1–2, Liquid 1–2, MIBR 1–2, PARIVISION 1–2, Imperial 0–3, Lynn Vision 0–3.

| Slip | Right / wrong / open | Points now | P(≥5) live ensemble | P(≥6) live ensemble | Expected live ensemble | P(≥5) lgbm all (frozen) | P(≥6) lgbm all (frozen) | Expected lgbm all (frozen) | P(≥5) anchor (frozen) | P(≥6) anchor (frozen) | Expected anchor (frozen) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Anchor B | 2 / 3 / 5 | 2 | 96.2% | 69.8% | 5.89 | 94.8% | 64.4% | 5.79 | 97.9% | 78.2% | 6.08 |
| Anchor A | 2 / 3 / 5 | 2 | 95.9% | 67.3% | 5.84 | 95.5% | 65.4% | 5.81 | 96.9% | 71.1% | 5.91 |
| lgbm-ext B | 2 / 3 / 5 | 2 | 90.1% | 50.0% | 5.46 | 87.6% | 45.4% | 5.39 | 93.5% | 57.8% | 5.59 |
| logreg-ext B | 2 / 2 / 6 | 2 | 83.4% | 30.6% | 5.17 | 80.0% | 28.6% | 5.11 | 83.2% | 28.6% | 5.14 |
| lgbm all B (pre-registered) | 2 / 3 / 5 | 2 | 73.8% | 20.6% | 4.93 | 74.7% | 23.7% | 4.98 | 76.0% | 21.7% | 4.96 |

### Pick by pick (probability it comes true under each set)

#### lgbm all B (pre-registered)

| Pick | Team | State | live ensemble | lgbm all (frozen) | anchor (frozen) |
|---|---|---|---:|---:|---:|
| 3–0 | FUT Esports | right | 100.0% | 100.0% | 100.0% |
| 3–0 | TheMongolz | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | FlyQuest | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | Lynn Vision | right | 100.0% | 100.0% | 100.0% |
| advance | Nemiga | open | 86.5% | 78.2% | 89.5% |
| advance | G2 | wrong | 0.0% | 0.0% | 0.0% |
| advance | THE ONE | open | 68.7% | 72.4% | 75.9% |
| advance | Natus Vincere | open | 88.0% | 85.9% | 83.3% |
| advance | Liquid | open | 24.7% | 28.1% | 20.4% |
| advance | PARIVISION | open | 25.4% | 32.9% | 27.4% |

#### Anchor A

| Pick | Team | State | live ensemble | lgbm all (frozen) | anchor (frozen) |
|---|---|---|---:|---:|---:|
| 3–0 | FUT Esports | right | 100.0% | 100.0% | 100.0% |
| 3–0 | Nemiga | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | FlyQuest | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | Lynn Vision | right | 100.0% | 100.0% | 100.0% |
| advance | G2 | wrong | 0.0% | 0.0% | 0.0% |
| advance | THE ONE | open | 68.7% | 72.4% | 75.9% |
| advance | Natus Vincere | open | 88.0% | 85.9% | 83.3% |
| advance | Astralis | open | 75.3% | 72.1% | 81.4% |
| advance | TheMongolz | open | 81.6% | 80.5% | 73.3% |
| advance | NIP | open | 70.9% | 69.8% | 77.6% |

#### Anchor B

| Pick | Team | State | live ensemble | lgbm all (frozen) | anchor (frozen) |
|---|---|---|---:|---:|---:|
| 3–0 | FUT Esports | right | 100.0% | 100.0% | 100.0% |
| 3–0 | TheMongolz | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | FlyQuest | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | Lynn Vision | right | 100.0% | 100.0% | 100.0% |
| advance | Nemiga | open | 86.5% | 78.2% | 89.5% |
| advance | G2 | wrong | 0.0% | 0.0% | 0.0% |
| advance | THE ONE | open | 68.7% | 72.4% | 75.9% |
| advance | Natus Vincere | open | 88.0% | 85.9% | 83.3% |
| advance | Astralis | open | 75.3% | 72.1% | 81.4% |
| advance | NIP | open | 70.9% | 69.8% | 77.6% |

#### logreg-ext B

| Pick | Team | State | live ensemble | lgbm all (frozen) | anchor (frozen) |
|---|---|---|---:|---:|---:|
| 3–0 | FUT Esports | right | 100.0% | 100.0% | 100.0% |
| 3–0 | TheMongolz | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | FlyQuest | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | Lynn Vision | right | 100.0% | 100.0% | 100.0% |
| advance | Nemiga | open | 86.5% | 78.2% | 89.5% |
| advance | Natus Vincere | open | 88.0% | 85.9% | 83.3% |
| advance | NIP | open | 70.9% | 69.8% | 77.6% |
| advance | Liquid | open | 24.7% | 28.1% | 20.4% |
| advance | PARIVISION | open | 25.4% | 32.9% | 27.4% |
| advance | 100 Thieves | open | 21.6% | 16.4% | 16.1% |

#### lgbm-ext B

| Pick | Team | State | live ensemble | lgbm all (frozen) | anchor (frozen) |
|---|---|---|---:|---:|---:|
| 3–0 | FUT Esports | right | 100.0% | 100.0% | 100.0% |
| 3–0 | TheMongolz | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | FlyQuest | wrong | 0.0% | 0.0% | 0.0% |
| 0–3 | Lynn Vision | right | 100.0% | 100.0% | 100.0% |
| advance | Nemiga | open | 86.5% | 78.2% | 89.5% |
| advance | G2 | wrong | 0.0% | 0.0% | 0.0% |
| advance | Natus Vincere | open | 88.0% | 85.9% | 83.3% |
| advance | Astralis | open | 75.3% | 72.1% | 81.4% |
| advance | NIP | open | 70.9% | 69.8% | 77.6% |
| advance | PARIVISION | open | 25.4% | 32.9% | 27.4% |
