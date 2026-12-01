# Saved HLTV Match pages

Real, unedited responses captured 2026-11-26 with the guarded iOS client.

| File | Source | Request | HTTP status | Captured (UTC) | Notes |
|---|---|---|---|---|---|
| `hltv-match-2394898-vitality-vs-fut.html.gz` | HLTV | `GET https://www.hltv.org/matches/2394898/vitality-vs-fut-iem-cologne-major-2026` (iOS-app probe #3, same fixed client) | 200 | 2026-11-26 | 881,745 B raw, gzipped unchanged. Finished Bo3 (Vitality 2–1 FUT, 2026-06-11): 3 maps with half scores, 7-step Bo3 veto, series + per-map player stats (K-D, eK-eD, Swing, ADR, eADR, KAST, eKAST, Rating 3.0). |
| `hltv-match-2394774-heroic-vs-sharks.html.gz` | HLTV | `GET https://www.hltv.org/matches/2394774/heroic-vs-sharks-iem-cologne-major-2026-stage-1` (iOS-app probe #4, same fixed client) | 200 | 2026-11-26 | 495,932 B raw, gzipped unchanged. Finished Bo1 (HEROIC 10–13 Sharks, 2026-06-02): Nuke with half scores, 7-step Bo1 veto, player stats. |

The real pre-Match captures below are from PGL Major Singapore 2026 Stage 3.
The operator used the guarded `kallbet-ai hltv-collect` client with the user
agent `hltv/2.13.2 (org.hltv; build:1; iOS 14.8.2) Alamofire/4.9.1`.
The hashes cover the original HTML before gzip compression.

| File | Source URL | Capture window (UTC) | Client | HTTP status | Raw HTML SHA-256 |
|---|---|---|---|---|---|
+| `hltv-match-2400756.html.gz` | `https://www.hltv.org/matches/2400756/falcons-vs-100-thieves-pgl-major-singapore-2026` | 2026-12-01 21:35–21:38 | Guarded iOS | 200 | `9fac7b759876b2770ed7b6cef3e3aa1d5e183047575a990d11d9fe0373e3e075` |
| `hltv-match-2400757.html.gz` | `https://www.hltv.org/matches/2400757/betboom-vs-nemiga-pgl-major-singapore-2026` | 2026-12-01 21:35–21:38 | Guarded iOS | 200 | `9aa5c2681d5adad24338236437a7fd913487bd53ccfd0c9ad308c6e569aa225b` |
| `hltv-match-2400760.html.gz` | `https://www.hltv.org/matches/2400760/vitality-vs-g2-pgl-major-singapore-2026` | 2026-12-01 21:35–21:38 | Guarded iOS | 200 | `f8dbc8db317d2fc8da284e2d4d162633be739840eb1e9bc9e35724dc9b62275e` |
