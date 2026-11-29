# Forecaster feature parity fixture

`features.json.gz` contains 150 archived tier S–C Matches and five hypothetical
pairings. The Python reference is `kbml` at commit
`f9efe270d52f8104608b471d1621edf166c27f31` of `Kulunchick/ml-forecaster`.
The exporter uses the extended research archive and stores the model's feature
order and raw vectors. Each test case shares the same historical rows.

Regenerate the fixture with the research checkout's Python environment. Set
`PYTHONPATH` to that checkout's `research/ml` directory and run from the repo root.

```sh
python sidecar/scripts/export_feature_fixture.py D:/Projects/KallBet/target/research-archive-ext sidecar/tests/fixtures/forecaster/features.json.gz
```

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
uv run --no-project --with lightgbm==4.7.0 --with numpy python sidecar/scripts/export_pick_fixture.py sidecar/tests/fixtures/forecaster
```
