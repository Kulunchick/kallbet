"""Export the phase-4 research fits and a Python/Rust parity fixture."""

import argparse
import hashlib
import json
from pathlib import Path
import sys


def write_json(path, value):
    path.write_text(json.dumps(value, allow_nan=False, indent=2) + "\n",
                    encoding="utf-8", newline="\n")


def write_fixture(path, fixture):
    with path.open("w", encoding="utf-8", newline="\n") as out:
        groups = []
        for name, rows in fixture.items():
            data = ",\n".join("    " + json.dumps(row, allow_nan=False, separators=(",", ":"))
                              for row in rows)
            groups.append(f'  "{name}": [\n{data}\n  ]')
        out.write("{\n" + ",\n".join(groups) + "\n}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--research", required=True, type=Path, help="Path to research/ml")
    parser.add_argument("--archive", type=Path, default=Path("D:/Projects/KallBet/target/research-archive-ext"))
    parser.add_argument("--cutoff", required=True, help="RFC3339 training cutoff")
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.research.resolve()))

    import numpy as np
    from kbml import evaluate, features, paths, timeutil as T
    from kbml.forecaster import CONFIGS, TRAIN_BLOCKS, PairwiseForecaster
    from kbml.models import swap

    cutoff = T.parse(args.cutoff)
    if cutoff is None:
        parser.error("--cutoff must be an RFC3339 instant")
    archive = args.archive.resolve()
    if any(path.resolve().is_relative_to(archive) for path in (args.out, paths.CACHE)):
        parser.error("--out and the research cache must be outside the read-only archive")
    data = PairwiseForecaster(args.archive)
    history = data.history
    matrix, kinds = features.compute(history, data.maps, features.resolve("p3_all"), data.hltv)
    matrix = matrix.loc[history["match_id"]]
    event_ids = history["event_id"].to_numpy()
    y = history["team_a_won"].to_numpy(float)
    target = history["in_scope"].to_numpy()
    training = ((~history["is_qualifier"] & history["block"].isin(TRAIN_BLOCKS)).to_numpy()
                & (history["known_finish"].astype(float).to_numpy() < cutoff))
    events = [event for event in data.events.values()
              if event.ended is not None and event.ended < cutoff]
    eligible = np.flatnonzero(training & target)
    if not len(eligible):
        parser.error("no in-scope training rows before the cutoff")
    # Spread the fixture across the archive to cover a range of input patterns.
    sample = eligible[np.linspace(0, len(eligible) - 1, min(200, len(eligible)), dtype=int)]

    args.out.mkdir(parents=True, exist_ok=True)
    fixture = {}
    for name, (model, feature_set) in CONFIGS.items():
        columns = [column for group in features.SETS[feature_set]
                   for column in features.REGISTRY[group].columns]
        anti = np.array([kinds[column] == "anti" for column in columns])
        x = matrix[columns].to_numpy(float)
        cls = evaluate.MODELS[model]
        params = evaluate.select(cls, events, event_ids, training, x, y, anti, 150, 33, None, target)
        fit = cls(anti, 33).fit(x[training], y[training], params)
        metadata = {"version": 1, "name": name, "cutoff": T.iso(cutoff),
                    "features": columns, "antisymmetric": anti.tolist()}
        if model == "lgbm":
            text_model = args.out / "lgbm-ext.txt"
            fit.m.booster_.save_model(str(text_model))
            text_model.write_bytes(text_model.read_bytes().replace(b"\r\n", b"\n"))
            metadata["booster_sha256"] = hashlib.sha256(text_model.read_bytes()).hexdigest()
        else:
            metadata.update(intercept=float(fit.m.intercept_[0]),
                            coefficients=fit.m.coef_[0].tolist(),
                            means=fit.mu.tolist(), scales=fit.sd.tolist())
        write_json(args.out / f"{name}.json", metadata)

        rows = x[sample]
        forward = fit._predict(rows)
        reverse = fit._predict(swap(rows, anti))
        fixture[name] = [
            {"x": row.tolist(), "forward": float(p), "reverse": float(q), "symmetric": float(s)}
            for row, p, q, s in zip(rows, forward, reverse, fit.predict(rows), strict=True)
        ]
        print(f"{name}: {int(training.sum())} training Matches, {len(rows)} fixture rows, {params}")
    write_fixture(args.out / "parity.json", fixture)


if __name__ == "__main__":
    main()
