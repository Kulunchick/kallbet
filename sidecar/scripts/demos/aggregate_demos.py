#!/usr/bin/env python3
"""Aggregate the per-map demo tables.   python -I aggregate_demos.py DIR   (DIR = derived/demos)

Reads DIR/rounds/{rounds,deaths,states}-<panda_id>-m<n>.parquet and DIR/selection.tsv, writes
  demo_rounds.parquet           every round of every map (compact; buy classes, score before, alive timeline, opening, plant, timeouts)
  demo_deaths.parquet           every death (time, victim/attacker, opening / traded / trade-kill flags, alive counts after)
  demo_states.parquet           clutch and man-advantage situations reached
  demo_team_map_side.parquet    match x map x team x side (all | T | CT): rounds/wins by own buy class, full-v-full, eco/force-v-full,
                                pistol, second round after a pistol win/loss
  demo_team_map_situational.parquet  match x map x team: clutches by situation, man-advantage conversion, opening duels by side,
                                trade rates, post-plant / retake, pressure states (map point, match point, trailing/leading 4+,
                                after a timeout, overtime, deciding map), economy under pressure (force/eco/save rates)
  demo_player_map.parquet       match x map x player: kills, deaths, openings, trades, clutches
Team ids: the clan name from the demo is matched to HLTV / PandaScore names; teams are linked across the maps of a series
by player overlap (series team 1 = team A of map 1). Approximations are listed in docs/research-hltv-w5.md.
"""
import glob, os, re, sys
import pandas as pd

NOISE = {"team", "esports", "esport", "gaming", "clan", "club", "gg"}
CLU = [f"{i}v{j}" for i in (1, 2, 3) for j in range(1, 6) if not (i == 3 and j == 1)]
ADV = ["5v4", "4v5", "5v3", "3v5"]
NEED = {"bo1": 1, "bo2": 1, "bo3": 2, "bo5": 3}


def key(n):
    w = [x for x in re.split(r"[^0-9a-zÀ-￿]+", (n or "").lower()) if x]
    k = "".join(x for x in w if x not in NOISE)
    return k or "".join(w)


def same(a, b):
    ka, kb = key(a), key(b)
    return bool(ka and kb and (ka == kb or (min(len(ka), len(kb)) >= 3 and (ka.startswith(kb) or kb.startswith(ka)))))


def resolve(sel, clan):
    h = [(sel.team1_id, sel.team1_name), (sel.team2_id, sel.team2_name)]
    p = [(sel.a_id, sel.a_name), (sel.b_id, sel.b_name)]
    f = lambda pool: [t for t in pool if same(t[1], clan)]  # noqa: E731
    return (f(h)[0] if len(f(h)) == 1 else None), (f(p)[0] if len(f(p)) == 1 else None)


def load(d, prefix):
    parts = [pd.read_parquet(f) for f in sorted(glob.glob(os.path.join(d, "rounds", f"{prefix}-*.parquet")))]
    parts = [p for p in parts if len(p)]
    return pd.concat(parts, ignore_index=True) if parts else pd.DataFrame()


def map_point(own, opp, rno, own0, opp0):
    """own/opp = score before the round; own0/opp0 = score at the start of the current overtime block."""
    if rno <= 24:
        return own == 12 and opp < 13
    return own - own0 == 3 and opp - opp0 < 3


def main():
    d = sys.argv[1]
    sel = pd.read_csv(os.path.join(d, "selection.tsv"), sep="\t", dtype=str).set_index("panda_id")
    R, D, S = load(d, "rounds"), load(d, "deaths"), load(d, "states")
    for t in (R, D, S):
        t["match_id"] = t.match_id.astype(str)
    R.to_parquet(os.path.join(d, "demo_rounds.parquet"), index=False)
    D.to_parquet(os.path.join(d, "demo_deaths.parquet"), index=False)
    S.to_parquet(os.path.join(d, "demo_states.parquet"), index=False)

    # --- series team identity: team 1 = label A of the first map; later maps by player overlap
    meta = R.groupby(["match_id", "map_no"]).agg(map_name=("map_name", "first"), clan_A=("clan_A", "first"), clan_B=("clan_B", "first"),
                                                 pa=("players_A", "first"), pb=("players_B", "first"), rounds=("round_no", "max"),
                                                 sa=("score_a_before", "max"), sb=("score_b_before", "max")).reset_index()
    last = R.sort_values("round_no").groupby(["match_id", "map_no"]).tail(1).set_index(["match_id", "map_no"])
    series_of = {}  # (match, map_no) -> {"A": 1|2, "B": 1|2}
    wins_before = {}
    for mid, g in meta.sort_values("map_no").groupby("match_id"):
        s1 = None
        w = {1: 0, 2: 0}
        for r in g.itertuples():
            pa, pb = set(r.pa.split(",")), set(r.pb.split(","))
            if s1 is None:
                s1 = pa
                mp = {"A": 1, "B": 2}
            else:
                mp = {"A": 1, "B": 2} if len(pa & s1) >= len(pb & s1) else {"A": 2, "B": 1}
                s1 = (pa if mp["A"] == 1 else pb) | s1
            series_of[(mid, r.map_no)] = mp
            wins_before[(mid, r.map_no)] = dict(w)
            lr = last.loc[(mid, r.map_no)]
            fa = lr.score_a_before + (lr.winner_team == "A")
            fb = lr.score_b_before + (lr.winner_team == "B")
            win_lab = "A" if fa > fb else "B"
            w[mp[win_lab]] += 1

    # --- long per-round view per team
    rows = []
    for r in R.itertuples():
        s = sel.loc[r.match_id]
        fmt = s.format if isinstance(s.format, str) else "bo3"
        need = NEED.get(fmt, 2)
        mp = series_of[(r.match_id, r.map_no)]
        wb = wins_before[(r.match_id, r.map_no)]
        # overtime block start scores
        if r.round_no > 24:
            blk = (r.round_no - 25) // 6
            first = R[(R.match_id == r.match_id) & (R.map_no == r.map_no) & (R.round_no == 25 + 6 * blk)]
            a0, b0 = (int(first.score_a_before.iloc[0]), int(first.score_b_before.iloc[0])) if len(first) else (12, 12)
        else:
            a0 = b0 = 0
        for lab, side in ((r.t_team, "T"), (r.ct_team, "CT")):
            opp_lab = "B" if lab == "A" else "A"
            own = r.score_a_before if lab == "A" else r.score_b_before
            opp = r.score_b_before if lab == "A" else r.score_a_before
            own0, opp0 = (a0, b0) if lab == "A" else (b0, a0)
            mpf = map_point(own, opp, r.round_no, own0, opp0)
            mpa = map_point(opp, own, r.round_no, opp0, own0)
            wins_own, wins_opp = wb[mp[lab]], wb[mp[opp_lab]]
            own_class = r.t_class if side == "T" else r.ct_class
            opp_class = r.ct_class if side == "T" else r.t_class
            won = r.winner_team == lab
            alive_end = r.t_alive_end if side == "T" else r.ct_alive_end
            to_own = r.timeout_t_side if side == "T" else r.timeout_ct_side
            to_opp = r.timeout_ct_side if side == "T" else r.timeout_t_side
            rows.append(dict(
                match_id=r.match_id, map_no=r.map_no, round_no=r.round_no, team=lab, side=side, won=won, own=own_class, oppc=opp_class,
                is_pistol=r.is_pistol, half_no=r.half_no, round_in_half=r.round_in_half, diff=own - opp, overtime=bool(r.overtime),
                map_point_for=mpf, map_point_against=mpa,
                match_point_for=mpf and wins_own == need - 1, match_point_against=mpa and wins_opp == need - 1,
                trail4=(opp - own) >= 4, lead4=(own - opp) >= 4, after_own_timeout=bool(to_own), after_opp_timeout=bool(to_opp),
                lost_save=(not won) and alive_end > 0 and ((side == "T" and r.reason == "time_ran_out") or (side == "CT" and r.reason == "bomb_exploded")),
                planted=bool(r.planted), opening_won=(r.opening_side == side) if isinstance(r.opening_side, str) else None))
    L = pd.DataFrame(rows)

    def cls(g, name, own=None, oppc=None):
        s = g if own is None else g[(g.own == own) & ((g.oppc == oppc) if oppc else True)]
        return {f"{name}_rounds": len(s), f"{name}_wins": int(s.won.sum())}

    # --- table 1: economy by side
    out1, out2 = [], []
    for (mid, mno, team), g in L.groupby(["match_id", "map_no", "team"]):
        s = sel.loc[mid]
        m = meta[(meta.match_id == mid) & (meta.map_no == mno)].iloc[0]
        clan = m[f"clan_{team}"]
        hid, pid = resolve(s, clan)
        oclan = m["clan_B" if team == "A" else "clan_A"]
        ohid, opid = resolve(s, oclan)
        mp = series_of[(mid, mno)]
        wb = wins_before[(mid, mno)]
        lr = last.loc[(mid, mno)]
        fa = lr.score_a_before + (lr.winner_team == "A")
        fb = lr.score_b_before + (lr.winner_team == "B")
        won_map = (fa > fb) == (team == "A")
        need = NEED.get(s.format if isinstance(s.format, str) else "bo3", 2)
        base = dict(panda_id=mid, hltv_match_id=s.hltv_match_id, scheduled_at=s.scheduled_at, tier=s.tier, league=s.league, serie=s.serie,
                    map_name=m.map_name, map_no=int(mno), team_label=team, series_team=mp[team], team_clan=clan,
                    team_id_hltv=hid[0] if hid else None, team_id_panda=pid[0] if pid else None,
                    opp_id_hltv=ohid[0] if ohid else None, opp_id_panda=opid[0] if opid else None,
                    team_resolved=bool(hid and pid), map_won=bool(won_map), format=s.format,
                    series_wins_before=wb[mp[team]], series_opp_wins_before=wb[mp["B" if team == "A" else "A"]],
                    deciding_map=bool(wb[1] == need - 1 and wb[2] == need - 1))
        g = g.sort_values("round_no")
        pist = g[g.is_pistol]
        won_half = {h: bool(x.won.iloc[0]) for h, x in pist.groupby("half_no")}
        sec = g[(g.round_in_half == 2) & g.half_no.isin(won_half)]
        conv, bonus = sec[sec.half_no.map(won_half).astype(bool)], sec[~sec.half_no.map(won_half).astype(bool)]
        for side in ("all", "T", "CT"):
            gs = g if side == "all" else g[g.side == side]
            row = dict(base, side=side, **cls(gs, "rounds_all"))
            for c in ("pistol", "full", "force", "eco"):
                row.update(cls(gs, c, c))
            row.update(cls(gs, "full_v_full", "full", "full"), **cls(gs, "eco_v_full", "eco", "full"), **cls(gs, "force_v_full", "force", "full"))
            if side == "all":
                row.update(r2_after_pistol_win_opp=len(conv), r2_after_pistol_win_won=int(conv.won.sum()),
                           r2_after_pistol_loss_opp=len(bonus), r2_after_pistol_loss_won=int(bonus.won.sum()))
            out1.append(row)

        # --- table 2: situational (one row per team-map)
        sit = dict(base)
        st = S[(S.match_id == mid) & (S.map_no == mno) & (S.team == team)]
        for k in CLU:
            x = st[(st.kind == "clutch") & (st.state == k)]
            sit[f"clu_{k}_n"], sit[f"clu_{k}_w"] = len(x), int(x.side_won.sum())
        for k in ADV:
            x = st[(st.kind == "adv") & (st.state == k)]
            sit[f"adv_{k}_n"], sit[f"adv_{k}_w"] = len(x), int(x.side_won.sum())
        for side in ("T", "CT"):
            gs = g[g.side == side]
            op = gs[gs.opening_won.notna()]
            sit[f"open_won_{side}"] = int(op.opening_won.sum())
            sit[f"open_lost_{side}"] = int((~op.opening_won.astype(bool)).sum())
            sit[f"open_won_round_won_{side}"] = int(op[op.opening_won.astype(bool)].won.sum())
            sit[f"open_lost_round_won_{side}"] = int(op[~op.opening_won.astype(bool)].won.sum())
        dm = D[(D.match_id == mid) & (D.map_no == mno)]
        dv, da = dm[dm.victim_team == team], dm[dm.attacker_team == team]
        sit.update(deaths=len(dv), deaths_traded=int(dv.traded.sum()), kills=len(da), trade_kills=int(da.trade_kill.sum()))
        for side in ("T", "CT"):
            dvs = dv[dv.victim_side == side]
            sit[f"deaths_{side}"], sit[f"deaths_traded_{side}"] = len(dvs), int(dvs.traded.sum())
        t_g, ct_g = g[g.side == "T"], g[g.side == "CT"]
        pp, rt = t_g[t_g.planted], ct_g[ct_g.planted]
        sit.update(postplant_rounds=len(pp), postplant_wins=int(pp.won.sum()), retake_rounds=len(rt), retake_wins=int(rt.won.sum()))
        for name in ("map_point_for", "map_point_against", "match_point_for", "match_point_against", "trail4", "lead4",
                     "after_own_timeout", "after_opp_timeout", "overtime"):
            x = g[g[name].astype(bool)]
            sit[f"p_{name}_rounds"], sit[f"p_{name}_wins"] = len(x), int(x.won.sum())
            xn = x[~x.is_pistol]
            sit[f"p_{name}_force"], sit[f"p_{name}_eco"] = int((xn.own == "force").sum()), int((xn.own == "eco").sum())
            sit[f"p_{name}_nonpistol"] = len(xn)
        for name, x in (("trail4", g[g.trail4]), ("lead4", g[g.lead4]), ("other", g[~g.trail4 & ~g.lead4])):
            xn = x[~x.is_pistol]
            sit[f"econ_{name}_nonpistol"], sit[f"econ_{name}_force"], sit[f"econ_{name}_eco"] = len(xn), int((xn.own == "force").sum()), int((xn.own == "eco").sum())
            lost = x[~x.won]
            sit[f"econ_{name}_lost"], sit[f"econ_{name}_saves"] = len(lost), int(lost.lost_save.sum())
        sit["saves"], sit["lost_rounds"] = int(g.lost_save.sum()), int((~g.won).sum())
        out2.append(sit)

    pd.DataFrame(out1).to_parquet(os.path.join(d, "demo_team_map_side.parquet"), index=False)
    T2 = pd.DataFrame(out2)
    T2.to_parquet(os.path.join(d, "demo_team_map_situational.parquet"), index=False)

    # --- players
    lab_team = {}
    pr = []
    dd = D.copy()
    for (mid, mno), g in dd.groupby(["match_id", "map_no"]):
        stm = S[(S.match_id == mid) & (S.map_no == mno)]
        ids = pd.concat([g.victim_steamid, g.attacker_steamid.dropna()]).unique()
        for sid in ids:
            k = g[g.attacker_steamid == sid]
            v = g[g.victim_steamid == sid]
            team = (k.attacker_team.iloc[0] if len(k) else v.victim_team.iloc[0])
            nm = (k.attacker_name.iloc[0] if len(k) else v.victim_name.iloc[0])
            row = dict(panda_id=mid, map_no=int(mno), steamid=sid, name=nm, team_label=team, kills=len(k), deaths=len(v),
                       headshots=int(k.headshot.sum()), opening_kills=int(k.is_opening.sum()), opening_deaths=int(v.is_opening.sum()),
                       trade_kills=int(k.trade_kill.sum()), deaths_traded=int(v.traded.sum()))
            for side in ("T", "CT"):
                row[f"opening_kills_{side}"] = int(k[(k.is_opening) & (k.victim_side != side)].shape[0])  # attacker on side X kills a victim of the other side
                row[f"opening_deaths_{side}"] = int(v[(v.is_opening) & (v.victim_side == side)].shape[0])
            cl = stm[(stm.kind == "clutch") & (stm.survivor == sid)]
            for j in range(1, 6):
                x = cl[cl.state == f"1v{j}"]
                row[f"clutch_1v{j}_n"], row[f"clutch_1v{j}_w"] = len(x), int(x.side_won.sum())
            pr.append(row)
    P = pd.DataFrame(pr)
    P.to_parquet(os.path.join(d, "demo_player_map.parquet"), index=False)

    a = pd.DataFrame(out1)
    a = a[a.side == "all"]
    print("matches", a.panda_id.nunique(), "maps", a.groupby(["panda_id", "map_no"]).ngroups, "rounds", len(R), "deaths", len(D), "states", len(S),
          "players rows", len(P), "team_resolved share", round(a.team_resolved.mean(), 3))
    print("pistol win", round(a.pistol_wins.sum() / max(a.pistol_rounds.sum(), 1), 3), "r2 after win",
          round(a.r2_after_pistol_win_won.sum() / max(a.r2_after_pistol_win_opp.sum(), 1), 3))
    print("deciding-map team rows", int(T2.deciding_map.sum()), "map-point-for rounds", int(T2.p_map_point_for_rounds.sum()),
          "timeout rounds", int(T2.p_after_own_timeout_rounds.sum()), "postplant", int(T2.postplant_rounds.sum()))


if __name__ == "__main__":
    main()
