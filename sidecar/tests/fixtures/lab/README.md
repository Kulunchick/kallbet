# Signal Lab report fixture

`research-report.json` is the part of the Signal Lab report on the research archive (spec #33,
ticket #48, protocol `signal-lab/4`, seed 33, 2000 Event resamples, 90%, floor 100) that
`kallbet_ai::promotion::Promotion::load` reads: the protocol fields, the archive digest, the fitted
`deployment` parameters, `selection.frozen` and each Candidate Signal's `name`, `verdict` and
`reason`. Every value is copied unchanged; the per-Event numbers, intervals, tier view and
qualifier view are left out. `tests/promotion.rs` loads every promoted criterion and the frozen
combination from it.

The full report (`report.json`, about 90,000 lines) was committed as `docs/lab/research/report.json`
until the release PR; read it with:

```sh
git show b1021ca:docs/lab/research/report.json
```

`b1021ca` is on `origin/spec-67-live-forecaster` (and on `origin/spec-33-signal-lab` as `cd404a2`).
To make a new one, run the lab over the research archive (not in the repository; see
`docs/research/archive.md`) and trim it:

```sh
cargo run --release -p kallbet-ai -- lab --archive <ARCHIVE> --out target/lab-research --seed 33
python -I - <<'EOF'
import json
r = json.load(open('target/lab-research/report.json', encoding='utf-8'))
out = {k: r[k] for k in ['protocol_version', 'seed', 'resamples', 'level', 'min_matches',
                         'archive_digest', 'archive_files']}
out['deployment'] = r['deployment']
out['selection'] = {'frozen': r['selection']['frozen']}
out['candidates'] = [{'name': c['name'], 'verdict': c['verdict'], 'reason': c.get('reason')}
                     for c in r['candidates']]
with open('sidecar/tests/fixtures/lab/research-report.json', 'w', encoding='utf-8', newline='\n') as f:
    json.dump(out, f, indent=2, ensure_ascii=False)
    f.write('\n')
EOF
```

A bot configured with `"policy": {"Promoted": {"name": ..., "report": ...}}` reads the same fields,
so the trimmed file also works as its `report`.
