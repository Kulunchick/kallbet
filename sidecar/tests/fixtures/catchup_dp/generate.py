"""Writes parity.json: the Python reference's tables and decisions (ticket #73).

    python -I generate.py <checkout of Kulunchick/ml-catchup>/research/ml > parity.json

Needs numpy. The Rust port (`sidecar/src/catchup.rs`) must reproduce every number.
"""
import json
import sys

sys.path.insert(0, sys.argv[1])
import numpy as np  # noqa: E402
from kbml import catchup_dp as dp  # noqa: E402

CONFIGS = [
    dict(name="three-opponents", n_opp=3, eps=0.10, rmax=6,
         qs=[0.35, 0.52, 0.61, 0.8], ws=[3, 5, 4, 2], w_none=2, f_none=0.7),
    dict(name="five-opponents-prior", n_opp=5, eps=0.25, rmax=4,
         qs=list(np.linspace(0.1, 0.9, 17)), ws=[1] * 17, w_none=0, f_none=0.75),
]
out = []
for c in CONFIGS:
    t = dp.build(c["n_opp"], c["eps"], np.array(c["qs"]), np.array(c["ws"], float),
                 c["w_none"], c["f_none"], c["rmax"])
    sts = dp.states(c["n_opp"])
    assert [list(s) for s in sts] == [list(s) for s in sorted(t.index, key=t.index.get)]
    decisions = []
    for r in range(1, c["rmax"] + 1):
        for d in range(-2, 3):
            for (c0, c1) in sts:
                for q in (0.2, 0.58, 0.9):
                    cons, other = t.values(r, d, c0, c1, q)
                    decisions.append(dict(r=r, d=d, c0=c0, c1=c1, q=q, cons=cons, other=other))
    # the policy's own decisions, favourite = consensus side or not
    picks = []
    pol = dp.DP("x", {None: t})
    pol.setup(None)
    for r in range(1, c["rmax"] + 1):
        for d in range(-2, 3):
            for (c0, c1) in sts:
                for p in (0.45, 0.55, 0.85):
                    for consensus in (True, False):
                        own, leader = 10 + d, 10
                        ctx = dp.Ctx(own, leader, c0, c1, max(leader - own, 0), r, consensus)
                        picks.append(dict(r=r, own=own, leader=leader, c0=c0, c1=c1, p=p,
                                          consensus=consensus, flip=bool(pol.pick(p, ctx) != (p >= 0.5))))
    out.append(dict(c, V=[np.round(v, 12).tolist() for v in t.V], states=[list(s) for s in sts],
                    decisions=decisions, picks=picks))
json.dump(out, sys.stdout)
