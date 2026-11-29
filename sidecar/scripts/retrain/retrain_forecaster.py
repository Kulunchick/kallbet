"""Retrain the sidecar's calibrated forecasters (ticket #71, spec #67 item 5).

Reads the training matrix the sidecar computes (`kallbet-ai feature-store dump`: every stored
finished Match before the cutoff with its p3_all / p3_rw features, label and Event; the Rust
feature code is the only feature code, so train and serve cannot disagree), fits the research
configurations and publishes each model into the models directory the live bot reads:

- `lgbm-ext`: LightGBM on p3_all; `logreg-ext`: L2 logistic regression on p3_rw
  (`kbml/models.py`, both orientations of every Match, symmetric prediction, seed 33).
- Training rows: blocks scope, sa_old, b, c (never a qualifier, never a row without a tier).
- Hyperparameters: the lab's inner walk-forward (`kbml/evaluate.py::select`) on the Events that
  ended before the cutoff, validated on in-scope Matches.
- Validation: walk-forward by Event over the last `--validation-events` in-scope Events (each one
  predicted by a fit on the Events that ended before it began, hyperparameters re-chosen as the
  lab does), log-loss against the anchor on the same Matches.
- Gate: a model is refused, and nothing of it is published, when its validation log-loss is
  above the anchor's, or above the previous published model's by more than `--margin`.

Publish: `<models>/<name>/<version>/<name>.json` (+ `<name>.txt`), the #65 metadata format plus
`variant`, `created_at`, `validation`; written under a dot-directory, every file and the directory
fsynced, then renamed into place (atomic), then the parent fsynced. Older versions beyond `--keep`
are removed. Exit status: 0 all published, 3 a model was refused, 1 an error.

  uv run --frozen --project sidecar/scripts/retrain python sidecar/scripts/retrain/retrain_forecaster.py \\
      --dump /path/dump.json --models /path/models
"""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import warnings
from pathlib import Path

import numpy as np

DUMP_FORMAT = "kallbet-training/1"
FORMAT_VERSION = 1
SEED = 33
TRAIN_BLOCKS = {"scope", "sa_old", "b", "c"}
CONFIGS = {"lgbm-ext": ("lgbm", "p3_all"), "logreg-ext": ("logreg", "p3_rw")}
REFUSED = 3


def log(*parts):
    print(*parts, file=sys.stderr, flush=True)


# ------------------------------------------------------------------ models (kbml/models.py)

def swap(x, anti):
    out = x.copy()
    out[:, anti] = -out[:, anti]
    return out


class Model:
    grid: list[dict] = []

    def __init__(self, anti, seed=SEED, jobs=4):
        self.anti, self.seed, self.jobs = anti, seed, jobs

    def fit(self, x, y, params):
        x, y = np.asarray(x, float), np.asarray(y, float)
        self._fit(np.vstack([x, swap(x, self.anti)]), np.concatenate([y, 1.0 - y]), params)
        return self

    def predict(self, x):
        x = np.asarray(x, float)
        return np.clip((self._predict(x) + 1.0 - self._predict(swap(x, self.anti))) / 2.0, 1e-6, 1 - 1e-6)


class LogReg(Model):
    grid = [{"C": 0.01}, {"C": 0.1}, {"C": 1.0}]

    def _fit(self, x, y, params):
        from sklearn.linear_model import LogisticRegression
        self.mu = x.mean(axis=0)
        self.mu[self.anti] = 0.0
        self.sd = x.std(axis=0)
        self.sd[self.sd < 1e-9] = 1.0
        self.m = LogisticRegression(C=params["C"], max_iter=2000)
        self.m.fit((x - self.mu) / self.sd, y.astype(int))

    def _predict(self, x):
        return self.m.predict_proba((x - self.mu) / self.sd)[:, 1]

    def export(self):
        return {"intercept": float(self.m.intercept_[0]), "coefficients": self.m.coef_[0].tolist(),
                "means": self.mu.tolist(), "scales": self.sd.tolist()}


class Lgbm(Model):
    grid = [
        {"num_leaves": 4, "n_estimators": 150, "learning_rate": 0.03, "min_child_samples": 40},
        {"num_leaves": 8, "n_estimators": 150, "learning_rate": 0.03, "min_child_samples": 40},
        {"num_leaves": 4, "n_estimators": 400, "learning_rate": 0.03, "min_child_samples": 40},
    ]

    def _fit(self, x, y, params):
        import lightgbm as lgb
        self.m = lgb.LGBMClassifier(subsample=0.8, subsample_freq=1, colsample_bytree=0.8, reg_lambda=1.0,
                                    random_state=self.seed, verbose=-1, n_jobs=self.jobs, **params)
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            self.m.fit(x, y.astype(int))

    def _predict(self, x):
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            return self.m.predict_proba(x)[:, 1]

    def model_text(self):
        return self.m.booster_.model_to_string().replace("\r\n", "\n")


MODELS = {"logreg": LogReg, "lgbm": Lgbm}


def log_loss(p, y):
    p = np.clip(np.asarray(p, float), 1e-6, 1 - 1e-6)
    return float(-(y * np.log(p) + (1 - y) * np.log(1 - p)).mean())


# ------------------------------------------------------------------ the dump

class Data:
    """The training matrix of one dump, as numpy arrays in dump row order."""

    def __init__(self, dump: dict):
        if dump.get("format") != DUMP_FORMAT:
            raise ValueError(f"unsupported dump format {dump.get('format')!r}, expected {DUMP_FORMAT}")
        rows = dump["rows"]
        self.cutoff = int(dump["cutoff"])
        self.columns = dump["columns"]
        self.antisymmetric = {k: np.array(v, bool) for k, v in dump["antisymmetric"].items()}
        self.match_id = np.array([r["match_id"] for r in rows], dtype=np.int64)
        self.event_id = np.array([r["event_id"] for r in rows], dtype=np.int64)
        self.block = np.array([r["block"] for r in rows], dtype=object)
        self.in_scope = np.array([r["in_scope"] for r in rows], bool)
        self.finished = np.array([r["finished_at"] for r in rows], dtype=np.int64)
        self.y = np.array([float(r["a_won"]) for r in rows])
        self.x = {}
        for name in ("p3_all", "p3_rw"):
            width = len(self.columns[name])
            m = np.array([[np.nan if v is None else v for v in r[name]] for r in rows], dtype=float)
            self.x[name] = m.reshape(len(rows), width)
        self.events = {}
        for r in rows:
            self.events.setdefault(r["event_id"], (r["event_begins"], r["event_ended"], r.get("event")))
        self.training = np.isin(self.block, list(TRAIN_BLOCKS)) & (self.finished < self.cutoff)
        all_ = self.columns["p3_all"]
        has = lambda c: self.x["p3_all"][:, all_.index(c)] > 0.5
        # Research: a Match is evaluated when it has an anchor (a market or a Valve estimate).
        self.has_anchor = has("has_market") | has("has_vrs")
        logit = self.x["p3_all"][:, all_.index("logit_anchor")]
        self.anchor = 1.0 / (1.0 + np.exp(-logit))


def run_dump(binary: str, db: str, cutoff: str | None, out: Path, threads: int | None):
    cmd = [binary, "feature-store", "dump", "--db", db, "--out", str(out)]
    if cutoff:
        cmd += ["--cutoff", cutoff]
    if threads:
        cmd += ["--threads", str(threads)]
    log("running", " ".join(cmd))
    subprocess.run(cmd, check=True)


def data_digest(columns, match_ids, x, y):
    """SHA-256 over the training data (as scripts/export_forecaster.py, #65)."""
    h = hashlib.sha256()
    h.update("\n".join(columns).encode() + b"\n")
    h.update(np.ascontiguousarray(match_ids, dtype="<i8").tobytes())
    h.update(np.ascontiguousarray(x, dtype="<f8").tobytes())
    h.update(np.ascontiguousarray(y, dtype="<f8").tobytes())
    return h.hexdigest()


# ------------------------------------------------------------------ walk-forward (kbml/evaluate.py)

class Event:
    def __init__(self, eid, begins, ended):
        self.id, self.begins, self.ended = eid, begins, ended

    def trains(self, other):
        return self.id != other.id and self.ended is not None and self.ended < other.begins


def select(cls, train_events, ev_of, tr, x, y, anti, min_train, target, jobs):
    """Inner walk-forward: validate on the latest ~30% of the training Events, fitting on the
    training Events that ended before the first of them began. Lowest validation log-loss wins."""
    grid = cls.grid
    evs = sorted(train_events, key=lambda e: (e.begins, e.id))
    n_val = max(3, math.ceil(0.3 * len(evs)))
    if len(evs) <= n_val:
        return grid[0]
    val = evs[-n_val:]
    first = min(e.begins for e in val)
    inner = [e for e in evs if e.ended is not None and e.ended < first and e not in val]
    itr = tr & np.isin(ev_of, [e.id for e in inner])
    iva = tr & np.isin(ev_of, [e.id for e in val])
    if (iva & target).sum() >= 50:
        iva &= target
    if itr.sum() < min_train or iva.sum() < 50:
        return grid[0]
    scores = [log_loss(cls(anti, SEED, jobs).fit(x[itr], y[itr], p).predict(x[iva]), y[iva]) for p in grid]
    return grid[int(np.argmin(scores))]


def events_of(data: Data) -> dict[int, Event]:
    return {eid: Event(eid, b, e) for eid, (b, e, _) in data.events.items()}


def validate(data: Data, model: str, fset: str, n_events: int, min_train: int, jobs: int) -> dict:
    """Walk-forward by Event over the last `n_events` evaluated Events."""
    cls, x, anti = MODELS[model], data.x[fset], data.antisymmetric[fset]
    events = events_of(data)
    evaluated = data.in_scope & data.has_anchor & (data.finished < data.cutoff)
    order = sorted({int(e) for e in data.event_id[evaluated]}, key=lambda e: (events[e].begins, e))[-n_events:]
    p_model, p_anchor, ys, used, fallback = [], [], [], [], 0
    chosen, chosen_at = None, 0
    for eid in order:
        target_event = events[eid]
        train_events = [e for e in events.values() if e.trains(target_event)]
        tr = data.training & np.isin(data.event_id, [e.id for e in train_events])
        te = evaluated & (data.event_id == eid)
        if tr.sum() < min_train:
            fallback += int(te.sum())
            continue
        if chosen is None or tr.sum() >= 1.25 * chosen_at:
            chosen = select(cls, train_events, data.event_id, tr, x, data.y, anti, min_train, data.in_scope, jobs)
            chosen_at = tr.sum()
        fit = cls(anti, SEED, jobs).fit(x[tr], data.y[tr], chosen)
        p_model.append(fit.predict(x[te]))
        p_anchor.append(data.anchor[te])
        ys.append(data.y[te])
        used.append(eid)
    if not used:
        return {"matches": 0, "events": 0, "fallback_matches": fallback, "log_loss": None,
                "anchor_log_loss": None, "accuracy": None, "anchor_accuracy": None}
    pm, pa, y = np.concatenate(p_model), np.concatenate(p_anchor), np.concatenate(ys)
    return {"matches": int(len(y)), "events": len(used), "fallback_matches": fallback,
            "log_loss": log_loss(pm, y), "anchor_log_loss": log_loss(pa, y),
            "accuracy": float(((pm >= 0.5) == (y > 0.5)).mean()),
            "anchor_accuracy": float(((pa >= 0.5) == (y > 0.5)).mean()),
            "first_event_begins": iso(min(events[e].begins for e in used))}


def gate(validation: dict, previous: dict | None, margin: float) -> str | None:
    """Why the new model must not be published, or None."""
    ll, anchor = validation.get("log_loss"), validation.get("anchor_log_loss")
    if ll is None:
        return "no validation Match could be predicted (too little training data)"
    if ll > anchor:
        return f"validation log-loss {ll:.5f} is worse than the anchor's {anchor:.5f}"
    prev = (previous or {}).get("validation", {}).get("log_loss")
    if prev is not None and ll > prev + margin:
        return f"validation log-loss {ll:.5f} is worse than the previous model's {prev:.5f} by more than {margin}"
    return None


# ------------------------------------------------------------------ publish

def iso(us: int) -> str:
    return dt.datetime.fromtimestamp(us / 1e6, dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ").replace(".000000Z", "Z")


def fsync_dir(path: Path):
    try:
        fd = os.open(path, os.O_RDONLY)
    except OSError:
        return  # Windows: a directory cannot be opened for fsync; the rename is still atomic.
    try:
        os.fsync(fd)
    except OSError:
        pass
    finally:
        os.close(fd)


def write_synced(path: Path, data: bytes):
    with open(path, "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())


def versions(models: Path, name: str) -> list[Path]:
    root = models / name
    if not root.is_dir():
        return []
    return sorted(p for p in root.iterdir() if p.is_dir() and not p.name.startswith("."))


def previous_metadata(models: Path, name: str) -> dict | None:
    """The newest published metadata that parses (the live loader checks the rest)."""
    candidates = [v / f"{name}.json" for v in reversed(versions(models, name))] + [models / f"{name}.json"]
    for path in candidates:
        try:
            meta = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if meta.get("name") == name:
            return meta
    return None


def publish(models: Path, name: str, metadata: dict, files: dict[str, bytes], keep: int) -> Path:
    root = models / name
    root.mkdir(parents=True, exist_ok=True)
    stamp = metadata["created_at"].replace("-", "").replace(":", "").split(".")[0].rstrip("Z") + "Z"
    version = f"{stamp}-{metadata['data_sha256'][:8]}"
    final = root / version
    if final.exists():
        raise FileExistsError(f"{final} already exists")
    tmp = Path(tempfile.mkdtemp(prefix=f".tmp-{version}-", dir=root))
    try:
        for file, data in files.items():
            write_synced(tmp / file, data)
        write_synced(tmp / f"{name}.json", (json.dumps(metadata, allow_nan=False, indent=2) + "\n").encode())
        fsync_dir(tmp)
        os.rename(tmp, final)
        fsync_dir(root)
    except BaseException:
        shutil.rmtree(tmp, ignore_errors=True)
        raise
    for old in versions(models, name)[:-keep] if keep > 0 else []:
        shutil.rmtree(old, ignore_errors=True)
    return final


# ------------------------------------------------------------------ main

def train(data: Data, name: str, args, created_at: str, source: dict) -> tuple[dict, dict[str, bytes], object]:
    model, fset = CONFIGS[name]
    cls, x, anti, columns = MODELS[model], data.x[fset], data.antisymmetric[fset], data.columns[fset]
    tr = data.training
    if tr.sum() < args.min_train:
        raise ValueError(f"{name}: {int(tr.sum())} training Matches, fewer than {args.min_train}")
    if model == "logreg" and not np.isfinite(x[tr]).all():
        raise ValueError(f"{name}: p3_rw has missing values in training rows")
    events = events_of(data)
    completed = [e for e in events.values() if e.ended is not None and e.ended < data.cutoff]
    params = select(cls, completed, data.event_id, tr, x, data.y, anti, args.min_train, data.in_scope, args.jobs)
    fit = cls(anti, SEED, args.jobs).fit(x[tr], data.y[tr], params)
    validation = validate(data, model, fset, args.validation_events, args.min_train, args.jobs)
    metadata = {
        "version": FORMAT_VERSION, "name": name, "variant": name, "cutoff": iso(data.cutoff),
        "created_at": created_at, "features": columns, "antisymmetric": anti.tolist(),
        "training_rows": int(tr.sum()),
        "data_sha256": data_digest(columns, data.match_id[tr], x[tr], data.y[tr]),
        "params": params, "validation": validation, "source": source,
    }
    files = {}
    if model == "lgbm":
        text = fit.model_text().encode()
        files[f"{name}.txt"] = text
        metadata["booster"] = f"{name}.txt"
        metadata["booster_sha256"] = hashlib.sha256(text).hexdigest()
    else:
        metadata.update(fit.export())
    return metadata, files, fit


def write_check(path: Path, data: Data, fits: dict, rows: int):
    """The models' own predictions (lightgbm / sklearn) on a spread of dump rows, for the Rust
    inference parity test."""
    out = {}
    for name, fit in fits.items():
        _, fset = CONFIGS[name]
        x = data.x[fset]
        pick = np.linspace(0, len(x) - 1, min(rows, len(x)), dtype=int)
        xs = x[pick]
        if name == "logreg-ext":
            ok = np.isfinite(xs).all(axis=1)
            xs, pick = xs[ok], pick[ok]
        forward = fit._predict(xs)
        reverse = fit._predict(swap(xs, fit.anti))
        out[name] = [{"match_id": int(data.match_id[i]), "x": [None if v != v else float(v) for v in row],
                      "forward": float(p), "reverse": float(q), "symmetric": float(s)}
                     for i, row, p, q, s in zip(pick, xs, forward, reverse, fit.predict(xs), strict=True)]
    path.write_text(json.dumps(out, allow_nan=False), encoding="utf-8")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--dump", type=Path, help="a dump written by `kallbet-ai feature-store dump`")
    source.add_argument("--db", help="the sidecar SQLite file: run the dump with --kallbet-ai first")
    parser.add_argument("--kallbet-ai", default="kallbet-ai", help="the sidecar binary (with --db)")
    parser.add_argument("--cutoff", help="RFC 3339 training cutoff for the dump (default: now)")
    parser.add_argument("--threads", type=int, help="feature threads of the dump")
    parser.add_argument("--models", required=True, type=Path, help="the models directory the bot reads")
    parser.add_argument("--variants", default="lgbm-ext,logreg-ext")
    parser.add_argument("--validation-events", type=int, default=30)
    parser.add_argument("--min-train", type=int, default=150)
    parser.add_argument("--margin", type=float, default=0.01,
                        help="allowed validation log-loss increase over the previous model")
    parser.add_argument("--keep", type=int, default=5, help="published versions kept per variant")
    parser.add_argument("--jobs", type=int, default=2, help="LightGBM threads")
    parser.add_argument("--check", type=Path, help="write the models' own predictions on dump rows here")
    parser.add_argument("--check-rows", type=int, default=60)
    parser.add_argument("--created-at", help=argparse.SUPPRESS)  # tests: a fixed publish time
    args = parser.parse_args(argv)
    if hasattr(os, "nice"):
        os.nice(max(0, 19 - os.nice(0)))
    names = [n for n in args.variants.split(",") if n]
    unknown = set(names) - set(CONFIGS)
    if unknown:
        parser.error(f"unknown variants {sorted(unknown)}")

    with tempfile.TemporaryDirectory() as tmp:
        dump_path = args.dump
        if dump_path is None:
            dump_path = Path(tmp) / "dump.json"
            run_dump(args.kallbet_ai, args.db, args.cutoff, dump_path, args.threads)
        raw = dump_path.read_bytes()
    data = Data(json.loads(raw))
    log(f"dump: {len(data.match_id)} Matches before {iso(data.cutoff)}, {int(data.training.sum())} training")
    import lightgbm
    import sklearn
    created_at = args.created_at or dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    source = {"job": "retrain_forecaster/1", "dump_sha256": hashlib.sha256(raw).hexdigest(),
              "lightgbm": lightgbm.__version__, "scikit_learn": sklearn.__version__, "numpy": np.__version__}
    status, fits = 0, {}
    for name in names:
        metadata, files, fit = train(data, name, args, created_at, source)
        fits[name] = fit
        v = metadata["validation"]
        log(f"{name}: {metadata['training_rows']} training Matches, params {metadata['params']}, validation {v}")
        why = gate(v, previous_metadata(args.models, name), args.margin)
        if why:
            log(f"{name}: REFUSED, not published: {why}")
            status = REFUSED
            continue
        path = publish(args.models, name, metadata, files, args.keep)
        log(f"{name}: published {path}")
    if args.check:
        write_check(args.check, data, fits, args.check_rows)
    return status


if __name__ == "__main__":
    sys.exit(main())
