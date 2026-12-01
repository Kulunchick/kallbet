# How well can the map veto be predicted? (W6)

**Question.** The veto simulations of the Signal Lab (`bo1_veto_sim`, `bo3_veto_sim`,
`bo5_veto_sim`) and the empirical-Bayes simulator of phase 5 assume we can predict each team's bans
and picks. Can we, and does the simulator beat a plain frequency rule?

**Code.** `kbml/veto_eval.py`, `kbml/veto_report.py` under `research/ml/` on `origin/Kulunchick/ml-veto`
(`98ef61d`), write-up `research/ml/VETO.md` there. Nothing was ported.

## Data

The extended archive with W5's recovered HLTV links: 9,305 Matches with a 7-step veto. A veto is
released to the predictor only once its Match finished strictly before the evaluated Match's
cutoff. Scored: the 2087 anchor Matches that have a full veto whose acting teams resolve, 1,915
(1,608 Bo3, 255 Bo1, 52 Bo5). Event bootstrap, 2000 resamples, seed 33, 90%.

## Method

Each step is predicted given the acting team and the realised earlier steps ("next-step" mode); a
"pre-veto" mode integrates over the unknown earlier steps. Contender `eb`: a team's choice weights
from its last 25 vetoes (+0.3). Baseline `freq`: the team's most frequent choice at that step type
over its last N vetoes of the format, (N, α) chosen walk-forward. Also uniform and global
frequency, and the Rust lab's Bo3 port.

## Primary (declared in `d6051f2`, 2026-11-28)

Top-1 hit rate on Bo3 team picks (steps 3 and 4), next-step mode, `eb` − `freq`. Rule: `eb` beats
the frequency rule only if the interval lies wholly above zero. The expected outcome, written down
in advance, was a difference near zero.

## Results

**Primary: not shown.** 3,216 pick steps, 1,608 Matches, 55 Events: `eb` 43.3% against `freq`
45.2%, **−1.8 pp [−3.2, −0.3]**, wholly below zero; uniform 26.4%, global 27.5%.

| Bo3 step | Team freq | EB sim | Lab sim | Uniform |
|---|---:|---:|---:|---:|
| First two bans | **83.3%** | 77.8% | 67.8% | 16.0% |
| Team picks | 45.2% | 43.3% | 40.2% | 26.4% |
| Closing bans (5-6) | 53.8% | 55.6% | 49.8% | 37.8% |
| Decider, before the veto | 27.5% | 21.1% | 13.4% | 18.8% |

- Opening bans are close to permabans: four in five are the map the team banned at that slot
  recently. Picks are half predictable. The three maps played are hit exactly in 13-18% of Bo3s
  (chance 2.9%).
- The simulator is worse at opening bans (−5.5 pp [−7.1, −4.0]) because it pools a team's ban
  slots; the lab's Bo3 port is clearly worse (−15.5 pp at opening bans, −4.9 pp at picks: no
  recency).
- In Bo1 (255) and Bo5 (52) EB beats the frequency rule (Bo1 bans +5.3 to +12.9 pp; Bo5 picks
  +9.6 pp [+3.8, +14.9]), but a plain "frequency over the last N vetoes of any format" rule gets
  the same gain: the edge is pooling across formats, not simulation.
- Calibration: the frequency rule is nearly calibrated (ECE 0.016), EB is not (0.047); before the
  veto the simulator's confident maps are badly over-confident (forecast 0.84, observed 0.14).
- Pool changes: the detected pool equals the Match's own seven maps 95.9% of the time; the lab's
  rule (latest earlier veto's pool) is right 99.3%.

## Verdict

**A simple team-frequency rule predicts the veto as well as or better than our simulators.**
Opening bans are predictable, picks half so, deciders barely. Treat any simulator step probability
above 0.6 as unreliable. This explains why the Bo3 and combined veto simulations pick fewer winners
in the Signal Lab ([signal-lab/README.md](signal-lab/README.md)).
