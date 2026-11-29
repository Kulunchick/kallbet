"""Python predictions of the exported forecasters on the feature fixture's Matches (#72).

Reads `features.json.gz` (Python's feature vectors per case, from `export_feature_fixture.py`)
and the exported models beside it (`lgbm-ext.json` + `.txt`, `logreg-ext.json`), and writes
`picks.json`: per case, P(team A wins) from each model as `kbml.models.Model.predict` computes it
(both orientations, `(f(x) + 1 - f(swap x)) / 2`, clipped to [1e-6, 1 - 1e-6]), and the ensemble
(0.5/0.5 in logit). The live wiring's test checks the sidecar's picks and percentages against it.

    uv run --no-project --with lightgbm==4.7.0 --with numpy python \
        sidecar/scripts/export_pick_fixture.py sidecar/tests/fixtures/forecaster
"""

import gzip
import json
import sys
from pathlib import Path

import lightgbm
import numpy as np


def symmetric(predict, x, anti):
    swapped = x.copy()
    swapped[:, anti] = -swapped[:, anti]
    return np.clip((predict(x) + 1.0 - predict(swapped)) / 2.0, 1e-6, 1 - 1e-6)


def main():
    root = Path(sys.argv[1])
    fixture = json.loads(gzip.decompress((root / "features.json.gz").read_bytes()))
    columns = fixture["columns"]
    x_all = np.array([[np.nan if v is None else v for v in case["expected"]]
                      for case in fixture["cases"]], dtype=float)
    out = {}
    for name in ("lgbm-ext", "logreg-ext"):
        meta = json.loads((root / f"{name}.json").read_text(encoding="utf-8"))
        x = x_all[:, [columns.index(c) for c in meta["features"]]]
        anti = np.array(meta["antisymmetric"])
        if "booster" in meta:
            booster = lightgbm.Booster(model_file=str(root / meta["booster"]))
            predict = booster.predict
        else:
            mu, sd = np.array(meta["means"]), np.array(meta["scales"])
            coef = np.array(meta["coefficients"])

            def predict(rows, mu=mu, sd=sd, coef=coef, b=meta["intercept"]):
                return 1.0 / (1.0 + np.exp(-(b + ((rows - mu) / sd) @ coef)))
        out[name] = symmetric(predict, x, anti)
    logit = lambda p: np.log(p / (1.0 - p))
    ensemble = 1.0 / (1.0 + np.exp(-(0.5 * logit(out["lgbm-ext"]) + 0.5 * logit(out["logreg-ext"]))))
    cases = [{"match_id": case["request"]["match_id"], "cutoff": case["request"]["cutoff"],
              "lgbm-ext": float(a), "logreg-ext": float(b), "ensemble": float(e)}
             for case, a, b, e in zip(fixture["cases"], out["lgbm-ext"], out["logreg-ext"], ensemble,
                                      strict=True)]
    source = {"lightgbm": lightgbm.__version__, "numpy": np.__version__}
    text = json.dumps({"source": source, "cases": cases}, indent=1, allow_nan=False) + "\n"
    (root / "picks.json").write_text(text, encoding="utf-8", newline="\n")
    print(f"{len(cases)} cases")


if __name__ == "__main__":
    main()
