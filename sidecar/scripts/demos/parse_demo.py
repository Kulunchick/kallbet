#!/usr/bin/env python3
"""Parse one CS2 .dem (demoparser2) into compact per-map tables. Run:
    python -I parse_demo.py DEM OUTDIR --match-id N --demo-id N --map-no N
writes OUTDIR/rounds-<match>-m<n>.parquet, deaths-<match>-m<n>.parquet, states-<match>-m<n>.parquet.

rounds : one row per round - equipment of both teams, buy classes, winner, end reason, score before, alive counts at the end,
         alive timeline ("seconds:T-CT;..."), opening kill, plant / bomb result, trades, timeout flags.
deaths : one row per death - time in round, victim / attacker (team label, steam id, name), side, opening flag, traded flag,
         trade-kill flag, alive counts after.
states : one row per team x round x situation reached - kind 'clutch' (own falls to 1,2,3 alive vs 1..5 / 2..5) or 'adv'
         (first time 5v4, 4v5, 5v3, 3v5), survivor steam id for 1vX, round won.
Teams are tracked by player steam ids: team A = the T side of the first round (clan tags can be empty or equal).
Pistol rounds = first round of the map and of each later half (side swap). A tech-pause restore replays a round: rounds are
rebuilt from total_rounds_played and the last attempt counts.
Buy class (average current_equip_value of the 5 players at round_freeze_end): pistol, full >= 4000, eco < 1500, force between.
Timeouts: from the game-rules timeout counters/flags sampled at the end of each freeze time (approximate, see timeout_*).
"""
import argparse
import os
from collections import Counter

import pandas as pd
from demoparser2 import DemoParser

FULL, ECO = 4000, 1500
TICKRATE = 64
TRADE_TICKS = 5 * TICKRATE
G = "CCSGameRulesProxy.CCSGameRules."
CLUTCH_STATES = {(1, j) for j in range(1, 6)} | {(2, j) for j in range(1, 6)} | {(3, j) for j in range(2, 6)}
ADV_STATES = {(5, 4), (4, 5), (5, 3), (3, 5)}


def buy_class(avg, pistol):
    return "pistol" if pistol else "full" if avg >= FULL else "eco" if avg < ECO else "force"


def parse(path, match_id=None, demo_id=None, map_no=None):
    p = DemoParser(path)
    map_name = p.parse_header().get("map_name")
    fe = p.parse_event("round_freeze_end")
    re_ = p.parse_event("round_end")
    if fe is None or re_ is None or len(fe) == 0 or len(re_) == 0:
        return None
    re_ = re_[(re_["round"] >= 1) & re_.winner.notna()].sort_values("tick").drop_duplicates("round", keep="last")
    ft = sorted(fe.tick.tolist())
    pairs = []
    for r in re_.itertuples():
        before = [t for t in ft if t < r.tick]
        if before:
            pairs.append((before[-1], int(r.tick), r.winner, r.reason))
    if not pairs:
        return None
    pairs.sort(key=lambda x: x[1])
    deaths = p.parse_event("player_death", player=["team_num"])
    deaths = deaths.sort_values("tick") if deaths is not None and len(deaths) else pd.DataFrame()
    plants = p.parse_event("bomb_planted")
    defuses = p.parse_event("bomb_defused")
    explodes = p.parse_event("bomb_exploded")
    tf_list = sorted({x[0] for x in pairs})
    df = p.parse_ticks(["team_num", "team_clan_name", "current_equip_value", "steamid", "name", "total_rounds_played"], ticks=tf_list)
    try:
        gr = p.parse_ticks([G + x for x in ("m_bCTTimeOutActive", "m_bTerroristTimeOutActive", "m_bTechnicalTimeOut", "m_bGamePaused",
                                           "m_flCTTimeOutRemaining", "m_flTerroristTimeOutRemaining")],
                           ticks=[t - 5 for t in tf_list])
        gr = gr.drop_duplicates("tick").set_index("tick")
    except Exception:  # field names differ in an old demo version: timeouts stay unknown
        gr = None
    names = {}
    roster = {"A": set(), "B": set()}
    clan = {"A": Counter(), "B": Counter()}
    rows, drows, srows = [], [], []
    prev_rem = {2: None, 3: None}
    for tf, te, winner, reason in pairs:
        g = df[(df.tick == tf) & df.team_num.isin([2, 3])]
        t, ct = g[g.team_num == 2], g[g.team_num == 3]
        if len(t) == 0 or len(ct) == 0:
            continue
        ts, cs = set(map(str, t.steamid)), set(map(str, ct.steamid))
        names.update({str(k): v for k, v in zip(g.steamid, g.name)})
        if not roster["A"]:
            lab_t = "A"
        else:
            oa, ob = len(ts & roster["A"]), len(ts & roster["B"])
            lab_t = "A" if oa > ob else "B" if ob > oa else ("A" if len(cs & roster["B"]) > len(cs & roster["A"]) else "B")
        lab_ct = "B" if lab_t == "A" else "A"
        roster[lab_t] |= ts
        roster[lab_ct] |= cs
        for lab, grp in ((lab_t, t), (lab_ct, ct)):
            clan[lab].update(x for x in grp.team_clan_name if isinstance(x, str) and x)
        lab_of = {2: lab_t, 3: lab_ct}
        rp = int(g.total_rounds_played.max())
        # deaths of this round
        d = deaths[(deaths.tick >= tf) & (deaths.tick <= te)] if len(deaths) else deaths
        alive = {2: set(ts), 3: set(cs)}
        timeline = [(0.0, len(alive[2]), len(alive[3]))]
        seen_own = {2: set(), 3: set()}
        seen_adv = {2: set(), 3: set()}
        recs = []
        for x in d.itertuples():
            vt = int(x.user_team_num) if pd.notna(x.user_team_num) else None
            if vt not in (2, 3):
                continue
            at = int(x.attacker_team_num) if pd.notna(x.attacker_team_num) else None
            alive[vt].discard(str(x.user_steamid))
            ts_s = (x.tick - tf) / TICKRATE
            na = {2: len(alive[2]), 3: len(alive[3])}
            timeline.append((ts_s, na[2], na[3]))
            recs.append(dict(tick=int(x.tick), t_s=round(ts_s, 2), vt=vt, at=at, vs=str(x.user_steamid),
                             as_=str(x.attacker_steamid) if at else None, hs=bool(x.headshot), weapon=x.weapon,
                             t_after=na[2], ct_after=na[3]))
            names[str(x.user_steamid)] = x.user_name
            if at:
                names[str(x.attacker_steamid)] = x.attacker_name
            for side in (2, 3):  # situations reached, from side's point of view
                own, opp = na[side], na[5 - side]
                surv = sorted(alive[side])
                if vt == side and own <= 3 and own not in seen_own[side] and (own, opp) in CLUTCH_STATES:
                    seen_own[side].add(own)
                    srows.append(dict(team=lab_of[side], side="T" if side == 2 else "CT", kind="clutch", state=f"{own}v{opp}",
                                      survivor=str(surv[0]) if own == 1 and surv else None, t_s=round(ts_s, 2), side_won=(winner == ("T" if side == 2 else "CT")), _tf=tf, _rp=rp))
                if (own, opp) in ADV_STATES and (own, opp) not in seen_adv[side]:
                    seen_adv[side].add((own, opp))
                    srows.append(dict(team=lab_of[side], side="T" if side == 2 else "CT", kind="adv", state=f"{own}v{opp}",
                                      survivor=None, t_s=round(ts_s, 2), side_won=(winner == ("T" if side == 2 else "CT")), _tf=tf, _rp=rp))
        # trades: a death is traded when the killer is killed by the victim's team within 5 s
        for i, a in enumerate(recs):
            a["traded"], a["trade_kill"] = False, False
        for i, a in enumerate(recs):
            if not a["at"] or a["at"] == a["vt"]:
                continue
            for b in recs[i + 1:]:
                if b["tick"] - a["tick"] > TRADE_TICKS:
                    break
                if b["vs"] == a["as_"] and b["at"] == a["vt"]:
                    a["traded"], b["trade_kill"] = True, True
                    break
        opening = next((r for r in recs if r["at"] and r["at"] != r["vt"]), None)
        for i, r in enumerate(recs, 1):
            drows.append(dict(kill_no=i, t_s=r["t_s"], victim_side="T" if r["vt"] == 2 else "CT",
                              victim_team=lab_of[r["vt"]], victim_steamid=r["vs"], victim_name=names.get(r["vs"]),
                              attacker_team=lab_of[r["at"]] if r["at"] else None, attacker_steamid=r["as_"],
                              attacker_name=names.get(r["as_"]) if r["as_"] else None, headshot=r["hs"], weapon=r["weapon"],
                              is_opening=opening is r, traded=r["traded"], trade_kill=r["trade_kill"],
                              t_alive_after=r["t_after"], ct_alive_after=r["ct_after"], _tf=tf, _rp=rp))
        # bomb
        pl = plants[(plants.tick >= tf) & (plants.tick <= te)] if plants is not None and len(plants) else []
        planted = len(pl) > 0
        plant_s = round((int(pl.tick.iloc[0]) - tf) / TICKRATE, 1) if planted else None
        defused = bool(defuses is not None and len(defuses) and ((defuses.tick >= tf) & (defuses.tick <= te)).any())
        exploded = bool(explodes is not None and len(explodes) and ((explodes.tick >= tf) & (explodes.tick <= te)).any())
        # timeouts called before this round started (counter drop or active flag), keyed by side
        to_t = to_ct = tech = False
        if gr is not None and (tf - 5) in gr.index:
            s = gr.loc[tf - 5]
            rem = {2: s[G + "m_flTerroristTimeOutRemaining"], 3: s[G + "m_flCTTimeOutRemaining"]}
            to_t = bool(s[G + "m_bTerroristTimeOutActive"]) or (prev_rem[2] is not None and rem[2] < prev_rem[2] - 1)
            to_ct = bool(s[G + "m_bCTTimeOutActive"]) or (prev_rem[3] is not None and rem[3] < prev_rem[3] - 1)
            tech = bool(s[G + "m_bTechnicalTimeOut"]) or bool(s[G + "m_bGamePaused"])
            prev_rem = rem
        rows.append(dict(
            match_id=match_id, demo_id=demo_id, map_no=map_no, map_name=map_name, freeze_tick=tf, end_tick=te, reason=reason,
            winner_side=winner, t_team=lab_t, ct_team=lab_ct, t_equip=float(t.current_equip_value.mean()),
            ct_equip=float(ct.current_equip_value.mean()), t_n=len(t), ct_n=len(ct), rounds_played_before=rp,
            t_alive_end=timeline[-1][1], ct_alive_end=timeline[-1][2], kills=len(recs),
            timeline=";".join(f"{a:.1f}:{b}-{c}" for a, b, c in timeline),
            opening_side=("T" if opening["at"] == 2 else "CT") if opening else None,
            opening_killer=opening["as_"] if opening else None, opening_victim=opening["vs"] if opening else None,
            opening_t_s=opening["t_s"] if opening else None, opening_traded=bool(opening and opening["traded"]),
            planted=planted, plant_s=plant_s, defused=defused, exploded=exploded,
            timeout_t_side=to_t, timeout_ct_side=to_ct, tech_pause=tech))
    out = pd.DataFrame(rows)
    if out.empty:
        return None
    # --- sequence: restored rounds replay (same rounds_played_before): last attempt wins
    out["round_no"] = out.rounds_played_before + 1
    keep_idx = out.drop_duplicates("round_no", keep="last").index
    valid_rp = set(out.loc[keep_idx, "rounds_played_before"])
    out = out.loc[keep_idx].sort_values("round_no").reset_index(drop=True)
    swap = out.t_team != out.t_team.shift()
    out["half_start"] = swap | (out.round_no == out.round_no.min())
    out["half_no"] = out.half_start.cumsum()
    out["round_in_half"] = out.groupby("half_no").cumcount() + 1
    out["is_pistol"] = out.half_start & (out.half_no <= 2)
    out["t_class"] = [buy_class(e, pi) for e, pi in zip(out.t_equip, out.is_pistol)]
    out["ct_class"] = [buy_class(e, pi) for e, pi in zip(out.ct_equip, out.is_pistol)]
    out["winner_team"] = out.t_team.where(out.winner_side == "T", out.ct_team)
    sa = sb = 0
    sba, sbb = [], []
    for w in out.winner_team:
        sba.append(sa)
        sbb.append(sb)
        sa += w == "A"
        sb += w == "B"
    out["score_a_before"], out["score_b_before"] = sba, sbb
    out["overtime"] = out.round_no > 24
    for lab in ("A", "B"):
        out[f"clan_{lab}"] = clan[lab].most_common(1)[0][0] if clan[lab] else None
    out["players_A"] = ",".join(str(x) for x in sorted(roster["A"]))
    out["players_B"] = ",".join(str(x) for x in sorted(roster["B"]))
    # --- deaths / states of the kept attempts only (a replayed round has several freeze ticks; the last one is kept)
    kept = set(out.freeze_tick)
    rno = dict(zip(out.freeze_tick, out.round_no))
    tabs = []
    for rows_, extra in ((drows, []), (srows, [])):
        t_ = pd.DataFrame(rows_)
        if len(t_):
            t_ = t_[t_._tf.isin(kept)].copy()
            t_["round_no"] = t_._tf.map(rno)
            t_.insert(0, "match_id", match_id)
            t_.insert(1, "map_no", map_no)
            t_ = t_.drop(columns=["_tf", "_rp"] + [c for c in ("round_ord",) if c in t_.columns])
        tabs.append(t_)
    return out, tabs[0], tabs[1], names


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dem")
    ap.add_argument("outdir")
    ap.add_argument("--match-id", type=int)
    ap.add_argument("--demo-id", type=int)
    ap.add_argument("--map-no", type=int)
    a = ap.parse_args()
    res = parse(a.dem, a.match_id, a.demo_id, a.map_no)
    if res is None:
        raise SystemExit("no rounds")
    out, dd, st, names = res
    tag = f"{a.match_id}-m{a.map_no}"
    out.to_parquet(os.path.join(a.outdir, f"rounds-{tag}.parquet"), index=False)
    dd.to_parquet(os.path.join(a.outdir, f"deaths-{tag}.parquet"), index=False)
    st.to_parquet(os.path.join(a.outdir, f"states-{tag}.parquet"), index=False)
    print("rounds", len(out), "deaths", len(dd), "states", len(st))


if __name__ == "__main__":
    main()
