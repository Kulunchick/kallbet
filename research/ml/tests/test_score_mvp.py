"""Exact-score and MVP study (SCORE_MVP.md): series algebra, page parsing, point in time."""
import numpy as np
import pandas as pd

from kbml import mvp, score
from kbml import timeutil as T
from kbml.score_mvp_data import BOUNDARY, parse_potm


def test_invert_round_trips_and_probabilities_sum_to_one():
    p = np.linspace(0.5, 0.99, 50)
    for fmt in ("bo3", "bo5"):
        q = score.invert(p, fmt)
        assert np.allclose(score.series_from_q(q, fmt), p, atol=1e-9)
        P = score.iid_probs(p, fmt)
        assert np.allclose(P.sum(axis=1), 1)
        k = P.shape[1]
        assert np.allclose(P[:, : k // 2].sum(axis=1), p, atol=1e-9)  # favourite's scorelines


def test_iid_argmax_is_favourite_2_0_in_bo3_and_3_1_or_3_0_in_bo5():
    p = np.linspace(0.501, 0.99, 200)
    assert (score.iid_probs(p, "bo3").argmax(axis=1) == 0).all()
    q = score.invert(p, "bo5")
    am = score.iid_probs(p, "bo5").argmax(axis=1)
    assert (am[q < 2 / 3 - 1e-6] == 1).all() and (am[q > 2 / 3 + 1e-6] == 0).all()


def test_pick_model_without_advantage_is_iid_and_keeps_series_p():
    p = np.array([0.5, 0.6, 0.8, 0.95])
    assert np.allclose(score.pick_probs(p, 0.0), score.iid_probs(p, "bo3"), atol=1e-9)
    P = score.pick_probs(p, 0.4)
    assert np.allclose(P[:, :2].sum(axis=1), p, atol=1e-9)
    assert (P[:, 1] + P[:, 2] > score.iid_probs(p, "bo3")[:, 1:3].sum(axis=1)).all()  # more deciders


def test_rps_is_zero_for_a_sure_hit():
    assert score.rps(np.eye(4)[[2]], np.array([2]))[0] == 0


def test_parse_potm_vote_and_top_boxes():
    vote = ('<span class="headline">Player of the match<span class="subtext">won with 87.6% of the votes</span></span>'
            '<div class="highlighted-player potm-container"><a href="/player/15631/kscerato">x</a>')
    top = ('<span class="headline">Top player in match<span class="subtext"></span></span>'
           '<div class="highlighted-player potm-container"><a href="/player/21288/venomzera">x</a>')
    assert parse_potm(vote) == {"potm_id": 15631, "potm_kind": "vote", "potm_vote": 87.6}
    assert parse_potm(top) == {"potm_id": 21288, "potm_kind": "top", "potm_vote": None}
    assert parse_potm("<html>no box</html>") is None


def _ps(rows):
    return pd.DataFrame(rows, columns=["hltv_match_id", "team_id", "player_id", "started", "rating", "adr", "kills",
                                       "deaths", "rounds"])


def test_history_is_point_in_time():
    t0 = T.parse("2025-01-01T12:00:00Z")
    rows = []
    for hid, start, star in ((1, t0, 1.6), (2, t0 + 10 * T.DAY, 0.2)):
        for i in range(10):
            rows.append([hid, 100 + i // 5, i, start, star if i == 0 else 1.0, 80.0, 20, 15, 50])
    ps = _ps(rows)
    h = pd.DataFrame({"hltv_match_id": [1, 2], "finish": [t0 + T.HOUR, t0 + 10 * T.DAY + T.HOUR],
                      "potm": pd.array([0, 3], dtype="Int64"), "rating": pd.array([0, 1], dtype="Int64"),
                      "adr": pd.array([0, 0], dtype="Int64"), "kd": pd.array([0, 0], dtype="Int64")})
    hist = mvp.History(ps, h)
    cut = t0 + 5 * T.DAY
    f = hist.features(0, cut)
    assert f["rating"] > 1.0 and f["nohist"] == 0.0  # only match 1 is visible
    assert f["mvp_share_potm"] > 0.1
    assert hist.features(0, t0)["nohist"] == 1.0  # nothing before its own finish
    assert hist.previous_five(100, cut) == [0, 1, 2, 3, 4]
    assert hist.previous_five(100, t0) is None
    # changing the later match does not move features before it
    ps2 = ps.copy()
    ps2.loc[ps2.hltv_match_id == 2, "rating"] = 9.0
    assert mvp.History(ps2, h).features(0, cut) == f


def test_conditional_logit_learns_a_clear_preference():
    rng = np.random.default_rng(0)
    F = rng.normal(size=(400, 5, 2))
    chosen = F[:, :, 0].argmax(axis=1)
    m = mvp.CondLogit(l2=0.1).fit(F, chosen)
    assert m.w[0] > 1.0 and abs(m.w[1]) < m.w[0] / 3


def test_boundary_is_the_holdout_instant():
    assert BOUNDARY == T.parse("2026-11-25T23:46:46Z")


def test_rating_label_tie_rule_maps_then_adr():
    g = pd.DataFrame({"player_id": [5, 3, 9, 1], "rating": [1.30, 1.30, 1.30, 1.10], "maps": [2, 3, 3, 3],
                      "adr": [90.0, 80.0, 85.0, 99.0], "kd": [10, 12, 5, 20]})
    assert mvp._top(g, mvp.RATING_ORDER) == 9  # 3 maps beats 2; then ADR 85 > 80
    assert mvp.tie_step(g) == "adr"
    assert mvp.tie_step(g.assign(maps=[3, 2, 2, 2])) == "maps"
    assert mvp.tie_step(g.assign(rating=[1.4, 1.3, 1.3, 1.1])) == "none"
    assert mvp._top(g.assign(adr=[90.0, 85.0, 85.0, 99.0], kd=[10, 5, 5, 20]), mvp.RATING_ORDER) == 3  # then lower id
