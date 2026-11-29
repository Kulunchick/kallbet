"""Point-in-time demo features and results-only pressure features for the demo value test (DEMOS.md).

Inputs (read only):
  ML cache  D:/Projects/KallBet/target/ml-cache/research-archive-ext/  matches.parquet, maps.parquet, signals/preds.parquet
  demos     D:/Projects/KallBet/target/research-archive-ext/derived/demos/  demo_team_map_side.parquet,
            demo_team_map_situational.parquet, selection.tsv
The kbml package (stats, spa) is imported from the ml-signals worktree; nothing here reads the holdout: only Matches
of `preds.parquet` (the scored in-scope Matches, holdout already dropped) are targets, and history is limited to
Matches whose finish is strictly before the target's cutoff.
"""
from __future__ import annotations

import difflib
import re
import sys
from pathlib import Path

import numpy as np
import pandas as pd

KBML = Path("C:/Users/Mykola/orca/workspaces/KallBet/ml-signals/research/ml")
if str(KBML) not in sys.path:
    sys.path.insert(0, str(KBML))

CACHE = Path("D:/Projects/KallBet/target/ml-cache/research-archive-ext")
DEMOS = Path("D:/Projects/KallBet/target/research-archive-ext/derived/demos")
DAY_US = 86_400 * 1_000_000

# name -> (numerator column(s), denominator column(s), shrink pseudo-count k)
RATES = {
    "pistol":   (["pistol_wins"], ["pistol_rounds"], 12),
    "r2_win":   (["r2_after_pistol_win_won"], ["r2_after_pistol_win_opp"], 12),
    "anti_eco": (["r2_after_pistol_loss_won"], ["r2_after_pistol_loss_opp"], 12),
    "force":    (["force_v_full_wins"], ["force_v_full_rounds"], 15),
    "full":     (["full_v_full_wins"], ["full_v_full_rounds"], 60),
    "clutch1":  (["clu_1v1_w"], ["clu_1v1_n"], 8),
    "clutch2p": ([f"clu_1v{j}_w" for j in range(2, 6)], [f"clu_1v{j}_n" for j in range(2, 6)], 20),
    "disadv":   (["adv_4v5_w", "adv_3v5_w"], ["adv_4v5_n", "adv_3v5_n"], 25),
    "opening":  (["open_won_T", "open_won_CT"], ["open_won_T", "open_won_CT", "open_lost_T", "open_lost_CT"], 60),
    "pressure": (["p_map_point_for_wins", "p_map_point_against_wins"], ["p_map_point_for_rounds", "p_map_point_against_rounds"], 25),
}
FAMILIES = {
    "econ": ["pistol", "r2_win", "anti_eco", "force", "full"],
    "clutch": ["clutch1", "clutch2p", "disadv"],
    "opening": ["opening"],
    "pressure_rounds": ["pressure"],
}
RESULT_FEATURES = ["elim_wr", "decider_wr"]


def load_core():
    m = pd.read_parquet(CACHE / "matches.parquet")
    preds = pd.read_parquet(CACHE / "signals" / "preds.parquet")[["match_id", "event_id", "team_a_won", "anchor", "lgbm-ext", "logreg-ext"]]
    maps = pd.read_parquet(CACHE / "maps.parquet")
    return m, preds, maps


def logit(p):
    p = np.clip(np.asarray(p, float), 1e-6, 1 - 1e-6)
    return np.log(p / (1 - p))


# ------------------------------------------------------------------ demo team-map records

def team_map_records(m: pd.DataFrame) -> pd.DataFrame:
    """One row per (demo match, map, team): panda team id, finish time, numerator/denominator columns."""
    side = pd.read_parquet(DEMOS / "demo_team_map_side.parquet")
    side = side[side.side == "all"]
    sit = pd.read_parquet(DEMOS / "demo_team_map_situational.parquet")
    key = ["panda_id", "map_no", "team_label"]
    cols_s = sorted({c for n, d, _ in RATES.values() for c in n + d if c in side.columns})
    cols_t = sorted({c for n, d, _ in RATES.values() for c in n + d if c in sit.columns and c not in cols_s})
    r = side[key + ["series_team", "team_clan", "team_id_panda"] + cols_s].merge(sit[key + cols_t], on=key, validate="1:1")
    r["panda_id"] = r.panda_id.astype(int)
    sel = pd.read_csv(DEMOS / "selection.tsv", sep="\t", dtype=str).set_index("panda_id")
    # one team id per (match, series_team): resolved ids first, then clan-name similarity to the two panda teams
    ids = {}
    for pid, g in r.groupby("panda_id"):
        s = sel.loc[str(pid)]
        a, b = int(s.a_id), int(s.b_id)
        known = {}
        for st, gg in g.groupby("series_team"):
            v = gg.team_id_panda.dropna().astype(int).unique()
            if len(v) == 1 and int(v[0]) in (a, b):
                known[st] = int(v[0])
        if len(known) == 2 and known[1] != known[2]:
            ids[pid] = known
            continue
        if len(known) == 1:
            st, t = next(iter(known.items()))
            ids[pid] = {st: t, 3 - st: (b if t == a else a)}
            continue
        # no resolved team: assignment maximising name similarity (clan vs panda name)
        clan = {st: g[g.series_team == st].team_clan.dropna().iloc[0] if g[g.series_team == st].team_clan.notna().any() else "" for st in (1, 2)}
        sim = lambda c, n: difflib.SequenceMatcher(None, re.sub(r"\W", "", str(c).lower()), re.sub(r"\W", "", str(n).lower())).ratio()  # noqa: E731
        s1 = sim(clan[1], s.a_name) + sim(clan[2], s.b_name)
        s2 = sim(clan[1], s.b_name) + sim(clan[2], s.a_name)
        ids[pid] = {1: a, 2: b} if s1 >= s2 else {1: b, 2: a}
    r["team_id"] = [ids[p][st] for p, st in zip(r.panda_id, r.series_team)]
    fin = m.set_index("match_id")["known_finish"]
    r["finish"] = r.panda_id.map(fin)
    return r.dropna(subset=["finish"]).reset_index(drop=True)


def rate_arrays(r: pd.DataFrame):
    """num[rate], den[rate] arrays aligned with r."""
    num, den = {}, {}
    for name, (n, d, _) in RATES.items():
        num[name] = r[n].sum(axis=1).to_numpy(float)
        den[name] = r[d].sum(axis=1).to_numpy(float)
    return num, den


def demo_features(targets: pd.DataFrame, rec: pd.DataFrame, half_life_days: float = 60.0, ks: dict | None = None):
    """Per target Match (team_a_id, team_b_id, cutoff): difference (A - B) of the shrunk, decayed rates and the number
    of prior demo maps of each team. Only records whose Match finished strictly before the target's cutoff are used."""
    num, den = rate_arrays(rec)
    fin = rec.finish.to_numpy(np.int64)
    tid = rec.team_id.to_numpy(np.int64)
    by_team = {t: np.where(tid == t)[0] for t in np.unique(tid)}
    ks = {n: (ks or {}).get(n, v[2]) for n, v in RATES.items()}
    rows = []
    for t in targets.itertuples():
        cut = int(t.cutoff)
        prior = np.where(fin < cut)[0]
        pool = {n: (num[n][prior].sum() / den[n][prior].sum()) if den[n][prior].sum() > 0 else 0.5 for n in RATES}
        row = {"match_id": t.match_id}
        for side, team in (("a", t.team_a_id), ("b", t.team_b_id)):
            idx = by_team.get(int(team), np.array([], int))
            idx = idx[fin[idx] < cut]
            # one demo map = one record; weight by age of the Match
            w = 0.5 ** ((cut - fin[idx]) / DAY_US / half_life_days) if len(idx) else np.array([])
            row[f"n_maps_{side}"] = len(idx)
            for n in RATES:
                wn, wd = (w * num[n][idx]).sum(), (w * den[n][idx]).sum()
                row[f"{n}_{side}"] = (wn + ks[n] * pool[n]) / (wd + ks[n])
        rows.append(row)
    f = pd.DataFrame(rows)
    for n in RATES:
        f[f"d_{n}"] = f[f"{n}_a"] - f[f"{n}_b"]
    return f


# ------------------------------------------------------------------ results-only pressure features

def team_results_history(m: pd.DataFrame, maps: pd.DataFrame) -> pd.DataFrame:
    """Long table (team, finish, kind, win): kind 'elim' = the team's Match while facing elimination
    (Swiss: it already has 2 losses in the Stage; playoffs: any Match whose name has no 'upper'), kind 'decider' = the
    deciding map of a series that was level before it (needs the HLTV map list). Qualifiers excluded."""
    x = m[~m.is_qualifier & m.known_finish.notna()].sort_values(["stage_id", "known_finish"]).copy()
    rows = []
    losses = {}
    for r in x.itertuples():
        la = losses.get((r.stage_id, r.team_a_id), 0)
        lb = losses.get((r.stage_id, r.team_b_id), 0)
        if r.stage_kind == "swiss":
            ea, eb = la >= 2, lb >= 2
        elif r.stage_kind == "playoffs":
            ea = eb = "upper" not in str(r.name).lower()
        else:
            ea = eb = False
        if ea:
            rows.append((r.team_a_id, r.known_finish, "elim", bool(r.team_a_won)))
        if eb:
            rows.append((r.team_b_id, r.known_finish, "elim", not bool(r.team_a_won)))
        losses[(r.stage_id, r.team_a_id)] = la + (not r.team_a_won)
        losses[(r.stage_id, r.team_b_id)] = lb + bool(r.team_a_won)
    ids = m.set_index("match_id")[["team_a_id", "team_b_id"]]
    for mid, g in maps.sort_values("position").groupby("match_id"):
        if mid not in ids.index or len(g) < 3:
            continue
        a_prior = int(g.a_won.iloc[:-1].sum())
        b_prior = len(g) - 1 - a_prior
        if a_prior != b_prior:
            continue
        last = g.iloc[-1]
        ta, tb = ids.loc[mid]
        rows.append((ta, int(last.known_finish), "decider", bool(last.a_won)))
        rows.append((tb, int(last.known_finish), "decider", not bool(last.a_won)))
    return pd.DataFrame(rows, columns=["team", "finish", "kind", "win"])


def result_features(targets: pd.DataFrame, hist: pd.DataFrame, k: float = 10.0):
    out = []
    by = {kind: {t: g.sort_values("finish") for t, g in hist[hist.kind == kind].groupby("team")} for kind in ("elim", "decider")}
    pool = {}
    for kind, d in (("elim", "elim_wr"), ("decider", "decider_wr")):
        h = hist[hist.kind == kind].sort_values("finish")
        pool[kind] = (h.finish.to_numpy(), h.win.to_numpy(float).cumsum(), np.arange(1, len(h) + 1))
    for t in targets.itertuples():
        row = {"match_id": t.match_id}
        for kind, name in (("elim", "elim_wr"), ("decider", "decider_wr")):
            fin, cs, cn = pool[kind]
            j = np.searchsorted(fin, int(t.cutoff), side="left")
            p0 = cs[j - 1] / cn[j - 1] if j else 0.5
            vals = {}
            for side, team in (("a", t.team_a_id), ("b", t.team_b_id)):
                g = by[kind].get(team)
                if g is None:
                    n_, w_ = 0, 0.0
                else:
                    q = np.searchsorted(g.finish.to_numpy(), int(t.cutoff), side="left")
                    n_, w_ = q, g.win.to_numpy(float)[:q].sum()
                vals[side] = ((w_ + k * p0) / (n_ + k), n_)
            row[f"d_{name}"] = vals["a"][0] - vals["b"][0]
            row[f"n_{name}_a"], row[f"n_{name}_b"] = vals["a"][1], vals["b"][1]
        out.append(row)
    return pd.DataFrame(out)


# ------------------------------------------------------------------ model: ridge logistic regression with an offset

def fit_ridge_offset(X, y, offset, lam, iters=50):
    """argmin  -loglik(intercept + offset + X b) + lam/2 * |b|^2   (intercept unpenalised), Newton."""
    n, d = X.shape
    A = np.column_stack([np.ones(n), X])
    pen = np.diag([0.0] + [lam] * d)
    beta = np.zeros(d + 1)
    for _ in range(iters):
        z = A @ beta + offset
        p = 1 / (1 + np.exp(-z))
        g = A.T @ (p - y) + pen @ beta
        H = A.T @ (A * (p * (1 - p))[:, None]) + pen + 1e-9 * np.eye(d + 1)
        step = np.linalg.solve(H, g)
        beta -= step
        if np.abs(step).max() < 1e-8:
            break
    return beta


def predict_ridge_offset(beta, X, offset):
    z = np.column_stack([np.ones(len(X)), X]) @ beta + offset
    return 1 / (1 + np.exp(-z))
