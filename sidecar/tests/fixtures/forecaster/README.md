# Forecaster feature parity fixture

`features.json.gz` contains 150 archived tier S–C Matches and five hypothetical
pairings. The Python reference is `kbml` at commit
`f9efe270d52f8104608b471d1621edf166c27f31` of `Kulunchick/ml-forecaster`.
The exporter uses the extended research archive and stores the model's feature
order and raw vectors. Each test case shares the same historical rows.

The generators of this directory were research scripts. They import `kbml`,
which lives only on the research branches, so they were removed from the tree in
the release PR; they are kept in history at `b1021ca` (on
`origin/spec-67-live-forecaster`). To regenerate, restore the script, then run it
with the research checkout's Python environment, `PYTHONPATH` set to that
checkout's `research/ml` directory, from the repo root:

```sh
git show b1021ca:sidecar/scripts/export_feature_fixture.py > target/export_feature_fixture.py
python target/export_feature_fixture.py <research-archive-ext> sidecar/tests/fixtures/forecaster/features.json.gz
```

`<research-archive-ext>` is the extended research archive (not in the
repository; `docs/research/archive.md`).

The archived own-page data follows Python's pre-match projection. Its fixture
timestamp represents availability in that reconstruction. Live adapters supply
the actual observation timestamp and only include past-widget rows visible at
that time.

## Python predictions on the fixture Matches (#72)

`picks.json` holds, for every case of `features.json.gz`, P(team A wins) from
the exported `lgbm-ext` and `logreg-ext` models on Python's feature vectors
(as `kbml.models.Model.predict`: both orientations, symmetrized, clipped) and
their 0.5/0.5 logit ensemble. `tests/forecaster_live.rs` checks the live
forecaster's probabilities and picks against it. Regenerate it (no archive
needed) after re-exporting the models or the feature fixture:

```sh
git show b1021ca:sidecar/scripts/export_pick_fixture.py > target/export_pick_fixture.py
uv run --no-project --with lightgbm==4.7.0 --with numpy python target/export_pick_fixture.py sidecar/tests/fixtures/forecaster
```

## Models and parity rows (#65)

`lgbm-ext.json` + `lgbm-ext.txt`, `logreg-ext.json` and `parity.json` are the
#65 export at cutoff 2026-11-01 (see `docs/sidecar.md`). Regenerate from a
checkout of `Kulunchick/ml-forecaster` with its Python environment (LightGBM
4.7.0, scikit-learn 1.9.1), keeping `KBML_CACHE` and `--out` outside the archive:

```sh
git show b1021ca:sidecar/scripts/export_forecaster.py > target/export_forecaster.py
python target/export_forecaster.py --research <checkout>/research/ml --cutoff 2026-11-01T00:00:00Z --out sidecar/tests/fixtures/forecaster
cargo test -p kallbet-ai --test forecaster -- --nocapture
```

`feature_golden.json` is written by the Rust test itself
(`KALLBET_REGENERATE_FEATURE_GOLDEN=1 cargo test -p kallbet-ai --test feature_golden`).
