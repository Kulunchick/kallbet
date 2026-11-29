"""Live: every Pick'em slip given the Stage 2 results so far (live tracking only, not the Holdout).

`<gpu python> -m kbml.pickem_league [--league D:/Projects/KallBet/target/kallbet-prod/stage2-pickems.tsv]`

Conditions the Swiss simulation on every finished Match of the latest saved live listing and simulates
the rest (5M GPU runs, seed 33) under three probability sets: the live refitted ensemble (equal-weight
logit average of lgbm-ext and logreg-ext refitted on every result known at the listing time, Stage 2
included), the frozen pre-Stage lgbm all, and the frozen anchor.

PRIVACY: League slips belong to real people. They are read from outside the repository and every
per-person result is written only to `--private-out` (outside the repository). The committed live
file gets our own slips only.
"""
from __future__ import annotations

import argparse
import csv
import gzip
import json
import sys
from datetime import datetime, timezone
from itertools import combinations
from pathlib import Path

import numpy as np

from . import archive, hltv_data
from . import timeutil as T
from .anchor import Markets, Standings
from .forecaster import EXT, PairwiseForecaster
from .pickem_check import scores
from .pickem_data import FIXTURES, rank_history
from .pickem_forecast import build, git_hash, key, read
from .pickem_live import OUT, conditioned, latest_live, records, results_from, roles_of
from .pickem_next import ensemble, live_history, requests
from .run import with_hltv
from .table import load_table

LEAGUE = Path("D:/Projects/KallBet/target/kallbet-prod/stage2-pickems.tsv")
PRIVATE = Path("D:/Projects/KallBet/target/kallbet-prod/stage2-live-league.md")
OURS = {
    "lgbm all B (pre-registered)": (["FUT Esports", "TheMongolz"], ["FlyQuest", "Lynn Vision"],
                                    ["Nemiga", "G2", "THE ONE", "Natus Vincere", "Liquid", "PARIVISION"]),
    "Anchor A": (["FUT Esports", "Nemiga"], ["FlyQuest", "Lynn Vision"],
                 ["G2", "THE ONE", "Natus Vincere", "Astralis", "TheMongolz", "NIP"]),
    "Anchor B": (["FUT Esports", "TheMongolz"], ["FlyQuest", "Lynn Vision"],
                 ["Nemiga", "G2", "THE ONE", "Natus Vincere", "Astralis", "NIP"]),
    "logreg-ext B": (["FUT Esports", "TheMongolz"], ["FlyQuest", "Lynn Vision"],
                     ["Nemiga", "Natus Vincere", "NIP", "Liquid", "PARIVISION", "100 Thieves"]),
    "lgbm-ext B": (["FUT Esports", "TheMongolz"], ["FlyQuest", "Lynn Vision"],
                   ["Nemiga", "G2", "Natus Vincere", "Astralis", "NIP", "PARIVISION"]),
}
KIND = {"three_nil": 0, "zero_three": 1, "advance": 2}
ROLE = ("3–0", "0–3", "advance")


def league_slips(path: Path, names):
    by_key = {key(n): n for n in names}
    slips: dict[str, list] = {}
    bots = {}
    with path.open(encoding="utf-8") as fh:
        for r in csv.DictReader(fh, delimiter="\t"):
            if r["stage_ordinal"] != "2":
                continue
            s = slips.setdefault(r["nickname"], [[], [], []])
            s[KIND[r["kind"]]].append(by_key[key(r["team"])])
            bots[r["nickname"]] = r["is_bot"] == "1"
    for who, s in slips.items():
        assert [len(x) for x in s] == [2, 2, 6], (who, s)
    return slips, bots


def live_probabilities(stage, live_rows, now):
    fixture = archive.load(FIXTURES, with_hltv=False)
    standings, markets = Standings(fixture.standings), Markets(fixture)
    base, maps, _ = load_table(EXT, log=lambda *a: None)
    base, hltv = with_hltv(base, EXT)
    ranks = rank_history(base, hltv)
    rankings = hltv_data.weekly_rankings(EXT)
    hist = live_history(base, read("panda-22378-matches.json.gz"), live_rows, standings, markets, ranks, rankings)
    pairs = [{"a": a, "b": b, "format": f, "cutoff": now}
             for f in ("bo1", "bo3") for a, b in combinations(stage.teams, 2)]
    p = PairwiseForecaster(None, log=lambda *a: None, frames=(hist, maps, hltv, rankings)).predict(
        requests(pairs, standings, ranks))
    trained = int(((hist.known_finish.astype("float") < now) & ~hist.is_qualifier).sum())
    return np.array([ensemble(x, y) for x, y in zip(p["lgbm-ext"], p["logreg-ext"])]), trained


def slip_rows(names, slips, sims, w, l):
    out = {}
    for who, s in slips.items():
        roles = roles_of(names, s)
        pick_state = []
        for k in range(3):
            for t in s[k]:
                i = names.index(t)
                ps = [float((o[:, i] == k).mean()) for o in sims.values()]
                state = "right" if all(p == 1 for p in ps) else "wrong" if all(p == 0 for p in ps) else "open"
                pick_state.append((ROLE[k], t, state, ps))
        res = {}
        for m, o in sims.items():
            sc = scores(o, roles)
            res[m] = {"p5": float((sc >= 5).mean()), "p6": float((sc >= 6).mean()), "exp": float(sc.mean()),
                      "scores": sc.astype(np.int8)}
        out[who] = {"picks": pick_state, "now": sum(st == "right" for _, _, st, _ in pick_state),
                    "wrong": sum(st == "wrong" for _, _, st, _ in pick_state), "res": res}
    return out


def league_standing(rows, model):
    names = list(rows)
    sc = np.stack([rows[n]["res"][model]["scores"] for n in names], axis=1).astype(np.int16)
    best = sc.max(axis=1, keepdims=True)
    top = sc == best
    first = (top / top.sum(axis=1, keepdims=True)).mean(axis=0)
    higher = (sc[:, None, :] > sc[:, :, None]).sum(axis=2)  # for each player: how many score strictly more
    tied = (sc[:, None, :] == sc[:, :, None]).sum(axis=2) - 1
    rank = (1 + higher + tied / 2.0).mean(axis=0)
    return {n: (float(first[i]), float(rank[i])) for i, n in enumerate(names)}


def table(rows, models, league=None):
    head = ["Slip", "Right / wrong / open", "Points now"]
    for m in models:
        head += [f"P(≥5) {m}", f"P(≥6) {m}", f"Expected {m}"]
    if league:
        for m in models:
            head += [f"P(1st) {m}", f"Exp. rank {m}"]
    lines = ["| " + " | ".join(head) + " |", "|---|---|" + "---:|" * (len(head) - 2)]
    order = sorted(rows, key=lambda n: -rows[n]["res"][models[0]]["exp"])
    for n in order:
        r = rows[n]
        n_open = 10 - r["now"] - r["wrong"]
        cells = [n, f"{r['now']} / {r['wrong']} / {n_open}", str(r["now"])]
        for m in models:
            x = r["res"][m]
            cells += [f"{x['p5']:.1%}", f"{x['p6']:.1%}", f"{x['exp']:.2f}"]
        if league:
            for m in models:
                f, rk = league[m][n]
                cells += [f"{f:.1%}", f"{rk:.2f}"]
        lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines)


def picks_detail(rows, models):
    lines = []
    for n, r in rows.items():
        lines += ["", f"#### {n}", "", "| Pick | Team | State | " + " | ".join(models) + " |",
                  "|---|---|---|" + "---:|" * len(models)]
        for role, t, st, ps in r["picks"]:
            lines.append(f"| {role} | {t} | {st} | " + " | ".join(f"{p:.1%}" for p in ps) + " |")
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--league", type=Path, default=LEAGUE)
    ap.add_argument("--private-out", type=Path, default=PRIVATE)
    ap.add_argument("--runs", type=int, default=5_000_000)
    args = ap.parse_args()
    try:
        sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
    except AttributeError:
        pass
    repo = Path(__file__).resolve().parents[3]
    assert repo not in args.private_out.resolve().parents, "the League output must stay outside the repository"
    live = latest_live()
    live_rows = json.loads(gzip.decompress(live.read_bytes()))
    listed_at = max(T.parse(r["modified_at"]) for r in live_rows)
    stage, fc, _ = build()
    names = stage.teams
    res = results_from(live_rows, names)
    w, l = records(res)
    # "panda-22473-matches-live-2026-11-29T133423Z.json.gz": the fetch time is the point in time
    stamp = live.name.split("live-")[1].split(".")[0]
    now = T.to_us(datetime.strptime(stamp, "%Y-%m-%dT%H%M%SZ").replace(tzinfo=timezone.utc))
    assert listed_at < now
    ens, trained = live_probabilities(stage, live_rows, now)
    models = {"live ensemble": ens, "lgbm all (frozen)": fc["lgbm all"], "anchor (frozen)": fc["Anchor"]}
    from . import swiss_gpu
    dev = swiss_gpu.device("auto")
    sims = {}
    for m, v in models.items():
        o = swiss_gpu.simulate_many(stage, conditioned(v, res), args.runs, dev, 1_000_000, seed=33)
        assert not ((o == 0) & (l > 0)).any() and not ((o == 1) & (w > 0)).any(), m
        sims[m] = o
        print(m, "simulated", flush=True)
    mnames = list(models)
    ours = slip_rows(names, OURS, sims, w, l)
    slips, bots = league_slips(args.league, names)
    league = slip_rows(names, slips, sims, w, l)
    standing = {m: league_standing(league, m) for m in mnames}
    made = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    finished = sum(x[3] is not None for x in res)
    head = (f"Live, made {made} from `forecasts/data/{live.name}` (latest listing change {T.iso(listed_at)}): "
            f"{finished} of 33 Stage 2 Matches finished and fixed, the rest simulated ({args.runs:,} GPU runs per "
            "probability set, seed 33). Live ensemble = equal-weight logit average of lgbm-ext and logreg-ext refitted "
            f"on every result known at {T.iso(now)} ({trained:,} training Matches, Stage 2 included; Stage 2 Matches "
            "have no HLTV page, so they enter through results only). lgbm all and the anchor are the frozen pre-Stage "
            "forecasts. Live tracking only, not the Holdout evaluation.")
    records_line = ", ".join(f"{names[i]} {w[i]}–{l[i]}" for i in sorted(range(16), key=lambda i: (-(w[i] - l[i]), names[i])))
    public = ["", f"## All our slips after {finished} Matches (live, {made})", "", head, "", f"Records: {records_line}.", "",
              table(ours, mnames), "", "### Pick by pick (probability it comes true under each set)", picks_detail(ours, mnames), ""]
    cur = OUT.read_text(encoding="utf-8")
    marker = "\n## All our slips after"
    OUT.write_text(cur.split(marker)[0].rstrip() + "\n" + "\n".join(public), encoding="utf-8")
    private = ["# Stage 2 Pick'em League — live (PRIVATE, not in git)", "", head, "", f"Records: {records_line}.", "",
               "## League slips", "",
               "P(1st): chance of the top Stage 2 Pick'em score in this League, ties split equally; expected rank: "
               "ties take the average rank. Both from the same simulated runs as the slips' own scores. "
               + ("Bots: " + ", ".join(n for n, b in bots.items() if b) + "." if any(bots.values()) else ""), "",
               table(league, mnames, standing), "", "## Our own slips (not in the League)", "", table(ours, mnames), "",
               "## League slips pick by pick", picks_detail(league, mnames), ""]
    args.private_out.write_text("\n".join(private), encoding="utf-8")
    print("\n".join(private))


if __name__ == "__main__":
    main()
