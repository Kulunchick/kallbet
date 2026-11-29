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
