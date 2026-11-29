"""Export a deterministic offline Rust feature parity fixture from kbml.

Run with ml-forecaster's Python environment and PYTHONPATH=CHECKOUT/research/ml:
    python sidecar/scripts/export_feature_fixture.py ARCHIVE OUTPUT.json.gz
"""

import argparse
import gzip
import json
from pathlib import Path

import pandas as pd

from kbml import features, hltv_data, table
from kbml.history import History, Timeline, match_infos
from kbml.run import with_hltv
from kbml.teams import team_key


def optional(value):
    return None if pd.isna(value) else value


def scores(a, b):
    return None if pd.isna(a) or pd.isna(b) else [int(a), int(b)]


def observation(at, value):
    return {"observed_at": int(at), "value": value}


def python_vectors(matches, maps, records, cases, pages):
    groups = [features.REGISTRY[name]() for name in features.resolve("p3_all")]
    columns = [column for group in groups for column in group.columns]
    timeline = Timeline(History(matches, maps, records))
    vectors = {}
    for info in sorted(match_infos(cases), key=lambda m: (m.cutoff, m["match_id"])):
        info.row["hltv_pre"] = pages.get(info["match_id"])
        new = timeline.advance_to(info.cutoff)
        for group in groups:
            if len(new.results) or len(new.maps) or len(new.records):
                group.update(new)
        vectors[info["match_id"]] = [optional(value) for group in groups
                                     for value in group.features(info).values()]
    return columns, vectors


def historical_details(rec, players, teams):
    """Keep only the attributes read by the Rust engine and needed by these requests."""
    overall = [
        {"team_name": team["team_name"], "players": [
            {k: p.get(k) for k in ("player_id", "rating", "swing_pct", "eadr")}
            for p in team["players"] if p["player_id"] in players]}
        for team in rec["overall"]
    ]
    per_map = [
        {"map_name": mp["map_name"], "teams": [{"players": [
            {"player_id": p["player_id"], "rating": p["rating"]}
            for team in mp["teams"] for p in team["players"]
            if p["player_id"] in players and p.get("rating") is not None]}]}
        for mp in rec["per_map"]
    ]
    return dict(started_at=rec["started_at"], overall=overall,
                per_map=[mp for mp in per_map if mp["teams"][0]["players"]],
                veto=[{k: s.get(k) for k in ("team", "action", "map_name")} for s in rec["veto"]],
                halves=rec["halves"] if teams.intersection(rec["keys"]) else [],
                sides={str(pid): {side: {"rating": (stats.get(side) or {}).get("rating")}
                                  for side in ("ct", "t")}
                       for pid, stats in rec["sides"].items() if int(pid) in players},
                lineups=rec["lineups"] if teams.intersection(rec["keys"]) else None,
                igl=rec["igl"] if teams.intersection(rec["keys"]) else None)


def export(archive):
    matches, maps, _ = table.load_table(archive)
    matches, (pages, records) = with_hltv(matches, archive)
    candidates = matches[~matches.duplicate].sort_values(["cutoff", "match_id"])

    def spread(pool, count):
        if len(pool) < count:
            raise ValueError(f"need {count} eligible Matches, found {len(pool)}")
        return pool.iloc[[i * len(pool) // count for i in range(count)]]

    sample = pd.concat([
        spread(candidates[candidates.in_scope], 120),
        spread(candidates[candidates.block == "b"], 15),
        spread(candidates[candidates.block == "c"], 15),
    ]).sort_values(["cutoff", "match_id"])
    sample_ids = set(sample.match_id)
    hypothetical = sample.iloc[::30].copy()
    hypothetical["match_id"] = range(-1, -len(hypothetical) - 1, -1)
    hypothetical["known_finish"] = None
    hypothetical["hltv_is_lan"] = None
    ranking = hltv_data.weekly_rankings(archive)
    hypothetical = hltv_data.weekly_columns(hypothetical, {}, ranking)
    cases_frame = pd.concat([sample, hypothetical], ignore_index=True)
    columns, vectors = python_vectors(matches, maps, records, cases_frame, pages)
    players = {p["id"] for mid in sample_ids for lineup in (pages.get(mid) or {}).get("lineups", [])
               for p in lineup}
    teams = set(sample.team_a_key) | set(sample.team_b_key)
    end = int(sample.cutoff.max())
    results = []
    for row in matches.itertuples(index=False):
        if pd.isna(row.known_finish) or row.known_finish >= end:
            continue
        results.append(dict(match_id=row.match_id, finished_at=int(row.known_finish), cutoff=row.cutoff,
                            teams=[row.team_a_key, row.team_b_key], a_won=row.team_a_won,
                            scores=scores(row.maps_a, row.maps_b), lan=optional(row.hltv_is_lan)))
    all_records = {}
    for row in records.itertuples(index=False):
        if pd.isna(row.known_finish) or row.known_finish >= end:
            continue
        details = historical_details(row.rec, players, teams)
        all_records[row.match_id] = dict(match_id=row.match_id, finished_at=int(row.known_finish),
                                          teams=row.rec["keys"], maps=[], details=details)
    for row in maps.itertuples(index=False):
        if row.match_id in all_records:
            all_records[row.match_id]["maps"].append(dict(name=row.map_name, a_won=row.a_won,
                                                          scores=scores(row.rounds_a, row.rounds_b)))
    badges = set()
    for row in matches.itertuples(index=False):
        pre = pages.get(row.match_id)
        if not pre:
            continue
        for key, badge in zip((row.team_a_key, row.team_b_key), pre["ranks"]):
            if badge:
                badges.add((hltv_data.end_of_day(badge["date"]), key, badge["rank"]))
    weeks = [
        observation(page["known"], [dict(id=t["team_id"], key=team_key(t["name"]),
                                         rank=t["rank"], points=t["points"]) for t in page["teams"]])
        for page in ranking if page["known"] < end
    ]
    cases = []
    for row in cases_frame.itertuples(index=False):
        mid = row.match_id
        pre = pages.get(mid)
        market = [] if pd.isna(row.market_p) else [observation(row.market_observed, row.market_p)]
        vrs = [] if pd.isna(row.vrs_series_p) else [
            observation(row.vrs_observed, dict(series_p=row.vrs_series_p,
                                               points=scores(row.vrs_points_a, row.vrs_points_b)))]
        facts = []
        if pre or optional(row.hltv_is_lan) is not None:
            ids = pre["page_team_ids"] if pre else [0, 0]
            # Archived page widgets are supplied as the reference pre-match projection.
            facts.append(observation(row.cutoff - 1, dict(match_id=mid, team_ids=ids,
                                                        lan=optional(row.hltv_is_lan), details=pre)))
        cases.append(dict(request=dict(match_id=mid if mid in sample_ids else None, cutoff=row.cutoff,
                                       teams=[row.team_a_key, row.team_b_key], format=row.format,
                                       tier=optional(row.tier)), market=market, vrs=vrs, pages=facts,
                          expected=vectors[mid]))
    return dict(results=results, hltv=list(all_records.values()), ranking_weeks=weeks,
                rank_badges=[observation(t, [key, rank]) for t, key, rank in sorted(badges)],
                columns=columns, cases=cases)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    fixture = export(args.archive)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(gzip.compress(json.dumps(fixture, separators=(",", ":"), allow_nan=False)
                                         .encode("utf-8"), mtime=0))
