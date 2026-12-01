"""Live: the League's Stage 3 Pick'em slips under the Stage 3 forecast (after the Pick'em closed and the
slips were revealed to every Member; NOT part of the Holdout evaluation).

`<gpu python> -m kbml.pickem_stage3_league --runs 5000000` appends a section to forecasts/singapore-2026-stage3.md.

Probabilities: exactly the arrays of the Stage 3 forecast (`forecasts/data/stage3-pairwise-*.json.gz`, cutoff
2026-12-01T17:26:10Z), with every finished Stage 3 Match of the latest saved listing fixed (pair probability 1/0).
One simulation per probability set (`swiss_gpu`, seed 33, batches of 1,000,000; with no finished Match these
are the forecast's own runs) scores all slips jointly. Scoring follows `src/domain/pickem.rs::score_swiss`:
one Point per correct Pick, 3–0 and 0–3 exact, advance = advanced with at least one loss; ranks share a place
on equal Points (1, 1, 3), as `rank` there.
"""
from __future__ import annotations

import argparse
import gzip
import json
import sys
from datetime import datetime, timezone

import numpy as np

from . import timeutil as T
from .pickem_check import scores
from .pickem_forecast import git_hash, key, read
from .pickem_live import conditioned, results_from
from .pickem_stage3 import DATA, OUT, SETS, stage3

PAIRWISE = "stage3-pairwise-2026-12-01T172610Z.json.gz"
FORECAST_CUTOFF = "2026-12-01T17:26:10Z"
ROLE = ("3–0", "0–3", "advance")
# Pick'em table before Stage 3 (cumulative Pick'em Points), from the operator.
BEFORE = {"Andronov Danylo": 9, "Mykola Krasovskyi": 8, "Shelest": 8, "Sasha Lavrynov": 8, "Anime KaChan": 8,
          "art3mk4": 7, "Volodymyr Stobalovych": 7, "AI Kabanchyk (bot)": 7, "blessed": 5, "Nikita": 5}
# (3-0, advance, 0-3) as revealed after the Pick'em closed.
SLIPS = {
    "Mykola Krasovskyi": ("MOUZ, Vitality", "NAVI, Spirit, FURIA, Falcons, BetBoom, FUT", "Astralis, Legacy"),
    "art3mk4": ("MOUZ, Vitality", "NIP, Spirit, FURIA, Aurora, BetBoom, FUT", "1win, Legacy"),
    "blessed": ("MOUZ, Vitality", "NAVI, G2, Spirit, FURIA, Falcons, FUT", "Nemiga, Legacy"),
    "Anime KaChan": ("MOUZ, Vitality", "NAVI, G2, Spirit, FURIA, BetBoom, FUT", "1win, Legacy"),
    "Shelest": ("MOUZ, Vitality", "Spirit, FURIA, Falcons, Aurora, BetBoom, FUT", "Astralis, Nemiga"),
    "Sasha Lavrynov": ("FURIA, Vitality", "MOUZ, NAVI, G2, Spirit, Falcons, FUT", "Nemiga, Legacy"),
    "Andronov Danylo": ("Nemiga, 1win", "FURIA, Astralis, Aurora, 100 Thieves, G2, NIP", "Vitality, Spirit"),
    "Nikita": ("MOUZ, FURIA", "G2, Spirit, Vitality, Falcons, Aurora, BetBoom", "Astralis, Legacy"),
    "Volodymyr Stobalovych": ("MOUZ, FURIA", "Spirit, Vitality, Falcons, Aurora, BetBoom, FUT", "Astralis, Legacy"),
    "AI Kabanchyk (bot)": ("FURIA, MOUZ", "Spirit, BetBoom, Aurora, Falcons, Vitality, FUT", "100 Thieves, NIP"),
}
ALIAS = {"navi": "Natus Vincere", "falcons": "Team Falcons", "betboom": "BetBoom Team", "fut": "FUT Esports",
         "aurora": "Aurora Gaming", "1win": "1WIN", "nip": "NIP", "ninjasinpyjamas": "NIP"}


def team_index(names, label):
    lab = label.strip()
    target = ALIAS.get(lab.lower().replace(" ", ""), lab)
    hits = [i for i, n in enumerate(names) if key(n) == key(target)]
    assert len(hits) == 1, f"{label!r} is not a Stage 3 team"
    return hits[0]


def roles_of(names, slip):
    roles = np.full(16, 3)
    order = (0, 2, 1)  # slip columns: 3-0, advance, 0-3 -> role codes 0, 2, 1
    for col, code in zip(slip, order):
        teams = [team_index(names, t) for t in col.split(",")]
        assert len(teams) == (6 if code == 2 else 2)
        for t in teams:
            assert roles[t] == 3, f"{names[t]} picked twice"
            roles[t] = code
    return roles


def latest_listing():
    files = sorted(DATA.glob("panda-22475-matches-live-*.json.gz"))
    assert files, "no Stage 3 live listing saved"
    return files[-1]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--runs", type=int, default=5_000_000)
    ap.add_argument("--batch", type=int, default=1_000_000)
    args = ap.parse_args()
    try:
        sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
    except AttributeError:
        pass
    stage, *_ = stage3(T.parse(FORECAST_CUTOFF))
    names = stage.teams
    pw = json.loads(gzip.decompress((DATA / PAIRWISE).read_bytes()))
    assert pw["teams"] == names
    live = latest_listing()
    rows = json.loads(gzip.decompress(live.read_bytes()))
    res = results_from(rows, names)
    finished = [x for x in res if x[3] is not None]
    members = list(SLIPS)
    roles = {m: roles_of(names, SLIPS[m]) for m in members}
    before = np.array([BEFORE[m] for m in members], dtype=np.int16)
    from . import swiss_gpu
    dev = swiss_gpu.device("auto")
    out = {}
    for s in SETS:
        sims = swiss_gpu.simulate_many(stage, conditioned(pw[s], res), args.runs, dev, args.batch, seed=33)
        marg = np.array([(sims == k).mean(axis=0) for k in range(3)])
        n = len(members)
        acc = {"p5": np.zeros(n), "p6": np.zeros(n), "e": np.zeros(n), "first": np.zeros(n), "rank": np.zeros(n),
               "outright": np.zeros(n)}
        for start in range(0, len(sims), 1_000_000):
            chunk = sims[start:start + 1_000_000]
            sc = np.stack([scores(chunk, roles[m]).astype(np.int16) for m in members], axis=1)  # runs x members
            total = sc + before
            lead = total == total.max(axis=1, keepdims=True)
            count = lead.sum(axis=1, keepdims=True)
            acc["p5"] += (sc >= 5).sum(0)
            acc["p6"] += (sc >= 6).sum(0)
            acc["e"] += sc.sum(0)
            acc["first"] += (lead / count).sum(0)
            acc["outright"] += (lead & (count == 1)).sum(0)
            for k in range(n):  # competition rank (1, 1, 3)
                acc["rank"][k] += (1 + (total > total[:, k:k + 1]).sum(axis=1)).sum()
        out[s] = {"marg": marg, **{k: v / len(sims) for k, v in acc.items()}}
        print(s, "done", flush=True)
        del sims
    made = T.iso(T.to_us(datetime.now(timezone.utc)))
    text = render(names, members, roles, out, live, rows, finished, made, args.runs)
    cur = OUT.read_text(encoding="utf-8")
    marker = "\n## League slips"
    OUT.write_text(cur.split(marker)[0].rstrip() + "\n" + text, encoding="utf-8")
    print(text)


def render(names, members, roles, out, live, rows, finished, made, runs):
    lg = out["lgbm-ext"]
    order = sorted(range(len(members)), key=lambda k: -lg["first"][k])
    lines = ["", "## League slips (after the Pick'em closed)", "",
             f"Made {made} at git `{git_hash()}`, after the League's Stage 3 Pick'em closed and every slip was revealed "
             "to all Members (the operator shared them; the forecast above was made before any slip was read). Live use, "
             "not the Holdout evaluation.", "",
             f"- Probabilities: the forecast's own arrays (`forecasts/data/{PAIRWISE}`, cutoff {FORECAST_CUTOFF}). "
             f"Stage 3 listing `forecasts/data/{live.name}` (latest change {max(r['modified_at'] for r in rows)}): "
             f"**{len(finished)} finished Matches** to condition on"
             + (" — none, so these are the forecast's own runs." if not finished else "; each fixed in the simulation."),
             f"- {runs:,} runs per set (seed 33), all slips scored on the same runs. Scoring as "
             "`src/domain/pickem.rs::score_swiss`: one Point per correct Pick (3–0 and 0–3 exact; advance = advanced "
             "with at least one loss); no five-correct rule in KallBet's Pick'em (five is only the research target). "
             "Stage 3 Points add to the Pick'em table before Stage 3; P(1st) splits ties equally; rank is the "
             "competition rank of `rank` there (equal Points share a place: 1, 1, 3).",
             "- Every team in the ten slips is a Stage 3 team (1win = 1WIN, NIP = Ninjas in Pyjamas, NAVI = Natus "
             "Vincere, BetBoom = BetBoom Team, Falcons = Team Falcons, FUT = FUT Esports, Aurora = Aurora Gaming).", "",
             "### Under lgbm-ext (the research primary)", "",
             "| Member | Before | 3–0 | Advance | 0–3 | P(≥5) | P(≥6) | Expected correct | P(1st overall) | P(sole 1st) | Expected rank |",
             "|---|---:|---|---|---|---:|---:|---:|---:|---:|---:|"]
    for k in order:
        m = members[k]
        r = roles[m]
        cols = [", ".join(names[t] for t in range(16) if r[t] == c) for c in (0, 2, 1)]
        lines.append(f"| {m} | {BEFORE[m]} | {cols[0]} | {cols[1]} | {cols[2]} | {lg['p5'][k]:.1%} | {lg['p6'][k]:.1%} | "
                     f"{lg['e'][k]:.2f} | {lg['first'][k]:.1%} | {lg['outright'][k]:.1%} | {lg['rank'][k]:.2f} |")
    lines += ["", "### Every probability set", "",
              "Cells: P(≥5) / expected correct / P(1st overall) / expected rank.", "",
              "| Member | " + " | ".join(SETS) + " |", "|---|" + "---:|" * len(SETS)]
    for k in order:
        lines.append(f"| {members[k]} | " + " | ".join(
            f"{out[s]['p5'][k]:.1%} / {out[s]['e'][k]:.2f} / {out[s]['first'][k]:.1%} / {out[s]['rank'][k]:.2f}"
            for s in SETS) + " |")
    lines += ["", "P(≥6) per set: " + "; ".join(
        f"{members[k]} " + "/".join(f"{out[s]['p6'][k]:.1%}" for s in SETS) for k in order) + " (order: "
        + ", ".join(SETS) + ").", "", "### Per pick", "",
        "Probability each pick comes true (advance = 3–1 or 3–2).", "",
        "| Member | Pick | Team | " + " | ".join(SETS) + " |", "|---|---|---|" + "---:|" * len(SETS)]
    for k in order:
        m = members[k]
        r = roles[m]
        for c in (0, 2, 1):
            for t in [t for t in range(16) if r[t] == c]:
                lines.append(f"| {m} | {ROLE[c]} | {names[t]} | "
                             + " | ".join(f"{out[s]['marg'][c, t]:.1%}" for s in SETS) + " |")
    lines.append("")
    return "\n".join(lines)


if __name__ == "__main__":
    main()
