"""Live: Pick'em forecast for PGL Major Singapore 2026 Stage 3 (live use; NOT part of the Holdout evaluation).

`<gpu python> -m kbml.pickem_stage3 --runs 5000000` → forecasts/singapore-2026-stage3.md

Inputs (saved under forecasts/data/, fetched 2026-12-01): the final PandaScore Stage 2 listing
(tournament 22473), the Stage 3 listing (22475, every Match `not_started`), the Liquipedia revision of
`PGL/2026/Singapore/Stage 3` (initial seeds), Stage 1's saved listing and the archives. The cutoff is the
machine clock at the run; every training row must finish strictly before it (asserted).

Probability sets: `lgbm-ext` and `logreg-ext` refitted on every result known at the cutoff (Stage 1 and
all of Stage 2 included, as `pickem_next`'s live refit), their equal-weight logit ensemble, and the anchor
(the latest Valve global standings before the cutoff; no Stage 3 market line is saved).
"""
from __future__ import annotations

import argparse
import gzip
import json
import re
import sys
import time
from collections import Counter
from datetime import datetime, timezone
from itertools import combinations
from pathlib import Path

import numpy as np

from . import archive, hltv_data
from . import timeutil as T
from .anchor import Markets, Standings
from .forecaster import EXT, PairwiseForecaster
from .pickem_check import scores
from .pickem_data import FIXTURES, Stage, rank_history
from .pickem_forecast import ROOT, analyse, git_hash, key, read, slip
from .pickem_next import ensemble, live_history, requests
from .run import with_hltv
from .table import load_table

DATA = ROOT / "forecasts" / "data"
OUT = ROOT / "forecasts" / "singapore-2026-stage3.md"
STAGE3 = 22475
LIVE2 = "panda-22473-matches-live-2026-12-01T172110Z.json.gz"
LIST3 = "panda-22475-matches-2026-12-01T172126Z.json.gz"
LP3 = "lp-22475-2026-12-01T172140Z.json.gz"
SERIE = "panda-serie-11176-tournaments-2026-12-01T172126Z.json.gz"
# Liquipedia short names on the Stage 3 page -> PandaScore names.
LP_NAMES = {"mouz": "MOUZ", "vit": "Vitality", "furia": "FURIA", "aurora": "Aurora Gaming", "spirit": "Spirit",
            "bb team": "BetBoom Team", "falcons": "Team Falcons", "legacy": "Legacy", "fut": "FUT Esports",
            "g2": "G2", "nip": "NIP", "1w": "1WIN", "astralis": "Astralis", "nemiga": "Nemiga",
            "100t": "100 Thieves", "navi": "Natus Vincere"}
INVITED = {"Vitality", "MOUZ", "FURIA", "Aurora Gaming", "Spirit", "BetBoom Team", "Team Falcons", "Legacy"}
# Liquipedia: "All matches are Bo3" (PandaScore lists number_of_games = 3 for all 33).
FORMATS3 = {(w, l): 3 for w in range(3) for l in range(3)}
SETS = ("lgbm-ext", "logreg-ext", "ensemble", "Anchor")
SLIP_SETS = ("lgbm-ext", "ensemble", "Anchor")
ROLE = ("3–0", "0–3", "advance")


def stage2_records(rows):
    assert len(rows) == 33 and all(r["status"] == "finished" and r["winner_id"] for r in rows), "Stage 2 unfinished"
    w, l = Counter(), Counter()
    for r in rows:
        for o in r["opponents"]:
            (w if o["opponent"]["id"] == r["winner_id"] else l)[key(o["opponent"]["name"])] += 1
    return {k: (w[k], l[k]) for k in set(w) | set(l)}


def stage3(now):
    rows = read(LIST3)
    started = [r["id"] for r in rows if r["status"] != "not_started" or r["winner_id"] or r["end_at"]
               or T.parse(r["scheduled_at"]) <= now]
    assert not started, f"Stage 3 Matches already started: {started}"
    assert len(rows) == 33 and all(r["number_of_games"] == 3 for r in rows), "Stage 3 formats differ from all-BO3"
    opening = sorted([r for r in rows if r["name"].startswith("Round 1:")], key=lambda r: r["id"])
    pairs = [tuple(o["opponent"]["name"] for o in r["opponents"]) for r in opening]
    assert len(pairs) == 8
    revision = read(LP3)["query"]["pages"][0]["revisions"][0]
    content = revision["slots"]["main"]["content"]
    assert "All matches are {{Abbr/Bo3}}" in content
    entries = re.findall(r"TeamOpponent\|([^|{}]+)\|tiebreaker=(\d+)", content)
    names = [LP_NAMES[n.strip()] for n, _ in sorted(entries, key=lambda e: -int(e[1]))]
    assert len(names) == 16 and set(names) == {t for p in pairs for t in p}, names
    opening_idx = [(names.index(a), names.index(b)) for a, b in pairs]
    assert {frozenset(p) for p in opening_idx} == {frozenset((k, k + 8)) for k in range(8)}, "round 1 ≠ seed k vs k+8"
    first = min(T.parse(r["scheduled_at"]) for r in rows)
    lan = {"online": False, "offline": True}.get(rows[0]["tournament"]["type"])
    stage = Stage(STAGE3, "PGL Major Singapore 2026 / Stage 3", first, names, opening_idx, FORMATS3, None, True, lan, [])
    return stage, rows, revision, opening


def pairwise(stage, cutoff, log):
    """{set: 240 probabilities (BO1 pairs then BO3 pairs, triu order of stage.teams)}, info."""
    fixture = archive.load(FIXTURES, with_hltv=False)
    standings, markets = Standings(fixture.standings), Markets(fixture)
    s1_rows, s2_rows = read("panda-22378-matches.json.gz"), read(LIVE2)
    base, maps, _ = load_table(EXT, log=lambda *a: None)
    base, hltv = with_hltv(base, EXT)
    ranks = rank_history(base, hltv)
    rankings = hltv_data.weekly_rankings(EXT)
    hist = live_history(base, s1_rows, s2_rows, standings, markets, ranks, rankings)
    finish = hist.known_finish.dropna()
    assert (finish < cutoff).all(), "a training row finishes after the cutoff"
    assert all(p["known"] < cutoff for p in rankings), "a weekly ranking is not known before the cutoff"
    pairs = [{"a": a, "b": b, "format": fmt, "cutoff": cutoff}
             for fmt in ("bo1", "bo3") for a, b in combinations(stage.teams, 2)]
    req = requests(pairs, standings, ranks)
    req["hltv_is_lan"] = stage.lan
    preds = PairwiseForecaster(None, log=log, frames=(hist, maps, hltv, rankings)).predict(req)
    out = {"lgbm-ext": np.asarray(preds["lgbm-ext"], float), "logreg-ext": np.asarray(preds["logreg-ext"], float),
           "Anchor": req["anchor_p"].to_numpy(float)}
    out["ensemble"] = np.array([ensemble(x, y) for x, y in zip(out["lgbm-ext"], out["logreg-ext"])])
    snap = standings.snapshot_before(cutoff)
    info = {"training": int(((hist.known_finish.astype("float") < cutoff) & ~hist.is_qualifier
                             & hist.block.isin({"scope", "sa_old", "b", "c"})).sum()),
            "latest_result": T.iso(int(finish.max())), "standings": snap.date,
            "vrs_teams": sum(key(t) in snap.points or t.lower() in snap.points for t in stage.teams),
            "vrs_pairs": int(req.vrs_series_p.notna().sum()), "ranking_page": max(p["date"] for p in rankings),
            "ranks": int(sum(req[f"hltv_rank_{s}"].notna().sum() for s in "ab"))}
    return out, info


def per_pick(marg, roles):
    """Probability each pick comes true: marg[k, team] for its role (advance scores only on 3–1 / 3–2)."""
    return {(k, t): float(marg[k, t]) for t in range(16) for k in range(3) if roles[t] == k}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--runs", type=int, default=5_000_000)
    ap.add_argument("--random-starts", type=int, default=8)
    ap.add_argument("--batch", type=int, default=1_000_000)
    ap.add_argument("--out", type=Path, default=OUT)
    args = ap.parse_args()
    try:
        sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
    except AttributeError:
        pass
    t0 = time.perf_counter()
    now = T.to_us(datetime.now(timezone.utc))
    made = T.iso(now)
    head = git_hash()
    stage, rows3, revision, opening = stage3(now)
    s2 = read(LIVE2)
    rec2 = stage2_records(s2)
    qualifiers = {k for k, (w, _) in rec2.items() if w == 3}
    assert qualifiers == {key(t) for t in stage.teams if t not in INVITED}, "Stage 3 qualifiers ≠ Stage 2 3-x teams"
    probs, info = pairwise(stage, now, print)
    print(f"pairwise done in {time.perf_counter() - t0:.0f} s", flush=True)
    dump = {"made": made, "cutoff": made, "teams": stage.teams, "order": "BO1 pairs then BO3 pairs, triu order of teams",
            **{k: [round(float(x), 6) for x in v] for k, v in probs.items()}}
    (DATA / f"stage3-pairwise-{made.replace(':', '')[:17]}Z.json.gz").write_bytes(
        gzip.compress(json.dumps(dump).encode(), mtime=0))
    from . import swiss_gpu
    dev = swiss_gpu.device("auto")
    print(f"simulator on {dev}", flush=True)
    results = {}
    for name in SETS:
        print(name, flush=True)
        if name in SLIP_SETS:
            results[name] = analyse(stage, probs[name], args.runs, [args.runs], print, dev, args.random_starts, args.batch)
        else:
            sims = swiss_gpu.simulate_many(stage, probs[name], args.runs, dev, args.batch)
            results[name] = {"outcomes": sims, "marginals": np.array([(sims == k).mean(axis=0) for k in range(3)])}
    torch_info = f"torch {__import__('torch').__version__} on {dev}" + (
        f" ({__import__('torch').cuda.get_device_name(dev)})" if dev.type == "cuda" else "")
    text = render(stage, rows3, revision, s2, rec2, probs, info, results, args.runs, made, head, torch_info)
    args.out.write_bytes(text.encode("utf-8") + b"\n")
    print(text)
    print(f"wrote {args.out} ({time.perf_counter() - t0:.0f} s)")


def render(stage, rows3, revision, s2, rec2, probs, info, results, runs, made, head, torch_info):
    names = stage.teams
    a_idx, b_idx = np.triu_indices(16, 1)
    pos = {(int(i), int(j)): k for k, (i, j) in enumerate(zip(a_idx, b_idx))}

    def p(name, i, j, fmt):
        k = pos[(min(i, j), max(i, j))] + (0 if fmt == "bo1" else 120)
        q = probs[name][k]
        return q if i < j else 1 - q

    slips = {(m, s): results[m][s] for m in SLIP_SETS for s in ("B", "A")}
    primary = slips[("lgbm-ext", "B")]
    stats = {}
    for sk, roles in slips.items():
        for judge in SETS:
            sc = scores(results[judge]["outcomes"], roles)
            stats[sk, judge] = (float(sc.mean()), float((sc >= 5).mean()), float((sc >= 6).mean()))
    lines = [
        "# PGL Major Singapore 2026 Stage 3 — Pick'em forecast (live use)",
        "",
        f"**Made {made}** (machine clock, UTC) at git `{head}`, before Stage 3 begins "
        f"({T.iso(stage.cutoff)}, PandaScore tournament {STAGE3}; every Stage 3 Match `not_started`). Live use for "
        "the League's Stage 3 Pick'em, **not part of the Holdout evaluation** and not pre-registered.",
        "",
        "Reproduce: `uv run --no-default-groups --group gpu python -m kbml.pickem_stage3 --runs "
        f"{runs}` from `research/ml/` (GPU environment, see README). The model refit uses the machine clock as its "
        "cutoff, so a rerun after new results would differ only if new rows enter the archives.",
        "",
        "## Recommended slip",
        "",
        f"**lgbm-ext strategy B** (the research primary: 14/28 historical stages reached five vs anchor B 11/28; "
        "FORECASTER.md, the intervals overlap):",
        "",
    ]
    for k in range(3):
        lines.append(f"- **{ROLE[k]}**: " + ", ".join(names[t] for t in range(16) if primary[t] == k))
    e, p5, p6 = stats[("lgbm-ext", "B"), "lgbm-ext"]
    lines += ["", f"P(≥5) = **{p5:.1%}**, P(≥6) = {p6:.1%}, expected correct {e:.2f} under lgbm-ext "
              f"(in-sample on its {runs:,} simulated Stages); under the anchor P(≥5) = "
              f"{stats[('lgbm-ext', 'B'), 'Anchor'][1]:.1%}.", ""]

    # Robustness of each primary pick
    lines += ["### Robustness of each pick", "",
              "Probability the pick comes true under each set (advance scores only on 3–1 / 3–2), how many of the six "
              "slips below make the same pick, and the closest swap under lgbm-ext: exchanging this team's role with "
              "another team's (an unpicked team, or one picked in another role) that loses the least expected "
              "correct. *Coin-flip* = that swap costs under 0.03 expected correct, or the pick is in at most 3 of "
              "the 6 slips.", "",
              "| Pick | Team | " + " | ".join(SETS) + " | Same pick in slips | Closest swap (lgbm-ext) | Cost | Flag |",
              "|---|---|" + "---:|" * len(SETS) + "---:|---|---:|---|"]
    mg = results["lgbm-ext"]["marginals"]

    def m(role, t):
        return 0.0 if role == 3 else float(mg[role, t])

    for k in range(3):
        picked = [t for t in range(16) if primary[t] == k]
        for t in sorted(picked, key=lambda t: -mg[k, t]):
            cost, alt = min(((m(k, t) + m(primary[u], u)) - (m(k, u) + m(primary[u], t)), u)
                            for u in range(16) if primary[u] != k)
            same = sum(r[t] == k for r in slips.values())
            flag = "coin-flip" if cost < 0.03 or same <= 3 else "—"
            where = "unpicked" if primary[alt] == 3 else ROLE[primary[alt]]
            lines.append(f"| {ROLE[k]} | {names[t]} | " + " | ".join(f"{results[s]['marginals'][k, t]:.1%}" for s in SETS)
                         + f" | {same}/6 | {names[alt]} ({where}) | {cost:.3f} | {flag} |")

    lines += ["", "## Slips", "",
              "| Set | Strategy | 3–0 | 0–3 | Advance (3–1 / 3–2) |", "|---|---|---|---|---|"]
    for (m, s), roles in slips.items():
        bold = "**" if (m, s) == ("lgbm-ext", "B") else ""
        lines.append(f"| {bold}{m}{bold} | {s} | " + " | ".join(slip(stage, roles)) + " |")
    lines += ["", f"Each slip judged under each probability set (expected correct / P(≥5) / P(≥6); {runs:,} runs "
              "each; a slip's own set is in-sample):", "",
              "| Slip | " + " | ".join(f"under {j}" for j in SETS) + " |", "|---|" + "---:|" * len(SETS)]
    for sk in slips:
        lines.append(f"| {sk[0]} {sk[1]} | " + " | ".join(
            f"{stats[sk, j][0]:.2f} / {stats[sk, j][1]:.1%} / {stats[sk, j][2]:.1%}" for j in SETS) + " |")
    lines += ["", "### Per-pick probabilities of every slip", "",
              "Probability each pick comes true under each set.", ""]
    for (m, s), roles in slips.items():
        pp = {j: per_pick(results[j]["marginals"], roles) for j in SETS}
        lines += [f"**{m} {s}**", "", "| Pick | Team | " + " | ".join(SETS) + " |", "|---|---|" + "---:|" * len(SETS)]
        for k in range(3):
            for t in [t for t in range(16) if roles[t] == k]:
                lines.append(f"| {ROLE[k]} | {names[t]} | " + " | ".join(f"{pp[j][k, t]:.1%}" for j in SETS) + " |")
        lines.append("")

    lines += ["## Team probabilities", "",
              f"P(3–0), P(0–3) and P(advance) = P(3–0, 3–1 or 3–2) per set, from {runs:,} simulated Stages each. "
              "Seed = Liquipedia initial seed.", "",
              "| Seed | Team | " + " | ".join(f"{s} 3–0 | {s} 0–3 | {s} adv" for s in SETS) + " |",
              "|---:|---|" + "---:|" * (3 * len(SETS))]
    order = sorted(range(16), key=lambda t: -(mg[0, t] + mg[2, t]))
    for t in order:
        cells = []
        for s in SETS:
            m = results[s]["marginals"]
            cells += [f"{m[0, t]:.1%}", f"{m[1, t]:.1%}", f"{m[0, t] + m[2, t]:.1%}"]
        lines.append(f"| {t + 1} | {names[t]} | " + " | ".join(cells) + " |")

    lines += ["", "## Round 1 (all BO3)", "",
              "| Time (UTC) | Match | " + " | ".join(SETS) + " |", "|---|---|" + "---:|" * len(SETS)]
    by_pair = {frozenset((r["opponents"][0]["opponent"]["name"], r["opponents"][1]["opponent"]["name"])): r
               for r in rows3 if r["name"].startswith("Round 1:")}
    for i, j in sorted(stage.opening, key=lambda x: by_pair[frozenset((names[x[0]], names[x[1]]))]["scheduled_at"]):
        r = by_pair[frozenset((names[i], names[j]))]
        lines.append(f"| {r['scheduled_at'][5:16].replace('T', ' ')} | {i + 1}. {names[i]} vs {j + 1}. {names[j]} | "
                     + " | ".join(f"{p(s, i, j, 'bo3'):.0%}" for s in SETS) + " |")

    lines += ["", "## Pairwise probabilities (BO3)", "",
              "P(row team beats column team) in BO3, lgbm-ext / anchor. BO1 and all sets are in "
              "`forecasts/data/stage3-pairwise-*.json.gz`.", "",
              "| | " + " | ".join(str(t + 1) for t in range(16)) + " |", "|---|" + "---:|" * 16]
    for i in range(16):
        cells = ["—" if i == j else f"{p('lgbm-ext', i, j, 'bo3') * 100:.0f}/{p('Anchor', i, j, 'bo3') * 100:.0f}"
                 for j in range(16)]
        lines.append(f"| {i + 1}. {names[i]} | " + " | ".join(cells) + " |")

    lines += ["", "## Inputs", ""]
    s2_mod = max(r["modified_at"] for r in s2)
    lines += [
        f"- Stage 2 final (PandaScore tournament 22473, `forecasts/data/{LIVE2}`, fetched 2026-12-01T17:21:10Z, "
        f"latest listing change {s2_mod}): all 33 Matches finished. Records: "
        + ", ".join(f"{k} {w}–{l}" for k, (w, l) in sorted(rec2.items(), key=lambda x: (-x[1][0], x[1][1], x[0])))
        + ". The eight 3–x teams are Stage 3's seeds 9–16.",
        f"- Stage 3 listing (PandaScore tournament {STAGE3}, serie 11176, `forecasts/data/{LIST3}`, fetched "
        f"2026-12-01T17:21:26Z, latest listing change {max(r['modified_at'] for r in rows3)}): 33 Matches, all BO3, "
        "all `not_started`; round 1 pairs seed k with seed k+8 (asserted). Serie listing: "
        f"`forecasts/data/{SERIE}`.",
        f"- Seeds: Liquipedia revision of `PGL/2026/Singapore/Stage 3` at {revision['timestamp']} (revid "
        f"{revision.get('revid')}, `forecasts/data/{LP3}`, fetched 2026-12-01T17:21:40Z via the MediaWiki API with the "
        "project's User-Agent): " + ", ".join(f"{k + 1}. {t}" for k, t in enumerate(names))
        + ". Invited teams 1–8 by Valve global standing; Stage 2 teams 9–16 by Stage 2 record and Buchholz. "
        "The page says \"All matches are Bo3\".",
        f"- Training for the ext models: {info['training']:,} non-qualifier Matches known before the cutoff (extended "
        "archive, Singapore Stage 1 and all 33 Stage 2 results from the saved listings); latest result "
        f"{info['latest_result']}; latest weekly HLTV ranking {info['ranking_page']}. Every training row finishes "
        "strictly before the cutoff (asserted). Stage 1/2 Matches have no HLTV page in the archive and enter "
        "through results (Elo, form, head-to-head, rest).",
        f"- Anchor: Valve global standings of {info['standings']} (the latest published; none since), all "
        f"{info['vrs_pairs']}/240 pair-format rows rated. No Stage 3 market line is saved, so no market blend.",
        f"- HLTV rank badges at the cutoff known on {info['ranks']}/480 team slots of the requests. No HLTV request "
        "was made for this file.",
        "- No KallBet League Member's or bot's Pick'em was read.",
        "",
        "## Method", "",
        "- Pairwise: `PairwiseForecaster` (kbml/forecaster.py) refitted at the cutoff on the history above, "
        "120 pairs in BO1 and BO3 as hypothetical pairings (page features missing). Ensemble = equal-weight "
        "average of lgbm-ext and logreg-ext in logit space. THE ONE (Stage 2 name) = 1WIN.",
        f"- Swiss: `kbml/swiss_gpu.py` ({torch_info}), {runs:,} runs per set, seed 33, from the actual round-1 "
        "pairs, Buchholz-and-seed pairing of rounds 2–5 with the sidecar's rematch-avoiding tables and Liquipedia's "
        "initial seeds, every Match BO3.",
        "- Slips (Pick'em: two 3–0, two 0–3, six advance; one Point per correct Pick, advance correct only on "
        "3–1 / 3–2): strategy A = exact expected-points optimum; strategy B = best-improving swap search for "
        "P(≥5) from A and 8 seeded random slips (`pickem_forecast.analyse`). In-sample estimates; a better B slip "
        "the local search did not reach can exist.",
        "",
    ]
    return "\n".join(lines)


if __name__ == "__main__":
    main()
