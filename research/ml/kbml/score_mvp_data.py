"""Inputs of the exact-score and MVP study (SCORE_MVP.md), cached under `<cache>/score_mvp/`.

- `series_predictions()`: P(team A wins the series) out of sample for every non-duplicate Match of
  the extended table: the saved phase 4 `lgbm-ext` walk-forward predictions for the 2087 scored
  Matches, and the same procedure (LightGBM on `p3_all`, training blocks scope + S/A 2023-24 + B +
  C, never a qualifier, Events that ended before the Event began, inner walk-forward
  hyperparameters) re-run with every Match evaluated for the rest. Too little training (< 150
  Matches) leaves p missing.
- `potm_labels()`: the highlighted player of each saved HLTV match page (HLTV's "Player of the
  match" box, or "Top player in match").
- `player_series()`: one row per player and HLTV match: series kills, deaths, ADR, KAST, rating.

Every HLTV page or record is filtered to `started_at` before the holdout boundary (`SPEC_PUBLISHED`).
"""
from __future__ import annotations

import gzip
import re
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
import pandas as pd

from . import evaluate, features
from . import timeutil as T
from .forecaster import EXT, TRAIN_BLOCKS
from .models import MODELS
from .run import with_hltv
from .table import cache_dir, load_table

BOUNDARY = T.SPEC_PUBLISHED
AUDIT = EXT / "derived" / "rating-audit"
SIGNALS_PREDS = cache_dir(EXT) / "signals" / "preds.parquet"


def out_dir() -> Path:
    d = cache_dir(EXT) / "score_mvp"
    d.mkdir(parents=True, exist_ok=True)
    return d


def table(log=print):
    """(matches with HLTV columns, maps, (pre, records)) of the extended archive."""
    m, maps, _ = load_table(EXT, log=log)
    m, hltv = with_hltv(m, EXT)
    return m, maps, hltv


def _walk_forward_all(m: pd.DataFrame, X: pd.DataFrame, kinds: dict, model="lgbm", min_train=150, seed=33, log=print):
    """`evaluate.walk_forward` with every Match evaluated (same training and selection rules)."""
    cols = list(kinds)
    anti = np.array([kinds[c] == "anti" for c in cols])
    feats = X.loc[m["match_id"], cols].to_numpy(dtype=float)
    y = m["team_a_won"].to_numpy(dtype=float)
    events = evaluate.event_infos(m)
    ev = m["event_id"].to_numpy()
    trainable = ~m["is_qualifier"].to_numpy() & m["block"].isin(TRAIN_BLOCKS).to_numpy()
    evaluated = ~m["duplicate"].to_numpy() & m["team_a_won"].notna().to_numpy()
    cls = MODELS[model]
    order = sorted({int(e) for e in ev[evaluated]}, key=lambda e: (events[e].begins, e))
    out = np.full(len(m), np.nan)
    chosen, chosen_at = None, 0
    for k, eid in enumerate(order):
        E = events[eid]
        tr_ids = [e.id for e in events.values() if e.trains(E)]
        tr = trainable & np.isin(ev, tr_ids)
        te = evaluated & (ev == eid)
        if tr.sum() < min_train:
            continue
        if chosen is None or tr.sum() >= 1.25 * chosen_at:
            train_events = [events[i] for i in tr_ids]
            chosen = evaluate.select(cls, train_events, ev, tr, feats, y, anti, min_train, seed, None,
                                     m["in_scope"].to_numpy())
            chosen_at = tr.sum()
        fit = cls(anti, seed).fit(feats[tr], y[tr], chosen)
        out[te] = fit.predict(feats[te])
        if k % 50 == 0:
            log(f"  walk-forward: Event {k + 1}/{len(order)} ({int(tr.sum())} training Matches)")
    return out


def series_predictions(rebuild=False, log=print) -> pd.DataFrame:
    """match_id, p (lgbm-ext, out of sample), p_source ('phase4' | 'rerun'), anchor."""
    f = out_dir() / "series_p.parquet"
    if f.exists() and not rebuild:
        return pd.read_parquet(f)
    m, maps, hltv = table(log)
    groups = features.resolve("p3_all")
    X, kinds = features.compute(m, maps, groups, hltv)
    cols = {c: kinds[c] for g in features.SETS["p3_all"] for c in features.REGISTRY[g].columns}
    p = _walk_forward_all(m, X, cols, log=log)
    df = pd.DataFrame({"match_id": m["match_id"].to_numpy(), "p_rerun": p})
    saved = pd.read_parquet(SIGNALS_PREDS)[["match_id", "lgbm-ext", "anchor"]].rename(columns={"lgbm-ext": "p_phase4"})
    df = df.merge(saved, on="match_id", how="left")
    df["p"] = df["p_phase4"].fillna(df["p_rerun"])
    df["p_source"] = np.where(df["p_phase4"].notna(), "phase4", np.where(df["p_rerun"].notna(), "rerun", None))
    df.to_parquet(f, index=False)
    # The map-pool features (secondary multinomial) are cached with it.
    X[[c for c in features.REGISTRY["map_pool"].columns]].reset_index().to_parquet(out_dir() / "map_pool.parquet", index=False)
    return df


def map_pool_features() -> pd.DataFrame:
    return pd.read_parquet(out_dir() / "map_pool.parquet")


# ------------------------------------------------------------------ HLTV highlighted player

_POTM_HEAD = re.compile(r'<span class="headline">([^<]+)<span class="subtext">([^<]*)</span>')
_PLAYER = re.compile(r'href="/player/(\d+)/')
_VOTE = re.compile(r"won with ([\d.]+)% of the votes")


def parse_potm(text: str) -> dict | None:
    """The highlighted-player box of a match page: player id, kind ('vote' | 'top'), vote share."""
    i = text.find("potm-container")
    if i < 0:
        return None
    m = _PLAYER.search(text, i, i + 4000)
    if not m:
        return None
    heads = list(_POTM_HEAD.finditer(text, max(0, i - 1500), i))
    head, sub = (heads[-1].group(1).strip(), heads[-1].group(2)) if heads else ("", "")
    v = _VOTE.search(sub)
    kind = "vote" if head.lower().startswith("player of the match") else ("top" if head.lower().startswith("top player") else "other")
    return {"potm_id": int(m.group(1)), "potm_kind": kind, "potm_vote": float(v.group(1)) if v else None}


def _potm_file(path: str):
    try:
        return path, parse_potm(gzip.decompress(Path(path).read_bytes()).decode("utf-8"))
    except Exception:
        return path, None


def potm_labels(rebuild=False, log=print) -> pd.DataFrame:
    """hltv_match_id, potm_id, potm_kind, potm_vote for every saved page started before the boundary."""
    f = out_dir() / "potm.parquet"
    if f.exists() and not rebuild:
        return pd.read_parquet(f)
    pages = pd.read_parquet(AUDIT / "pages.parquet")[["match_id", "started_unix_ms"]]
    pages = pages[pages["started_unix_ms"] * 1000 < BOUNDARY]
    folder = EXT / "hltv" / "matches"
    paths = [str(folder / f"hltv-match-{i}.html.gz") for i in pages["match_id"]]
    paths = [p for p in paths if Path(p).exists()]
    log(f"reading the highlighted player of {len(paths)} HLTV pages ...")
    with ProcessPoolExecutor() as ex:
        got = dict(ex.map(_potm_file, paths, chunksize=32))
    rows = []
    for p, r in got.items():
        hid = int(re.search(r"hltv-match-(\d+)", p).group(1))
        rows.append({"hltv_match_id": hid, **(r or {"potm_id": None, "potm_kind": None, "potm_vote": None})})
    df = pd.DataFrame(rows)
    df["potm_id"] = df["potm_id"].astype("Int64")
    df.to_parquet(f, index=False)
    return df


# ------------------------------------------------------------------ player series stats

def player_series(rebuild=False) -> pd.DataFrame:
    """One row per (HLTV match, player): team_id, started (µs), rating, kills, deaths, adr, kast,
    rounds, maps (per-map stat rows); series totals (scope 'all', side 'all'), started before the boundary."""
    f = out_dir() / "player_series.parquet"
    if f.exists() and not rebuild:
        return pd.read_parquet(f)
    cols = ["match_id", "started_at", "scope", "side", "team_id", "player_id", "nickname", "rating_version",
            "map_rounds", "kills", "deaths", "adr", "kast_pct"]
    full = pd.read_parquet(AUDIT / "hltv_player_match_stats.parquet", columns=cols)
    per_map = full[(full["scope"] != "all") & (full["side"] == "all")]
    maps = per_map.groupby(["match_id", "player_id", "team_id"]).size().rename("maps").reset_index()
    s = full[(full["scope"] == "all") & (full["side"] == "all")].copy()
    s = s.merge(maps, on=["match_id", "player_id", "team_id"], how="left")
    s["maps"] = s["maps"].fillna(0).astype(int)  # maps with a per-map stat row (the tie rule)
    r = pd.read_parquet(AUDIT / "player_stats_all_columns.parquet", columns=["match_id", "scope", "side", "player_id", "team_id", "rating"])
    r = r[(r["scope"] == "all") & (r["side"] == "all")].drop(columns=["scope", "side"])
    r["rating"] = pd.to_numeric(r["rating"], errors="coerce")
    s = s.merge(r.drop_duplicates(["match_id", "player_id", "team_id"]), on=["match_id", "player_id", "team_id"], how="left")
    s["started"] = s["started_at"].map(T.parse).astype("int64")
    s = s[s["started"] < BOUNDARY].drop(columns=["scope", "side", "started_at"])
    s = s.rename(columns={"match_id": "hltv_match_id", "map_rounds": "rounds"})
    for c in ("kills", "deaths", "rounds"):
        s[c] = s[c].astype("float")
    s.to_parquet(f, index=False)
    return s


def main():
    import sys
    sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
    sp = series_predictions(rebuild=True)
    print(sp["p_source"].value_counts(dropna=False).to_dict())
    both = sp.dropna(subset=["p_phase4", "p_rerun"])
    print(f"phase 4 vs re-run on {len(both)} scored Matches: mean |Δp| {np.abs(both.p_phase4 - both.p_rerun).mean():.4f}, "
          f"same favourite {((both.p_phase4 >= .5) == (both.p_rerun >= .5)).mean():.3f}")
    pl = potm_labels(rebuild=True)
    print(f"{len(pl)} pages, {int(pl.potm_id.notna().sum())} with a highlighted player: {pl.potm_kind.value_counts().to_dict()}")
    ps = player_series(rebuild=True)
    print(f"{len(ps)} player-series rows, {ps.hltv_match_id.nunique()} HLTV matches, rating missing {ps.rating.isna().mean():.3%}")


if __name__ == "__main__":
    main()
