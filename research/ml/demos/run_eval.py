"""Evaluate the declared primary and the secondary configurations (see DEMOS.md, 'Primary declaration').

    python run_eval.py [--out DIR]

Walk-forward by Event: for every target Match the model is fitted on eligible Matches (demo features available for both
teams) whose finish is strictly before the first cutoff of the target's Event. Nothing is tuned on outcomes.
"""
from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path

import numpy as np
import pandas as pd

sys.path.insert(0, str(Path(__file__).resolve().parent))
import demofeat as D  # noqa: E402
from kbml import spa as SPA  # noqa: E402
from kbml import stats  # noqa: E402

PRIMARY = dict(N=6, half_life=60.0, lam=20.0, min_train=60, base="lgbm-ext",
               features=[f"d_{n}" for n in D.RATES] + [f"d_{n}" for n in D.RESULT_FEATURES])
SEED, RESAMPLES, LEVEL = 33, 2000, 0.9


def ece(p, y, bins=10):
    p, y = np.asarray(p, float), np.asarray(y, float)
    conf = np.where(p >= 0.5, p, 1 - p)
    hit = np.where(p >= 0.5, y, 1 - y)
    idx = np.minimum((conf * 5 - 2.5).astype(int), 4)  # 5 bins over 0.5..1.0
    tot = 0.0
    for b in range(5):
        k = idx == b
        if k.any():
            tot += k.mean() * abs(conf[k].mean() - hit[k].mean())
    return tot


def walk_forward(frame, feats, lam, min_train, base, eligible, min_events=None):
    """frame: one row per target Match with outcome, offset base, features, event_id, cutoff, finish. Returns probs (NaN = not fitted)."""
    out = np.full(len(frame), np.nan)
    ev_first = frame.groupby("event_id").cutoff.min()
    y = frame.team_a_won.to_numpy(float)
    off = D.logit(frame[base].to_numpy(float))
    X = frame[feats].to_numpy(float)
    fin = frame.known_finish.to_numpy(np.int64)
    elig = eligible.to_numpy()
    for ev, g in frame.groupby("event_id"):
        cut = ev_first[ev]
        tr = elig & (fin < cut)
        tgt = g.index[elig[g.index]]
        if tr.sum() < min_train or len(tgt) == 0:
            continue
        sd = X[tr].std(axis=0)
        sd[sd < 1e-9] = 1.0
        beta = D.fit_ridge_offset(X[tr] / sd, y[tr], off[tr], lam)
        out[tgt] = D.predict_ridge_offset(beta, X[tgt] / sd, off[tgt])
    return out


def metrics(p, y):
    p = np.clip(p, 1e-6, 1 - 1e-6)
    return dict(n=int(len(p)), log_loss=float(stats.log_loss(p, y.astype(bool)).mean()), brier=float(stats.brier(p, y.astype(bool)).mean()),
                accuracy=float(stats.correct(p, y.astype(bool)).mean()), ece=float(ece(p, y)))


def boot_diff(events, loss_base, loss_model):
    d = np.asarray(loss_base) - np.asarray(loss_model)  # positive = model better
    r = stats.event_bootstrap(events, d, RESAMPLES, LEVEL, SEED)
    return r


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=Path, default=Path(__file__).resolve().parent / "results")
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    m, preds, maps = D.load_core()
    t = m[m.match_id.isin(preds.match_id)][["match_id", "team_a_id", "team_b_id", "cutoff", "known_finish"]].merge(preds, on="match_id")
    t = t.sort_values("known_finish").reset_index(drop=True)
    if os.environ.get("KB_DRY"):  # smoke test only: outcomes are permuted, results are meaningless
        t["team_a_won"] = np.random.default_rng(1).permutation(t.team_a_won.to_numpy())
    rec = D.team_map_records(m)
    hist = D.team_results_history(m, maps)
    resf = D.result_features(t, hist)
    t = t.merge(resf, on="match_id")
    cache = {}

    def demo_frame(hl):
        if hl not in cache:
            f = D.demo_features(t[["match_id", "team_a_id", "team_b_id", "cutoff"]], rec, half_life_days=hl)
            cache[hl] = t.merge(f, on="match_id").reset_index(drop=True)
        return cache[hl]

    def run(name, N, hl, lam, feats, base, min_train=PRIMARY["min_train"]):
        fr = demo_frame(hl)
        elig = (fr.n_maps_a >= N) & (fr.n_maps_b >= N)
        p = walk_forward(fr, feats, lam, min_train, base, elig)
        return fr, p

    P = PRIMARY
    fr, p = run("primary", P["N"], P["half_life"], P["lam"], P["features"], P["base"])
    ok = ~np.isnan(p)
    y = fr.team_a_won.to_numpy(float)
    ev = fr.event_id.to_numpy()
    res = {"primary": P, "eligible": int(((fr.n_maps_a >= P["N"]) & (fr.n_maps_b >= P["N"])).sum()), "evaluated": int(ok.sum()),
           "events": int(len(np.unique(ev[ok])))}
    base_cols = {"lgbm-ext": "lgbm-ext", "logreg-ext": "logreg-ext", "anchor": "anchor"}
    res["metrics"] = {"primary": metrics(p[ok], y[ok])}
    for k, c in base_cols.items():
        res["metrics"][k] = metrics(fr[c].to_numpy(float)[ok], y[ok])
    Lm = stats.log_loss(np.clip(p[ok], 1e-6, 1 - 1e-6), y[ok].astype(bool))
    for k, c in base_cols.items():
        Lb = stats.log_loss(np.clip(fr[c].to_numpy(float)[ok], 1e-6, 1 - 1e-6), y[ok].astype(bool))
        res.setdefault("log_loss_gain_vs", {})[k] = boot_diff(ev[ok], Lb, Lm)  # base - model: positive = primary better
    # secondary configurations on the SAME evaluated Matches
    secs = {}
    demo_f = [f"d_{n}" for n in D.RATES]
    fam = {f"only_{k}": [f"d_{n}" for n in v] for k, v in D.FAMILIES.items()}
    secs.update({k: (P["N"], P["half_life"], P["lam"], v, P["base"]) for k, v in fam.items()})
    secs["only_results_pressure"] = (P["N"], P["half_life"], P["lam"], [f"d_{n}" for n in D.RESULT_FEATURES], P["base"])
    secs["demo_features_only"] = (P["N"], P["half_life"], P["lam"], demo_f, P["base"])
    secs["recalibration_only"] = (P["N"], P["half_life"], P["lam"], [], P["base"])
    secs["lambda_5"] = (P["N"], P["half_life"], 5.0, P["features"], P["base"])
    secs["lambda_80"] = (P["N"], P["half_life"], 80.0, P["features"], P["base"])
    secs["half_life_30"] = (P["N"], 30.0, P["lam"], P["features"], P["base"])
    secs["half_life_120"] = (P["N"], 120.0, P["lam"], P["features"], P["base"])
    secs["offset_logreg_ext"] = (P["N"], P["half_life"], P["lam"], P["features"], "logreg-ext")
    sec_loss, sec_res = {}, {}
    Lbench = stats.log_loss(np.clip(fr[P["base"]].to_numpy(float)[ok], 1e-6, 1 - 1e-6), y[ok].astype(bool))
    for name, (N, hl, lam, feats, base) in secs.items():
        f2, p2 = run(name, N, hl, lam, feats, base)
        # same Matches as the primary (the offset-only models are fitted wherever the primary is)
        pp = p2[ok]
        if np.isnan(pp).any():
            sec_res[name] = {"note": f"{int(np.isnan(pp).sum())} Matches not fitted; dropped from SPA"}
            continue
        L2 = stats.log_loss(np.clip(pp, 1e-6, 1 - 1e-6), y[ok].astype(bool))
        sec_loss[name] = L2
        sec_res[name] = dict(metrics(pp, y[ok]), gain_vs_lgbm_ext=boot_diff(ev[ok], Lbench, L2))
    res["secondary"] = sec_res
    if "recalibration_only" in sec_loss:  # control: what the demo/pressure features add beyond recalibrating the offset
        res["primary_gain_vs_recalibration_only"] = boot_diff(ev[ok], sec_loss["recalibration_only"], Lm)
    res["spa_vs_lgbm_ext"] = SPA.spa(ev[ok], Lbench, sec_loss, RESAMPLES, SEED, 1 - LEVEL)
    res["spa_incl_primary"] = SPA.spa(ev[ok], Lbench, dict(sec_loss, primary=Lm), RESAMPLES, SEED, 1 - LEVEL)

    # separate pre-declared line: results-only pressure features over the full history (all scored Matches)
    t2 = t.copy()
    t2["n_maps_a"] = 99
    t2["n_maps_b"] = 99
    elig2 = pd.Series(True, index=t2.index)
    f2 = [f"d_{n}" for n in D.RESULT_FEATURES]
    p_full = walk_forward(t2, f2, 20.0, 150, "lgbm-ext", elig2)
    okf = ~np.isnan(p_full)
    yf = t2.team_a_won.to_numpy(float)
    L_full = stats.log_loss(np.clip(p_full[okf], 1e-6, 1 - 1e-6), yf[okf].astype(bool))
    L_base = stats.log_loss(np.clip(t2["lgbm-ext"].to_numpy(float)[okf], 1e-6, 1 - 1e-6), yf[okf].astype(bool))
    res["results_only_full_history"] = dict(config=dict(features=f2, lam=20.0, min_train=150, base="lgbm-ext"), n=int(okf.sum()),
                                            events=int(t2.event_id[okf].nunique()), model=metrics(p_full[okf], yf[okf]),
                                            lgbm_ext=metrics(t2["lgbm-ext"].to_numpy(float)[okf], yf[okf]),
                                            gain_vs_lgbm_ext=boot_diff(t2.event_id.to_numpy()[okf], L_base, L_full))
    # coefficient look (last fit on all eligible), for the write-up only
    elig = (fr.n_maps_a >= P["N"]) & (fr.n_maps_b >= P["N"])
    X = fr.loc[elig, P["features"]].to_numpy(float)
    sd = X.std(axis=0)
    beta = D.fit_ridge_offset(X / sd, fr.loc[elig, "team_a_won"].to_numpy(float), D.logit(fr.loc[elig, P["base"]].to_numpy(float)), P["lam"])
    res["final_fit_all_eligible_coefficients_per_sd"] = dict(zip(["intercept"] + P["features"], map(float, beta)))
    fr.assign(primary_p=p).to_parquet(a.out / "primary_predictions.parquet", index=False)
    (a.out / "results.json").write_text(json.dumps(res, indent=1, default=float))
    print(json.dumps({k: res[k] for k in ("eligible", "evaluated", "events", "metrics", "log_loss_gain_vs")}, indent=1, default=float))
    print("SPA", {k: res["spa_vs_lgbm_ext"][k] for k in ("p_consistent", "p_lower", "p_upper", "best", "best_mean_diff")})
    print("results-only", res["results_only_full_history"]["n"], res["results_only_full_history"]["gain_vs_lgbm_ext"])


if __name__ == "__main__":
    main()
