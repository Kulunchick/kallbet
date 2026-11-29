"""(a) Exact map score of a Bo3 / Bo5 series (SCORE_MVP.md).

Scorelines are oriented to the favourite (p_fav ≥ 0.5, p = out-of-sample `lgbm-ext`):
Bo3 classes `2-0, 2-1, 1-2, 0-2`, Bo5 `3-0, 3-1, 3-2, 2-3, 1-3, 0-3` (favourite's maps first).

Methods, each a probability over the classes and its argmax:
- `iid` (primary): per-map q from inverting the series formula, maps independent.
- `bucket`: empirical scoreline frequencies by favourite-strength bucket, walk-forward by Event.
- `multinomial`: multinomial logistic regression on logit p_fav and the `map_pool` features,
  walk-forward by Event (Bo3 only).
- `pick`: map-level pick-advantage model, own pick logit q + δ, opponent's logit q − δ, decider
  logit q; δ from earlier played maps and their vetoes, walk-forward (Bo3 only).
- `anchor_fav`: "anchor favourite 2-0 / 3-1" (point mass), `uniform`.
"""
from __future__ import annotations

import math

import numpy as np
import pandas as pd
from scipy.optimize import minimize_scalar
from sklearn.linear_model import LogisticRegression
from sklearn.preprocessing import StandardScaler

from . import evaluate, stats
from .score_mvp_data import map_pool_features, series_predictions, table
from .teams import team_key

CLASSES = {"bo3": ["2-0", "2-1", "1-2", "0-2"], "bo5": ["3-0", "3-1", "3-2", "2-3", "1-3", "0-3"]}
BUCKETS = [0.5, 0.55, 0.6, 0.65, 0.7, 0.8, 1.0001]
BUCKET_NAMES = ["50-55%", "55-60%", "60-65%", "65-70%", "70-80%", "80-100%"]
MIN_BUCKET = 30
CLIP = 1e-6


def sigmoid(x):
    return 1.0 / (1.0 + np.exp(-x))


def series_from_q(q, fmt):
    q = np.asarray(q, float)
    return q * q * (3 - 2 * q) if fmt == "bo3" else q ** 3 * (10 - 15 * q + 6 * q * q)


def invert(p, fmt, f=None):
    """Per-map q with f(q) = p (f increasing on [0, 1]), by bisection."""
    f = f or (lambda q: series_from_q(q, fmt))
    p = np.asarray(p, float)
    lo, hi = np.zeros_like(p), np.ones_like(p)
    for _ in range(60):
        mid = (lo + hi) / 2
        up = f(mid) < p
        lo, hi = np.where(up, mid, lo), np.where(up, hi, mid)
    return (lo + hi) / 2


def iid_probs(p_fav, fmt):
    q = invert(p_fav, fmt)
    r = 1 - q
    if fmt == "bo3":
        return np.stack([q * q, 2 * q * q * r, 2 * r * r * q, r * r], axis=1)
    return np.stack([q ** 3, 3 * q ** 3 * r, 6 * q ** 3 * r * r, 6 * r ** 3 * q * q, 3 * r ** 3 * q, r ** 3], axis=1)


def pick_probs(p_fav, delta):
    """Bo3 with a pick advantage δ (logit), base map logit L solved so P(favourite wins) = p_fav."""
    def parts(L):
        qa, qb, qd = sigmoid(L + delta), sigmoid(L - delta), sigmoid(L)
        two0 = qa * qb
        split = qa * (1 - qb) + (1 - qa) * qb
        return two0, split * qd, split * (1 - qd), (1 - qa) * (1 - qb)

    def win(q):
        L = np.log(np.clip(q, 1e-12, 1)) - np.log(np.clip(1 - q, 1e-12, 1))
        a, b, _, _ = parts(L)
        return a + b

    q = invert(p_fav, "bo3", win)
    L = np.log(q) - np.log(1 - q)
    return np.stack(parts(L), axis=1)


def rps(probs, actual):
    k = probs.shape[1]
    cp = np.cumsum(probs, axis=1)[:, :-1]
    co = np.cumsum(np.eye(k)[actual], axis=1)[:, :-1]
    return ((cp - co) ** 2).sum(axis=1) / (k - 1)


# ------------------------------------------------------------------ data

def group_of(row) -> str:
    if row["in_scope"] and not pd.isna(row["anchor_p"]):
        return "S/A scored"
    if row["is_qualifier"]:
        return "qualifier"
    if row["tier"] in ("s", "a"):
        return "S/A other"
    return "tier " + str(row["tier"]).upper()


def score_frame(log=print):
    """One row per Bo3/Bo5 Match with a valid map score and an out-of-sample p, favourite-oriented."""
    m, maps, hltv = table(log)
    sp = series_predictions(log=log)
    d = m.merge(sp[["match_id", "p", "p_source"]], on="match_id", how="left")
    d = d[~d["duplicate"] & d["format"].isin(["bo3", "bo5"])].copy()
    need = d["format"].map({"bo3": 2, "bo5": 3})
    wm = np.where(d["team_a_won"], d["maps_a"], d["maps_b"]).astype(float)
    lm = np.where(d["team_a_won"], d["maps_b"], d["maps_a"]).astype(float)
    d["valid_score"] = (wm == need) & (lm >= 0) & (lm < need)
    counts = {"bo3_bo5_matches": len(d), "invalid_score": int((~d["valid_score"]).sum()),
              "no_p": int((d["valid_score"] & d["p"].isna()).sum())}
    d = d[d["valid_score"] & d["p"].notna()].copy()
    d["fav_is_a"] = d["p"] >= 0.5
    d["p_fav"] = np.where(d["fav_is_a"], d["p"], 1 - d["p"])
    d["fav_maps"] = np.where(d["fav_is_a"], d["maps_a"], d["maps_b"]).astype(int)
    d["dog_maps"] = np.where(d["fav_is_a"], d["maps_b"], d["maps_a"]).astype(int)
    d["fav_won"] = d["fav_is_a"] == d["team_a_won"]
    d["score"] = d["fav_maps"].astype(str) + "-" + d["dog_maps"].astype(str)
    d["cls"] = [CLASSES[f].index(s) for f, s in zip(d["format"], d["score"])]
    d["group"] = d.apply(group_of, axis=1)
    d["bucket"] = np.clip(np.searchsorted(BUCKETS, d["p_fav"].to_numpy(), side="right") - 1, 0, len(BUCKET_NAMES) - 1)
    a = d["anchor_p"].to_numpy(float)
    d["anchor_fav_is_a"] = np.where(np.isnan(a), np.nan, a >= 0.5)
    mp = map_pool_features()
    d = d.merge(mp, on="match_id", how="left")
    return d.reset_index(drop=True), maps, hltv, counts


def pick_maps(m_maps: pd.DataFrame, records: pd.DataFrame, frame: pd.DataFrame) -> pd.DataFrame:
    """Played Bo3 maps that a team picked: match_id, picker_is_a, picker_won (table orientation)."""
    keys_of = frame.set_index("match_id")[["team_a_key", "team_b_key"]].to_dict("index")
    rows = []
    for mid, rec in zip(records["match_id"], records["rec"]):
        if mid not in keys_of or rec.get("format") != "bo3":
            continue
        ka, kb = keys_of[mid]["team_a_key"], keys_of[mid]["team_b_key"]
        names = {}
        for side, team in enumerate((rec.get("overall") or [])[:2]):
            names[team_key(team.get("team_name") or "")] = rec["keys"][side]
        for step in rec.get("veto") or []:
            if step.get("action") != "picked":
                continue
            k = team_key(step.get("team") or "")
            k = names.get(k, k)
            if k not in (ka, kb):
                continue
            rows.append({"match_id": mid, "map_name": step["map_name"], "picker_is_a": k == ka})
    picks = pd.DataFrame(rows)
    if not len(picks):
        return picks
    pm = picks.merge(m_maps[["match_id", "map_name", "a_won"]], on=["match_id", "map_name"], how="inner")
    pm["picker_won"] = pm["a_won"] == pm["picker_is_a"]
    return pm


# ------------------------------------------------------------------ walk-forward methods

def _history_masks(d: pd.DataFrame, events: dict):
    """For each evaluated Event: the boolean mask of rows of Events that ended before it began."""
    ended = d["event_id"].map(lambda e: events[int(e)].ended if events[int(e)].ended is not None else np.inf).to_numpy(float)
    out = {}
    for eid in d["event_id"].unique():
        out[int(eid)] = ended < events[int(eid)].begins
    return out


def bucket_probs(d, fmt, masks):
    k = len(CLASSES[fmt])
    P = np.full((len(d), k), np.nan)
    fallback = np.zeros(len(d), bool)
    is_fmt = (d["format"] == fmt).to_numpy()
    cls, bk = d["cls"].to_numpy(), d["bucket"].to_numpy()
    iid = iid_probs(d["p_fav"].to_numpy(), fmt) if is_fmt.any() else None
    for eid, hist in masks.items():
        te = is_fmt & (d["event_id"] == eid).to_numpy()
        if not te.any():
            continue
        h = hist & is_fmt
        if h.sum() < MIN_BUCKET:
            P[te] = iid[te]
            fallback[te] = True
            continue
        pooled = np.bincount(cls[h], minlength=k) + 0.5
        for b in np.unique(bk[te]):
            hb = h & (bk == b)
            c = np.bincount(cls[hb], minlength=k) + 0.5 if hb.sum() >= MIN_BUCKET else pooled
            P[te & (bk == b)] = c / c.sum()
    return P, fallback


MN_COLS = ["lp", "lp2", "mp_edge", "mp_series_logit", "mp_depth_diff", "mp_player_edge", "mp_vetoes_min", "mp_gap"]


def multinomial_features(d):
    s = np.where(d["fav_is_a"], 1.0, -1.0)
    lp = np.log(d["p_fav"]) - np.log(1 - d["p_fav"])
    out = pd.DataFrame({"lp": lp, "lp2": lp * lp})
    for c in ("mp_edge", "mp_series_logit", "mp_depth_diff", "mp_player_edge"):
        out[c] = s * d[c].fillna(0.0).to_numpy()
    out["mp_vetoes_min"] = d["mp_vetoes_min"].fillna(0.0).to_numpy()
    out["mp_gap"] = np.abs(out["mp_series_logit"] - lp)
    return out[MN_COLS].to_numpy(float)


def multinomial_probs(d, masks, min_train=200):
    X = multinomial_features(d)
    P = np.full((len(d), 4), np.nan)
    fallback = np.zeros(len(d), bool)
    is3 = (d["format"] == "bo3").to_numpy()
    cls = d["cls"].to_numpy()
    iid = iid_probs(d["p_fav"].to_numpy(), "bo3")
    cache = {}
    for eid, hist in masks.items():
        te = is3 & (d["event_id"] == eid).to_numpy()
        if not te.any():
            continue
        h = hist & is3
        if h.sum() < min_train or len(np.unique(cls[h])) < 4:
            P[te], fallback[te] = iid[te], True
            continue
        key = int(h.sum())
        if key not in cache:
            sc = StandardScaler().fit(X[h])
            lr = LogisticRegression(C=1.0, max_iter=2000).fit(sc.transform(X[h]), cls[h])
            cache[key] = (sc, lr)
        sc, lr = cache[key]
        P[te] = lr.predict_proba(sc.transform(X[te]))
    return P, fallback


def fit_delta(pm_hist: pd.DataFrame) -> float:
    """MLE of the pick advantage δ: P(picker wins its pick) = σ(logit q_picker + δ), q from iid."""
    if len(pm_hist) < 100:
        return 0.0
    L = pm_hist["L_picker"].to_numpy()
    y = pm_hist["picker_won"].to_numpy(float)

    def nll(dl):
        p = np.clip(sigmoid(L + dl), CLIP, 1 - CLIP)
        return -(y * np.log(p) + (1 - y) * np.log(1 - p)).sum()

    return float(minimize_scalar(nll, bounds=(-2, 2), method="bounded").x)


def pick_model_probs(d, pm, masks):
    """Pick-advantage probabilities and the δ used, per row (Bo3)."""
    P = np.full((len(d), 4), np.nan)
    deltas = np.full(len(d), np.nan)
    is3 = (d["format"] == "bo3").to_numpy()
    q_a = d.set_index("match_id").apply(lambda r: invert(np.array([r["p"]]), "bo3")[0] if r["format"] == "bo3" else np.nan, axis=1)
    pm = pm.copy()
    qa = pm["match_id"].map(q_a).to_numpy(float)
    q_picker = np.where(pm["picker_is_a"], qa, 1 - qa)
    pm["L_picker"] = np.log(q_picker) - np.log(1 - q_picker)
    pm = pm[np.isfinite(pm["L_picker"])]
    ev_of = dict(zip(d["match_id"], d["event_id"]))
    pm["event_id"] = pm["match_id"].map(ev_of)
    row_ev = d["event_id"].to_numpy()
    cache = {}
    for eid, hist in masks.items():
        te = is3 & (row_ev == eid)
        if not te.any():
            continue
        hist_matches = set(d.loc[hist, "match_id"])
        key = len(hist_matches)
        if key not in cache:
            cache[key] = fit_delta(pm[pm["match_id"].isin(hist_matches)])
        dl = cache[key]
        P[te] = pick_probs(d.loc[te, "p_fav"].to_numpy(), dl)
        deltas[te] = dl
    return P, deltas


def point_mass(idx, k):
    P = np.full((len(idx), k), CLIP)
    P[np.arange(len(idx)), idx] = 1.0
    return P / P.sum(axis=1, keepdims=True)


# ------------------------------------------------------------------ evaluation

def run(log=print) -> dict:
    d, maps, hltv, counts = score_frame(log)
    events = evaluate.event_infos(table(log)[0])
    masks = _history_masks(d, events)
    _, records = hltv
    out = {"counts": counts, "methods": {}}
    probs = {}
    for fmt in ("bo3", "bo5"):
        sel = (d["format"] == fmt).to_numpy()
        k = len(CLASSES[fmt])
        P = {"iid": iid_probs(d["p_fav"].to_numpy(), fmt)}
        P["bucket"], fb = bucket_probs(d, fmt, masks)
        out[f"{fmt}_bucket_fallback"] = int((fb & sel).sum())
        fav2 = 0 if fmt == "bo3" else 1  # "favourite 2-0" / "favourite 3-1"
        a_fav = d["anchor_fav_is_a"].to_numpy(float)
        same = a_fav == d["fav_is_a"].to_numpy(float)
        anchor_idx = np.where(same, fav2, k - 1 - fav2)
        P["anchor_fav"] = point_mass(anchor_idx, k)
        P["anchor_fav"][np.isnan(a_fav)] = np.nan
        P["uniform"] = np.full((len(d), k), 1.0 / k)
        if fmt == "bo3":
            P["multinomial"], fbm = multinomial_probs(d, masks)
            out["bo3_multinomial_fallback"] = int((fbm & sel).sum())
            pm = pick_maps(maps, records, d)
            P["pick"], deltas = pick_model_probs(d, pm, masks)
            out["pick_maps"] = len(pm)
            sa = sel & (d["group"] == "S/A scored").to_numpy()
            out["delta_range"] = [float(np.nanmin(deltas[sa])), float(np.nanmax(deltas[sa])), float(np.nanmean(deltas[sa]))]
            raw = pm["picker_won"].mean() if len(pm) else None
            out["picker_win_share_all"] = float(raw) if raw is not None else None
        else:
            P["fav_3-0"] = point_mass(np.zeros(len(d), int), k)
        probs[fmt] = {name: p[sel] for name, p in P.items()}
    out["frame"] = d
    out["probs"] = probs
    return out


def metrics(sub: pd.DataFrame, P: np.ndarray) -> dict:
    ok = ~np.isnan(P).any(axis=1)
    sub, P = sub[ok], P[ok]
    a = sub["cls"].to_numpy()
    pred = P.argmax(axis=1)
    hit = (pred == a).astype(float)
    ll = -np.log(np.clip(P[np.arange(len(a)), a], CLIP, 1))
    r = rps(P, a)
    k = P.shape[1]
    pred_fav = pred < k // 2
    right_winner = pred_fav == sub["fav_won"].to_numpy()
    ev = sub["event_id"].to_numpy()
    return {"n": int(len(sub)), "ev": ev, "hit": hit, "ll": ll, "rps": r, "pred": pred, "actual": a,
            "p_pred": P[np.arange(len(a)), pred], "right_winner": right_winner, "match_id": sub["match_id"].to_numpy()}


def boot(ev, x):
    b = stats.event_bootstrap(ev, x, 2000, 0.9, 33)
    return b


def paired(m1, m2, key):
    """Interval of mean(m1[key] − m2[key]) on the Matches both cover."""
    common, i1, i2 = np.intersect1d(m1["match_id"], m2["match_id"], return_indices=True)
    return boot(m1["ev"][i1], m1[key][i1] - m2[key][i2]), len(common)


def three_map_check(d: pd.DataFrame, P_iid, P_pick) -> list[dict]:
    """Bo3 share going to three maps by bucket: observed vs iid vs pick model."""
    rows = []
    for b, name in enumerate(BUCKET_NAMES):
        s = (d["bucket"] == b).to_numpy()
        if not s.any():
            continue
        obs = d["cls"].to_numpy()[s]
        three = np.isin(obs, [1, 2]).astype(float)
        rows.append({"bucket": name, "n": int(s.sum()), "observed": float(three.mean()),
                     "iid": float((P_iid[s][:, 1] + P_iid[s][:, 2]).mean()),
                     "pick": float(np.nanmean(P_pick[s][:, 1] + P_pick[s][:, 2])),
                     "fav_won": float(d["fav_won"].to_numpy()[s].mean()), "p_fav": float(d["p_fav"].to_numpy()[s].mean()),
                     "ci": boot(d["event_id"].to_numpy()[s], three)})
    return rows
