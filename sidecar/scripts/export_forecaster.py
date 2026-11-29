"""Export cutoff-trained research forecasters (lgbm-ext, logreg-ext) and a Python/Rust parity fixture.

Mirrors `kbml.forecaster.PairwiseForecaster.predict` for one cutoff: training rows are the
non-qualifier Matches of the training blocks whose result was known strictly before the cutoff,
hyperparameters come from the lab's inner walk-forward, and the fit is seeded (33).

Each model is a metadata JSON (`<name>.json`): format version, name, training cutoff, feature
order, antisymmetric flags, a digest of the training data, and the fitted parameters (logreg) or
the name and SHA-256 of the LightGBM text model written beside it (`<name>.txt`).
"""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

MISSING_ROWS = 40


def write_json(path, value):
    path.write_text(json.dumps(value, allow_nan=False, indent=2) + "\n",
                    encoding="utf-8", newline="\n")


def encode(row):
    """JSON has no NaN: a missing feature value is `null`."""
    return [None if x != x else x for x in row.tolist()]


def write_fixture(path, fixture):
    with path.open("w", encoding="utf-8", newline="\n") as out:
        groups = []
        for name, rows in fixture.items():
            data = ",\n".join("    " + json.dumps(row, allow_nan=False, separators=(",", ":"))
                              for row in rows)
            groups.append(f'  "{name}": [\n{data}\n  ]')
        out.write("{\n" + ",\n".join(groups) + "\n}\n")


def data_digest(np, columns, match_ids, x, y):
    """SHA-256 over the training data: feature names, Match ids, features and labels, in order.
    The same rows, features and labels give the same digest on any machine (little-endian f64)."""
    h = hashlib.sha256()
    h.update("\n".join(columns).encode() + b"\n")
    h.update(np.ascontiguousarray(match_ids, dtype="<i8").tobytes())
    h.update(np.ascontiguousarray(x, dtype="<f8").tobytes())
    h.update(np.ascontiguousarray(y, dtype="<f8").tobytes())
    return h.hexdigest()


def revision(path):
    try:
        return subprocess.run(["git", "-C", str(path), "rev-parse", "--short", "HEAD"],
                              capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def missing_rows(np, rows, seed=33):
    """Copies of fixture rows with some values replaced by NaN, exact zeros and values LightGBM
    treats as zero (|x| <= 1e-35), to pin the missing-value routing to Python's."""
    rng = np.random.default_rng(seed)
    out = rows[rng.choice(len(rows), MISSING_ROWS, replace=False)].copy()
    for i, row in enumerate(out):
        cells = rng.choice(row.shape[0], max(1, row.shape[0] // 4), replace=False)
        fill = (np.nan, 0.0, 1e-40, -1e-40)[i % 4]
        row[cells] = fill
        if i % 4 == 0:
            row[rng.choice(row.shape[0], 3, replace=False)] = (0.0, 1e-36, -0.0)
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--research", required=True, type=Path, help="Path to research/ml")
    parser.add_argument("--archive", type=Path, default=Path("D:/Projects/KallBet/target/research-archive-ext"))
    parser.add_argument("--cutoff", required=True, help="RFC3339 training cutoff")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--fixture-rows", type=int, default=200)
    args = parser.parse_args()
    sys.path.insert(0, str(args.research.resolve()))

    import lightgbm
    import numpy as np
    import sklearn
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
    match_ids = history["match_id"].to_numpy()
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
    # Spread the fixture across the archive to cover a range of input patterns. These rows check
    # inference, not accuracy, so overlap with the training set is intended.
    sample = eligible[np.linspace(0, len(eligible) - 1, min(args.fixture_rows, len(eligible)), dtype=int)]
    source = {"research_revision": revision(args.research), "archive": archive.name,
              "lightgbm": lightgbm.__version__, "scikit_learn": sklearn.__version__}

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
                    "features": columns, "antisymmetric": anti.tolist(),
                    "training_rows": int(training.sum()),
                    "data_sha256": data_digest(np, columns, match_ids[training], x[training], y[training]),
                    "params": params, "source": source}
        rows = x[sample]
        if model == "lgbm":
            booster = f"{name}.txt"
            text_model = args.out / booster
            fit.m.booster_.save_model(str(text_model))
            text_model.write_bytes(text_model.read_bytes().replace(b"\r\n", b"\n"))
            metadata["booster"] = booster
            metadata["booster_sha256"] = hashlib.sha256(text_model.read_bytes()).hexdigest()
            # LightGBM routes NaN by each split's missing type; logreg needs the research fills.
            rows = np.vstack([rows, missing_rows(np, rows)])
        else:
            metadata.update(intercept=float(fit.m.intercept_[0]),
                            coefficients=fit.m.coef_[0].tolist(),
                            means=fit.mu.tolist(), scales=fit.sd.tolist())
        write_json(args.out / f"{name}.json", metadata)

        forward = fit._predict(rows)
        reverse = fit._predict(swap(rows, anti))
        fixture[name] = [
            {"x": encode(row), "forward": float(p), "reverse": float(q), "symmetric": float(s)}
            for row, p, q, s in zip(rows, forward, reverse, fit.predict(rows), strict=True)
        ]
        print(f"{name}: {int(training.sum())} training Matches, {len(rows)} fixture rows, {params}")
    write_fixture(args.out / "parity.json", fixture)


if __name__ == "__main__":
    main()
