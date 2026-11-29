#!/usr/bin/env python3
"""Select the demo run: tier S/A, no RMR/qualifier, finished, scheduled 2025-11-01 .. 2026-11-25 (UTC, nothing later: Holdout).
Newest first. Writes <out>/selection.tsv (with the match's linked HLTV id/demo id) and <out>/missing_link.tsv (in window, no demo)."""
import argparse, os
import pandas as pd

ap = argparse.ArgumentParser()
ap.add_argument("--recovery", default="D:/Projects/KallBet/target/research-archive-ext/derived/recovery")
ap.add_argument("--out", default="D:/Projects/KallBet/target/research-archive-ext/derived/demos")
ap.add_argument("--from-date", default="2025-11-01")
ap.add_argument("--until-exclusive", default="2026-11-26")
a = ap.parse_args()
pm = pd.read_parquet(os.path.join(a.recovery, "panda_matches.parquet"))
meta = pd.read_parquet(os.path.join(a.recovery, "pages_meta.parquet"))
x = pm[pm.tier.isin(["s", "a"])].copy()
x["event"] = (x.league + " " + x.serie).str.lower()
x = x[~x.event.str.contains("rmr|qualifier")]
x["sched"] = x.scheduled.fillna(x.start)
lo, hi = [pd.Timestamp(d, tz="UTC").timestamp() for d in (a.from_date, a.until_exclusive)]
x = x[(x.sched >= lo) & (x.sched < hi)]
x = x.merge(meta[["match_id", "demo_link", "format", "n_maps_listed", "team1_id", "team1_name", "team2_id", "team2_name"]],
            left_on="hltv_match_id", right_on="match_id", how="left")
x["demo_id"] = x.demo_link.str.extract(r"/download/demo/(\d+)")[0]
x["scheduled_at"] = pd.to_datetime(x.sched, unit="s", utc=True).dt.strftime("%Y-%m-%dT%H:%M:%SZ")
assert x.sched.max() < hi
os.makedirs(a.out, exist_ok=True)
ok = x[x.demo_id.notna()].sort_values("sched", ascending=False).drop_duplicates("demo_id")
cols = ["panda_id", "hltv_match_id", "demo_id", "scheduled_at", "tier", "league", "serie", "format", "n_maps_listed",
        "a_id", "a_name", "b_id", "b_name", "team1_id", "team1_name", "team2_id", "team2_name"]
ok[cols].to_csv(os.path.join(a.out, "selection.tsv"), sep="\t", index=False)
x[x.demo_id.isna()][["panda_id", "hltv_match_id", "scheduled_at", "tier", "league", "serie", "a_name", "b_name"]].to_csv(
    os.path.join(a.out, "missing_link.tsv"), sep="\t", index=False)
print("in window", len(x), "with demo", len(ok), "missing", x.demo_id.isna().sum(), "range", ok.scheduled_at.min(), ok.scheduled_at.max())
