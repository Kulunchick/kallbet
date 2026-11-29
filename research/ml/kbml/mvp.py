"""(b) Match MVP (SCORE_MVP.md).

Labels per HLTV match (ten players with series stats, five per team):
- `potm` (primary): the player in the page's highlighted-player box (HLTV "Player of the match",
  a user vote, or "Top player in match");
- `rating` (primary since the operator's decision, SCORE_MVP.md (b′)): highest series rating
  (Rating 2.0 until 2023-10-08, 3.0 from 2023-10-16), ties: more maps played, higher ADR, higher
  kills − deaths, lower player id;
- `adr` (date-stable secondary): highest ADR, ties: maps played, kills − deaths, rating, player id;
- `kd`: highest kills − deaths, ties: maps played, ADR, player id.

Candidates: `prev` (primary) = each team's five in its previous HLTV match finished before the
cutoff (fallback: the page lineup); `page` = the lineup listed on the saved page.

Model: P(MVP = i on T) = [p_T·r + (1 − p_T)(1 − r)] × softmax over T's candidates of w·f(i), w by a
conditional logit on earlier labelled Matches (walk-forward by Event), r = earlier share of MVPs on
the winning team. f: decayed rating, ADR, kills − deaths per round, log matches in 180 days, AWP
pill, earlier share as MVP (same label), no-history and stand-in flags.
"""
from __future__ import annotations

from bisect import bisect_left
from collections import defaultdict

import numpy as np
import pandas as pd
from scipy.optimize import minimize

from . import evaluate, stats
from . import timeutil as T
from .score import group_of
from .score_mvp_data import player_series, potm_labels, series_predictions, table

LABELS = ["potm", "rating", "adr", "kd"]
FEATS = ["rating", "adr", "kdpr", "n180", "awp", "mvp_share", "nohist", "standin"]
HALF_LIFE = 120.0
UNLINKED_FINISH = 12 * T.HOUR
LABEL_DELAY = {"potm": T.DAY, "rating": 0, "adr": 0, "kd": 0}  # the vote needs time to settle


RATING_ORDER = ["rating", "maps", "adr", "kd", "player_id"]
ADR_ORDER = ["adr", "maps", "kd", "rating", "player_id"]


def tie_step(g: pd.DataFrame) -> str:
    """Which key of the rating tie rule settled the label: 'none' (no tie), 'maps', 'adr', 'kd', 'id'."""
    cur = g[g["rating"] == g["rating"].max()]
    if len(cur) == 1:
        return "none"
    for key in ("maps", "adr", "kd"):
        cur = cur[cur[key] == cur[key].max()]
        if len(cur) == 1:
            return key
    return "id"


def tie_stats(rows, group) -> dict:
    sel = [r for r in rows if r["group"] == group and r["labels"]["rating"] is not None]
    steps = pd.Series([r["tie_step"] for r in sel]).value_counts().to_dict()
    vers = pd.Series([r["rating_version"] for r in sel]).value_counts().to_dict()
    return {"n": len(sel), "tied": len(sel) - steps.get("none", 0), "by_maps": steps.get("maps", 0),
            "by_adr": steps.get("adr", 0), "by_kd": steps.get("kd", 0), "by_id": steps.get("id", 0),
            "versions": {f"Rating {k}": int(v) for k, v in vers.items()}}


def _top(g: pd.DataFrame, keys):
    return int(g.sort_values(keys, ascending=[False] * (len(keys) - 1) + [True]).iloc[0]["player_id"])


def hltv_matches(ps: pd.DataFrame, m: pd.DataFrame, potm: pd.DataFrame) -> pd.DataFrame:
    """Per HLTV match with exactly two teams of five: finish proxy, team ids, and the four labels."""
    ps = ps.copy()
    ps["kd"] = ps["kills"] - ps["deaths"]
    size = ps.groupby("hltv_match_id").agg(n=("player_id", "size"), teams=("team_id", "nunique"))
    per_team = ps.groupby(["hltv_match_id", "team_id"]).size().unstack(fill_value=0)
    ok = size[(size.n == 10) & (size.teams == 2)].index
    ok = [i for i in ok if sorted(per_team.loc[i][per_team.loc[i] > 0].tolist()) == [5, 5]]
    ps = ps[ps["hltv_match_id"].isin(ok)]
    rows = []
    potm_of = potm.dropna(subset=["potm_id"]).set_index("hltv_match_id")
    for hid, g in ps.groupby("hltv_match_id"):
        r = {"hltv_match_id": int(hid), "started": int(g["started"].iloc[0])}
        pids = set(g["player_id"])
        if hid in potm_of.index and int(potm_of.loc[hid, "potm_id"]) in pids:
            r["potm"] = int(potm_of.loc[hid, "potm_id"])
            r["potm_kind"] = potm_of.loc[hid, "potm_kind"]
        else:
            r["potm"], r["potm_kind"] = None, None
        r["rating"] = _top(g, RATING_ORDER) if g["rating"].notna().all() else None
        r["adr"] = _top(g, ADR_ORDER) if g["adr"].notna().all() else None
        r["kd"] = _top(g, ["kd", "maps", "adr", "player_id"]) if g["kd"].notna().all() else None
        r["rating_version"] = g["rating_version"].iloc[0]
        r["tie_step"] = tie_step(g)
        rows.append(r)
    h = pd.DataFrame(rows)
    fin = m.dropna(subset=["hltv_match_id"]).drop_duplicates("hltv_match_id").set_index("hltv_match_id")["known_finish"]
    h["finish"] = h["hltv_match_id"].map(fin).astype("float")
    h["finish"] = h["finish"].fillna(h["started"] + UNLINKED_FINISH).astype("int64")
    for lab in LABELS:
        h[lab] = h[lab].astype("Int64")
    return h, ps


class History:
    """Per player and per team, everything known strictly before a cutoff."""

    def __init__(self, ps: pd.DataFrame, h: pd.DataFrame):
        fin = dict(zip(h["hltv_match_id"], h["finish"]))
        lab = h.set_index("hltv_match_id")[LABELS]
        ps = ps.assign(finish=ps["hltv_match_id"].map(fin)).sort_values(["finish", "hltv_match_id"])
        self.p = {}
        for pid, g in ps.groupby("player_id", sort=False):
            hid = g["hltv_match_id"].to_numpy()
            rounds = g["rounds"].to_numpy(float)
            d = {"finish": g["finish"].to_numpy(np.int64), "started": g["started"].to_numpy(np.int64),
                 "rating": g["rating"].to_numpy(float), "adr": g["adr"].to_numpy(float),
                 "kdpr": np.where(rounds > 0, (g["kills"] - g["deaths"]).to_numpy(float) / np.maximum(rounds, 1), np.nan)}
            for L in LABELS:
                v = lab.loc[hid, L].to_numpy(dtype=object)
                d["is_" + L] = np.array([np.nan if x is None or pd.isna(x) else float(int(x) == pid) for x in v])
            self.p[int(pid)] = d
        self.t = defaultdict(list)
        for (hid, tid), g in ps.groupby(["hltv_match_id", "team_id"]):
            self.t[int(tid)].append((int(fin[hid]), int(hid), sorted(int(x) for x in g["player_id"])))
        for v in self.t.values():
            v.sort()
        self.t_fin = {k: [x[0] for x in v] for k, v in self.t.items()}

    def previous_five(self, team_id, cutoff):
        v = self.t.get(int(team_id))
        if not v:
            return None
        i = bisect_left(self.t_fin[int(team_id)], cutoff) - 1
        return v[i][2] if i >= 0 else None

    def features(self, pid, cutoff, awp=False, standin=False) -> dict:
        d = self.p.get(int(pid))
        out = {"rating": 1.0, "adr": 7.5, "kdpr": 0.0, "n180": 0.0, "awp": float(awp), "nohist": 1.0,
               "standin": float(standin), **{"mvp_share_" + L: 0.1 for L in LABELS}}
        if d is None:
            return out
        i = int(np.searchsorted(d["finish"], cutoff, side="left"))
        if i == 0:
            return out
        age = np.maximum(cutoff - d["started"][:i], 0) / T.DAY
        w = 0.5 ** (age / HALF_LIFE)

        def dec(x, prior, k=2.0):
            ok = ~np.isnan(x)
            return float(((w[ok] * x[ok]).sum() + k * prior) / (w[ok].sum() + k))

        out.update({"rating": dec(d["rating"][:i], 1.0), "adr": dec(d["adr"][:i], 75.0) / 10.0,
                    "kdpr": dec(d["kdpr"][:i], 0.0) * 10.0, "n180": float(np.log1p((age < 180).sum())), "nohist": 0.0})
        for L in LABELS:
            j = int(np.searchsorted(d["finish"], cutoff - LABEL_DELAY[L], side="left"))
            x = d["is_" + L][:j]
            ww = w[:j]
            ok = ~np.isnan(x)
            out["mvp_share_" + L] = float(((ww[ok] * x[ok]).sum() + 3 * 0.1) / (ww[ok].sum() + 3))
        return out


def _orient(row, pre, rec):
    """HLTV team ids of (table team A, table team B)."""
    if pre and pre.get("page_team_ids") and None not in pre["page_team_ids"]:
        return pre["page_team_ids"]
    if rec is None:
        return None
    ids, keys = rec["team_ids"], rec["keys"]
    if keys[0] == row.team_a_key or keys[1] == row.team_b_key:
        return ids
    if keys[1] == row.team_a_key or keys[0] == row.team_b_key:
        return [ids[1], ids[0]]
    return None


def build_rows(log=print):
    """One row per evaluable table Match: candidates (prev, page) with features, actual fives, labels."""
    m, _, (pre, records) = table(log)
    sp = series_predictions(log=log)
    m = m.merge(sp[["match_id", "p"]], on="match_id", how="left")
    ps = player_series()
    potm = potm_labels()
    h, ps = hltv_matches(ps, m, potm)
    hist = History(ps, h)
    hrow = h.set_index("hltv_match_id")
    team_of = ps.groupby(["hltv_match_id", "team_id"])["player_id"].apply(lambda s: sorted(int(x) for x in s))
    rec_of = dict(zip(records["match_id"], records["rec"])) if len(records) else {}
    rows, skipped = [], defaultdict(int)
    linked = m[~m["duplicate"] & m["hltv_match_id"].notna()]
    for r in linked.itertuples(index=False):
        hid = int(r.hltv_match_id)
        if hid not in hrow.index:
            skipped["no ten-player series stats"] += 1
            continue
        if pd.isna(r.p):
            skipped["no series p"] += 1
            continue
        pg = pre.get(int(r.match_id))
        ids = _orient(r, pg, rec_of.get(int(r.match_id)))
        if ids is None or (hid, ids[0]) not in team_of.index or (hid, ids[1]) not in team_of.index:
            skipped["teams not matched"] += 1
            continue
        actual = [team_of[(hid, ids[0])], team_of[(hid, ids[1])]]
        page = pg["lineups"] if pg and len(pg.get("lineups") or []) == 2 and all(len(x) == 5 for x in pg["lineups"]) else None
        info = {}
        if page:
            for side in page:
                for p in side:
                    info[p["id"]] = (p["awp"], p["standin"])
        cut = int(r.cutoff)
        prev, prev_src = [], []
        for s in (0, 1):
            five = hist.previous_five(ids[s], cut)
            if five is None or len(five) != 5:
                five = [p["id"] for p in page[s]] if page else None
                prev_src.append("page" if five else "none")
            else:
                prev_src.append("prev")
            prev.append(five)
        if prev[0] is None or prev[1] is None:
            skipped["no candidates"] += 1
            continue
        cand = {"prev": prev, "page": [[p["id"] for p in page[0]], [p["id"] for p in page[1]]] if page else None}
        allp = {p for c in cand.values() if c for side in c for p in side}
        feats = {p: hist.features(p, cut, *info.get(p, (False, False))) for p in allp}
        lab = {L: (None if pd.isna(hrow.loc[hid, L]) else int(hrow.loc[hid, L])) for L in LABELS}
        rows.append({"match_id": int(r.match_id), "event_id": int(r.event_id), "format": r.format, "tier": r.tier,
                     "group": group_of({"in_scope": r.in_scope, "anchor_p": r.anchor_p, "is_qualifier": r.is_qualifier,
                                        "tier": r.tier}),
                     "p_a": float(r.p), "a_won": bool(r.team_a_won), "actual": actual, "cand": cand,
                     "prev_src": prev_src, "feats": feats, "labels": lab, "potm_kind": hrow.loc[hid, "potm_kind"],
                     "tie_step": hrow.loc[hid, "tie_step"], "rating_version": hrow.loc[hid, "rating_version"]})
    log(f"MVP rows: {len(rows)}; skipped {dict(skipped)}")
    return rows, dict(skipped)


# ------------------------------------------------------------------ conditional logit

def _design(rows, label, cand_key):
    """Choice sets: one per (row, team) whose candidates contain the label. (F, mask, chosen, idx)."""
    F, M, C, idx = [], [], [], []
    for k, r in enumerate(rows):
        y = r["labels"][label]
        c = r["cand"][cand_key]
        if y is None or c is None:
            continue
        for s in (0, 1):
            if y in c[s]:
                F.append([[_fvec(r["feats"][p], label)] for p in c[s]])
                C.append(c[s].index(y))
                idx.append(k)
    if not F:
        return None
    F = np.array([[x[0] for x in f] for f in F], float)
    return F, np.ones(F.shape[:2], bool), np.array(C), np.array(idx)


def _fvec(f, label):
    return [f["rating"], f["adr"], f["kdpr"], f["n180"], f["awp"], f["mvp_share_" + label], f["nohist"], f["standin"]]


class CondLogit:
    def __init__(self, l2=1.0):
        self.l2 = l2

    def fit(self, F, chosen):
        n, k, d = F.shape
        flat = F.reshape(-1, d)
        self.mu, self.sd = flat.mean(0), flat.std(0)
        self.sd[self.sd < 1e-9] = 1.0
        Z = (F - self.mu) / self.sd
        rows = np.arange(n)

        def f(w):
            s = Z @ w
            s = s - s.max(axis=1, keepdims=True)
            e = np.exp(s)
            P = e / e.sum(axis=1, keepdims=True)
            nll = -(np.log(P[rows, chosen] + 1e-300)).sum() + 0.5 * self.l2 * (w @ w)
            g = -(Z[rows, chosen] - (P[..., None] * Z).sum(axis=1)).sum(axis=0) + self.l2 * w
            return nll, g

        self.w = minimize(f, np.zeros(d), jac=True, method="L-BFGS-B").x
        return self

    def scores(self, F):
        return ((np.asarray(F, float) - self.mu) / self.sd) @ self.w


def _softmax(x):
    e = np.exp(x - x.max())
    return e / e.sum()


def predict_row(r, label, cand_key, model, share_winner):
    """Candidates (flat, A then B) and their P(MVP)."""
    c = r["cand"][cand_key]
    pa = r["p_a"]
    mass_a = pa * share_winner + (1 - pa) * (1 - share_winner)
    out_p, out_id = [], []
    for s, mass in ((0, mass_a), (1, 1 - mass_a)):
        F = np.array([_fvec(r["feats"][p], label) for p in c[s]], float)
        sm = _softmax(model.scores(F) if model is not None else 10.0 * F[:, 0])  # unfitted: by decayed rating
        out_p += list(mass * sm)
        out_id += list(c[s])
    return np.array(out_id), np.array(out_p)


def evaluate_label(rows, label, cand_key, log=print):
    """Walk-forward per Event: model and baselines, per evaluated row."""
    m, _, _ = table(log)
    events = evaluate.event_infos(m)
    has = [k for k, r in enumerate(rows) if r["labels"][label] is not None and r["cand"][cand_key] is not None]
    ev_ids = sorted({rows[k]["event_id"] for k in has}, key=lambda e: (events[e].begins, e))
    ended = np.array([events[r["event_id"]].ended if events[r["event_id"]].ended is not None else np.inf for r in rows], float)
    out = []
    cache = {}
    for eid in ev_ids:
        E = events[eid]
        tr = [k for k in has if ended[k] < E.begins]
        key = len(tr)
        if key not in cache:
            sub = [rows[k] for k in tr]
            des = _design(sub, label, cand_key) if len(sub) >= 200 else None
            model = CondLogit().fit(des[0], des[2]) if des is not None else None
            on_win = [((r["labels"][label] in r["actual"][0]) == r["a_won"]) for r in sub
                      if r["labels"][label] in r["actual"][0] + r["actual"][1]]
            share = (sum(on_win) + 1) / (len(on_win) + 2) if on_win else 0.5
            cache[key] = (model, share, len(sub))
        model, share, ntr = cache[key]
        for k in has:
            r = rows[k]
            if r["event_id"] != eid:
                continue
            y = r["labels"][label]
            ids, P = predict_row(r, label, cand_key, model, share)
            order = np.argsort(-P, kind="stable")
            c = r["cand"][cand_key]
            rat = np.array([r["feats"][p]["rating"] for p in ids])
            fav = 0 if r["p_a"] >= 0.5 else 1
            fav_ids = np.array(c[fav])
            fav_rat = np.array([r["feats"][p]["rating"] for p in fav_ids])
            ro = np.argsort(-rat, kind="stable")
            fo = np.argsort(-fav_rat, kind="stable")
            in_cand = y in ids
            winner_side = 0 if r["a_won"] else 1
            out.append({
                "match_id": r["match_id"], "event_id": r["event_id"], "group": r["group"], "format": r["format"],
                "fitted": model is not None, "train_rows": ntr, "share_winner": share,
                "in_cand": in_cand, "on_winner": y in r["actual"][winner_side], "fav_won": fav == winner_side,
                "model_top1": float(ids[order[0]] == y), "model_top3": float(y in ids[order[:3]]),
                "model_p1": float(P[order[0]]), "model_p_true": float(P[ids == y].sum()) if in_cand else 0.0,
                "model_pick_on_fav": bool(ids[order[0]] in fav_ids),
                "rat_top1": float(ids[ro[0]] == y), "rat_top3": float(y in ids[ro[:3]]),
                "ratfav_top1": float(fav_ids[fo[0]] == y), "ratfav_top3": float(y in fav_ids[fo[:3]]),
                "uniform_top1": float(in_cand) / len(ids), "uniform_top3": 3 * float(in_cand) / len(ids),
            })
    return pd.DataFrame(out)


def lineup_stats(rows) -> dict:
    """How often the candidate fives differ from the five who played."""
    out = {}
    for key in ("prev", "page"):
        n = diff_any = team_diff = teams = 0
        for r in rows:
            c = r["cand"][key]
            if c is None:
                continue
            n += 1
            d = [set(c[s]) != set(r["actual"][s]) for s in (0, 1)]
            diff_any += any(d)
            team_diff += sum(d)
            teams += 2
        out[key] = {"matches": n, "match_differs": diff_any / max(n, 1), "team_differs": team_diff / max(teams, 1)}
    src = [s for r in rows for s in r["prev_src"]]
    out["prev_fallback_to_page"] = src.count("page") / max(len(src), 1)
    return out


def summarize(df: pd.DataFrame, col: str):
    if not len(df):
        return None
    return stats.event_bootstrap(df["event_id"].to_numpy(), df[col].to_numpy(float), 2000, 0.9, 33)


def paired(df, a, b):
    return stats.event_bootstrap(df["event_id"].to_numpy(), (df[a] - df[b]).to_numpy(float), 2000, 0.9, 33)
