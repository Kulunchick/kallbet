"""Python reference for the forecaster Pick'em (#74): `tests/fixtures/pickem_forecast/stages.json`.

For each of the 28 completed Swiss Stages of the research replay (FORECASTER.md, PICKEM.md) it
writes the Stage as `kbml.pickem_check` simulates it (teams in Python's order, opening pairs,
formats by (wins, losses) bucket, the initial seed rank of each team) with the `lgbm ext`
pairwise probabilities the replay used (`values`: 120 Bo1 then 120 Bo3, pairs in
`numpy.triu_indices(16, 1)` order), and what Python made of them with 200,000 runs and seed 33,
exactly as `pickem_check.evaluate_strategy` runs: each team's simulated P(3-0), P(0-3) and
P(3-1/3-2), the strategy A and strategy B slips (roles per team: 0 = 3-0, 1 = 0-3,
2 = advance, 3 = unpicked), their simulated expected points and P(>=5), and the real result.

Inputs: the replay's cached probabilities (`forecaster-pickem.pkl`, written by
`kbml.forecaster_report`) and the research archive for the Stage manifests. Run from the
repository root with the research checkout's Python environment:

    PYTHONPATH=<ml-forecaster checkout>/research/ml <that checkout>/research/ml/.venv/Scripts/python \
        sidecar/scripts/export_pickem_fixture.py D:/Projects/KallBet/target/ml-cache/forecaster-pickem.pkl \
        sidecar/tests/fixtures/pickem_forecast/stages.json
"""

import json
import pickle
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np

from kbml import archive, paths
from kbml.pickem_check import expected_picks, scores, search, simulate
from kbml.pickem_data import FIXTURES, manifest

MODEL = "lgbm ext"
RUNS = 200_000


def stages(wanted):
    out = {}
    for directory in (paths.ARCHIVE, FIXTURES):
        data = archive.load(directory, with_hltv=False)
        for replay in data.stages:
            if (directory == FIXTURES) != (replay.id == 22378) or replay.id not in wanted:
                continue
            out[replay.id] = manifest(replay, directory)
    return out


def seed_ranks(stage, anchor):
    # As kbml.pickem_data.forecast_all: published seeds are the team order; otherwise the
    # anchor's summed Bo1 win probability, ties by team id.
    if stage.published:
        return np.arange(16)
    a, b = np.triu_indices(16, 1)
    matrix = np.zeros((16, 16))
    matrix[a, b] = anchor[:120]
    matrix[b, a] = 1 - matrix[a, b]
    return np.argsort(np.lexsort((stage.team_ids, -matrix.sum(axis=1).round(12))))


def run(task):
    stage, values = task
    # pickem_check.evaluate_strategy, unchanged, keeping the outcomes for the marginals.
    rng = np.random.default_rng(33)
    outcomes = np.concatenate(
        [simulate(stage, values, min(5000, RUNS - i), rng) for i in range(0, RUNS, 5000)]
    )
    small = outcomes[: RUNS // 2]
    a_small, a = expected_picks(small), expected_picks(outcomes)
    gen = np.random.default_rng(33)
    starts = [gen.permutation(a_small) for _ in range(2)]
    b_small = search(small, [a_small, *starts])
    b = search(outcomes, [b_small, a, *starts])
    result = {}
    for name, roles in (("a", a), ("b", b)):
        sim = scores(outcomes, roles)
        result[name] = {
            "roles": roles.tolist(),
            "expected": float(sim.mean()),
            "p5": float((sim >= 5).mean()),
            "correct": int(scores(stage.truth, roles)),
        }
    result["marginals"] = [[float((outcomes[:, t] == k).mean()) for t in range(16)] for k in range(3)]
    return stage.id, result


def main():
    cache, target = Path(sys.argv[1]), Path(sys.argv[2])
    pairs = pickle.loads(cache.read_bytes())["pairs"]
    found = stages(set(pairs))
    tasks = []
    for sid, stage in found.items():
        stage.seed = seed_ranks(stage, np.asarray(pairs[sid]["Anchor"]))
        tasks.append((stage, np.asarray(pairs[sid][MODEL])))
    with ProcessPoolExecutor(6) as pool:
        results = dict(pool.map(run, tasks))
    out = []
    for stage, values in sorted(tasks, key=lambda t: t[0].cutoff):
        out.append({
            "id": stage.id,
            "title": stage.title,
            "cutoff": int(stage.cutoff),
            "teams": stage.teams,
            "team_ids": [int(t) for t in stage.team_ids],
            "opening": [[int(a), int(b)] for a, b in stage.opening],
            "formats": {f"{w}-{l}": int(f) for (w, l), f in sorted(stage.formats.items())},
            "published": stage.published,
            "seed": [int(s) for s in stage.seed],
            "values": [float(v) for v in values],
            "truth": [int(t) for t in stage.truth],
            "python": results[stage.id],
        })
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps({"model": MODEL, "runs": RUNS, "seed": 33, "stages": out}, indent=1),
                      encoding="utf-8")
    print(f"{len(out)} stages -> {target}")


if __name__ == "__main__":
    main()
