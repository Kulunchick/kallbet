# Research archives

The research ran on local archives of public data. None of them is in the repository; they live
on the operator's workstation under `target/`. The live sidecar does not need them: its Rust
collectors (#69) fill the feature store, and `kallbet-ai feature-store backfill --archive <dir>`
seeds it once from the extended archive (`docs/deploy.md`, "Forecaster retraining").

| Archive | What | Made by |
|---|---|---|
| `sidecar/tests/fixtures/backtest` (in the repository) | 6 Majors, 272 files: the small saved archive the tests and `kallbet-ai lab` replay by default | `sidecar/scripts/collect_backtest.py` (#31) |
| `target/research-archive` | Tier S and A, 2024-07-29 to 2026-11-15: 62 Events, 2288 Matches, PandaScore, Valve standings, Liquipedia rosters and played maps, market histories, HLTV match pages | `collect_research.py`, `collect_market.py`, `collect_liquipedia_maps.py`, `kallbet-ai hltv-collect` |
| `target/research-archive-t48-snapshot2` | Frozen copy of the above, 2026-11-26 20:45 UTC, SHA-256 `a556cc44…` over 15,405 replayed files. The Signal Lab's research run and phases 1 and 2 of the learned models read it | copy |
| `target/research-archive-ext` | The snapshot plus training-only rows: tier S/A 2023-09 to 2024-07, tier B and C 2024-08 to 2026-11-25, qualifiers, the weekly HLTV ranking (2023-09-25 to 2026-11-23), 11,214 HLTV match pages (W5 recovery). The learned forecasters and the feature-store backfill read it | the same collectors with wider options, `kallbet-ai hltv-collect --ranking-*` |

## The collectors

The Python collectors were removed from the tree in the release PR: production never ran them and
no test needs them. They are kept in history:

```sh
git show b1021ca:sidecar/scripts/collect_research.py      > sidecar/scripts/collect_research.py
git show b1021ca:sidecar/scripts/collect_market.py        > sidecar/scripts/collect_market.py
git show b1021ca:sidecar/scripts/collect_liquipedia_maps.py > sidecar/scripts/collect_liquipedia_maps.py
git show b1021ca:sidecar/scripts/test_collect_research.py > sidecar/scripts/test_collect_research.py
git show b1021ca:sidecar/scripts/test_collect_market.py   > sidecar/scripts/test_collect_market.py
```

`b1021ca` is on `origin/spec-67-live-forecaster`. `collect_research.py` imports
`collect_backtest.py`, which stays in `sidecar/scripts/`, so restore the files beside it. The
options that widened the archive into `research-archive-ext` (`--tiers`, `--from`, `--sources`,
`--panda-interval`, `--resolve`) are on `origin/Kulunchick/ml-data` (`26c47cf`,
`docs/research-archive.md`, "Extending the archive for training data"). The HLTV collector is Rust
and stays: `kallbet-ai hltv-collect` (`sidecar/src/adapters/hltv_research/`), now on the shared
guarded client of #68.

### Collecting the research archive

```sh
python sidecar/scripts/collect_research.py --until 2026-11-25 \
  --market-plan target/market-plans/plan.json --market-tournaments target/market-plans/tournaments.json \
  --ssh-host USER@HOST --ssh-key PATH --known-hosts PATH
cargo run -p kallbet-ai -- backtest --archive target/research-archive --out target/research-report
```

With `--market-plan` the same command also runs the market collection of `collect_market.py`
into the archive (OddsPapi fixtures and Pinnacle history when the env file has
`ODDSPAPI_API_KEY`; Polymarket and Kalshi through the approved remote given by `--ssh-host`,
`--ssh-key` and `--known-hosts`) and prints its requests per market source under its own caps
(`--oddspapi-run-cap`, `--oddspapi-month-cap`, `--remote-run-cap`); a skipped source or a reached
cap makes the run partial. Without `--market-plan` it says that no market history was collected.

Repeat the collection command with the same date to resume. An exit status of 2 indicates partial
coverage. The daily UTC caps default to 100 PandaScore requests, 60 Valve requests (GitHub) and
100 Liquipedia requests (`--panda-cap`, `--valve-cap`, `--liquipedia-cap`). Each attempt counts
before transport, including failures; cached requests consume zero. Supply `PANDASCORE_TOKEN` in
the environment or use `--env PATH`.

### Layout

Root payloads use gzip. The PandaScore stage responses keep both schedule fields, results and game
records as supplied. The dated tournament catalogs under `catalog/` retain tier, type, region and
dates, including null fields when the source has no value. Valve's commit and tree under
`catalog/` identify the global standings files. `roster-<serie_id>-<UTC date>.json.gz` holds the
last available Liquipedia revision before that day began. `sources.tsv` gives the relative path,
public request URL, retrieval time in UTC and SHA-256 of each uncompressed source payload. Keep the
SQLite collector ledger (`collector.db`) when resuming. Replay (`kallbet-ai backtest`,
`kallbet-ai lab`) reads the root payloads, writes their digest to its report, and gives rating,
market and roster coverage for the scored Matches.

**Played maps from Liquipedia** (`collect_research.py --maps-only`, #36): one MediaWiki revision
request per completed Stage, saved as `maps-<tournament_id>.json.gz` with CC-BY-SA 3.0 attribution
in `sources.tsv`; shared Liquipedia budget, custom User-Agent, gzip, at least 2.1 s apart. For
Stages without a verified path pass `--stage-titles PATH` (JSON keyed by PandaScore tournament id).
The replay links played maps by Stage and normalised team pair, checks the series score and needs
a recorded PandaScore finish; map outcomes are dated by that finish.

**HLTV match pages** (`kallbet-ai hltv-collect`): parsed `hltv-match-<id>.json` records and raw
pages under `hltv/` or `hltv/matches/`. The lab links each complete veto to a finished PandaScore
Match by team pair, start time (within ±6 hours) and result.

The live sidecar keeps dated RSS items under `rss:item` in its audit database.
`Audit::news_before(cutoff)` returns items whose publication and first fetch both predate the
cutoff.
