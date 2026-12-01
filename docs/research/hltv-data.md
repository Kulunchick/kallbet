# HLTV data: Rating 3.0 audit, link recovery, demo pilot (W5)

**Question.** Three data questions before using more HLTV data: (1) is HLTV's Rating 3.0 on old
match pages point-in-time safe as rolling history? (2) can Matches without a Liquipedia page or
with a failed parse be linked to HLTV pages? (3) what does collecting CS2 demos cost?

**Code and data.** `docs/research-hltv-w5.md` and `sidecar/scripts/hltv_*.py`,
`sidecar/scripts/demo_pilot/` on `origin/Kulunchick/ml-data2` (`56e035e`). Outputs were written
under the extended archive's `derived/` directory (not in the repository). The `hltv_research`
parser fix for pages without a stats widget (`7be0a75`, with a test in
`sidecar/tests/hltv_research_parser.rs`) is on that branch only, not in this repository. This was
an audit, not a test: no primary was declared.

## 1. Rating 3.0 audit (saved pages only, no request)

11,214 saved HLTV match pages (10,643 with player statistics), 1,046,145 player × scope × side rows.

- Two layouts: Rating 2.0 for Matches up to 2023-10-08 (93 pages; eco-adjusted columns are
  placeholders) and Rating 3.0 from 2023-10-16 (10,550 pages; Swing, eK−eD, eADR, eKAST real).
- The 3.0 values on old pages are recomputed with the current formula, not frozen at the time.
  Regressing Rating 3.0 on KPR, DPR, KAST, ADR and Swing per half-year gives the same coefficients
  from 2023H2 to 2026H2 (R² 0.959 to 0.963): one formula over the whole range, no break.
- Every page was fetched in a three-day window (2026-11-26 to 28), so a later HLTV revision of the
  formula cannot be detected from the archive.

| Field | Safe as rolling history of earlier Matches? |
|---|---|
| kills, deaths, ADR, KAST | yes, all dates |
| Rating 3.0, Swing, eK−eD, eADR, eKAST | yes from 2023-10-16, with a version flag; a small constant AsOf risk (constants fitted after the fact) |
| Rating 2.0 | no (other scale) |
| Anything of the Match itself (POTM, its own stats) | no, post-match |

## 2. Link recovery

Pages named by the past-matches and head-to-head widgets of saved pages were fetched (1,798 new
pages, 3,596 requests, 4 connections at ≥3 s each, 0 challenges); same-pair-same-day pages were
resolved by score; 566 of 570 raw-only pages now parse. Linked Matches: 7,526 → **9,306**; tier S/A
since 2024-08 linked: 1,900 → 2,070 of 2,276. The phase 5b and W6 studies use these links; the
bases barely moved ([signals.md](signals.md)).

## 3. Demo pilot

20 tier S/A Bo3 demos (50 maps, 1,152 rounds), one connection, 6 s spacing, no stop. Mean 653 MB
per Match download, 1.01 GB unpacked, about 75 s per demo end to end; sanity checks pass (pistol
win 0.50, second round after a won pistol 83%). Scaling to all in-scope Matches (1,932 with a demo
link) was estimated at about 1.4 TB transferred and 51 h. The value test that followed is
[demos.md](demos.md).

## Verdict

Rating 3.0 history is usable from 2023-10-16 with a version flag (phase 5b then found it adds
nothing to `lgbm-ext`). The link recovery made the HLTV-based studies more complete without
changing their results. On 2026-11-29 the HLTV demo CDN served Cloudflare challenges to both the
workstation and the server after about 400 GB in a day; demo collection stopped there.
