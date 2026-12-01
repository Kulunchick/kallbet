# Forecaster Pick'em reference (#74)

`stages.json` holds the 28 completed Swiss Stages of the research Pick'em replay
(`research/ml/FORECASTER.md` and `PICKEM.md` on `Kulunchick/ml-forecaster`), as
`kbml.pickem_check` simulates them: teams in Python's order with their HLTV ids,
opening pairs, format by (wins, losses) bucket, initial seed ranks, and the
`lgbm ext` pairwise probabilities the replay used (`values`: 120 Bo1, then 120
Bo3, pairs in `numpy.triu_indices(16, 1)` order). `python` is what
`pickem_check.evaluate_strategy` made of them with 200,000 runs and seed 33:
per-team P(3-0), P(0-3), P(3-1/3-2) (`marginals`), and the strategy A and B
slips (roles per team: 0 = 3-0, 1 = 0-3, 2 = advance, 3 = unpicked) with their
simulated expected points, P(>=5) and the real number correct. The values,
P(>=5) and correct counts equal the replay's cache
(`target/ml-cache/forecaster-pickem.pkl`) exactly; B reaches five on 14 of 28.

Regenerate from the repo root with the research checkout's Python environment
(needs the research archive for the Stage manifests). The exporter imports
`kbml`, which lives only on the research branches, so it was removed from the
tree in the release PR; it is kept in history at `b1021ca` (on
`origin/spec-67-live-forecaster`):

```sh
git show b1021ca:sidecar/scripts/export_pickem_fixture.py > target/export_pickem_fixture.py
PYTHONPATH=<ml-forecaster checkout>/research/ml <that checkout>/research/ml/.venv/Scripts/python \
    target/export_pickem_fixture.py <ml-cache>/forecaster-pickem.pkl \
    sidecar/tests/fixtures/pickem_forecast/stages.json
```
