# Running the AI sidecar

`kallbet-ai` is an optional second program next to KallBet. It signs in as **Bot Users** (the AI Oracle, "Market Favourite", "VRS Baseline"), joins your Leagues through their Invite Links, and writes Predictions and Pick'ems over KallBet's HTTP API. It never touches KallBet's database; it keeps its own SQLite file. Design: spec #21 and `docs/agents/codebase.md` ("AI Sidecar" onwards). This page is the operator's runbook.

Two ways to run it, with the same binary and the same configuration file format:

| | Where | Subscriptions |
|---|---|---|
| **Local** | your workstation, against `https://kallbet.kulunchick.tech` (or a local KallBet) | your already signed-in `claude`, `codex`, `agy` |
| **VPS** | the `sidecar` service of `docker-compose.yml` (profile `sidecar`) | CLIs signed in once inside the container, or an OAuth proxy, or API keys |

Plain `docker compose up -d` does not start the sidecar: the existing `kallbet` + `chrome` stack is unchanged.

## Forecaster models (#65)

`kallbet_ai::forecaster` loads the research forecasters `lgbm-ext` (LightGBM on
`p3_all`) and `logreg-ext` (logreg on `p3_rw`) and evaluates them in Rust, with
no LightGBM or Python runtime. Nothing uses it live yet: the `forecaster`
promotion option, the Rationale and the anchor fallback are #72, and the live
features are #70. The default profile is unchanged.

A model is a metadata JSON with:

- `version` (1), `name`, and `cutoff`: only Matches whose result was known
  strictly before it trained the model;
- `features` and `antisymmetric`: the column order and which columns negate
  when the teams swap. `Forecaster::load` refuses a model whose order or flags
  differ from `forecaster/features.rs`, the order the live features emit;
- `training_rows` and `data_sha256`: SHA-256 over the feature names, Match
  ids, features (little-endian f64) and labels of the training rows;
- logreg: `intercept`, `coefficients`, `means`, `scales`; LightGBM: `booster`
  (a file name in the same directory) and `booster_sha256`, checked at load;
- `params` and `source` (research revision, archive, library versions) for
  the record.

`predict(row)` takes a row in `features()` order and returns both orientations
and the symmetric `(f(x) + 1 - f(swap x)) / 2`, clipped to `[1e-6, 1 - 1e-6]`.
For LightGBM, NaN is a missing value: each split routes it by its missing type
(`None`: read as 0, `Zero`, `NaN`), and any |x| <= 1e-35 reads as 0, as
LightGBM's dense-row reader does. Routing follows `Tree::NumericalDecision`
and `Tree::CategoricalDecision` of the
[LightGBM tree](https://github.com/microsoft/LightGBM/blob/v4.6.0/include/LightGBM/tree.h);
the exported models have no categorical splits, so only unit tests cover those.
Logreg needs the research features' fills and refuses non-finite values.

Export from a checkout of `Kulunchick/ml-forecaster` with its Python
environment (LightGBM 4.7.0, scikit-learn 1.9.1). The archive is read-only;
keep `KBML_CACHE` and `--out` outside it.

```sh
python sidecar/scripts/export_forecaster.py --research /path/to/checkout/research/ml --cutoff 2026-11-01T00:00:00Z --out sidecar/tests/fixtures/forecaster
cargo test -p kallbet-ai --test forecaster -- --nocapture
```

The committed fixture (`sidecar/tests/fixtures/forecaster`) is that export.
`parity.json` holds 200 in-scope Matches sampled across the training history
for both models, plus 40 LightGBM rows with cells set to NaN, 0, ±1e-40 and
1e-36, each with Python's forward, reverse and symmetric probabilities. The
test asserts all three within `1e-6` on every row. The rows check inference,
so overlap with the training set is intended.

### Live inputs still missing

The market and Valve feeds provide the anchor inputs, and PandaScore supplies
format and tier. Both models also need cross-Event results history (series Elo,
form, head-to-head, rest), HLTV match records (at least played maps, for map
Elo and map pool) and weekly HLTV rankings. `lgbm-ext` also reads match-page
context: rank badges, rosters, player stats, vetoes and side scores. Until #70
computes these as of the Match cutoff, the live bot keeps the anchor.

### Feature store design

- A collector-fed SQLite store in the sidecar database (#69): finished Matches
  of all tiers from PandaScore, HLTV match records and pre-Match pages, and
  dated HLTV ranking editions. Every row keeps its source ids, a payload digest,
  `fetched_at` and `finished_at`; collectors upsert idempotently in
  transactions and keep cursors, so an interrupted batch resumes.
- Corrections are new observations with their own availability time, never
  edits. Backfilled rows without a trustworthy availability time carry their
  first observation time.
- Feature computation reads one snapshot and only rows finished strictly
  before the Match cutoff (AsOf), emits the columns in `forecaster/features.rs`
  order, and the retrain job (#71) trains on the same canonical ids, so a
  model's `data_sha256` names exactly the rows it saw.

## 1. Secret and Invite Links (both ways)

1. **Generate the shared secret** once and keep it out of git:
   ```sh
   openssl rand -hex 32
   ```
   Put it in the server's `kallbet.env` as `KALLBET_BOT_SECRET=...` and recreate `kallbet` (`docker compose up -d --force-recreate kallbet`). Until it is set the server answers `503 bot_auth_unavailable` and no Bot User can register. The sidecar needs the **same** value as `KALLBET_BOT_SECRET` (local `.env`, or `sidecar.env` on the server).
2. **Invite Links.** A League Admin opens the League in KallBet and copies its Invite Link (`https://kallbet.kulunchick.tech/join/<code>`). Put it in the `invite_links` of each bot in the sidecar configuration. The sidecar joins every configured League (it tries each link on every tick) and ignores Leagues it already belongs to. A link that no longer works (the League Admin reissued it: `invite_invalid`, or the League is archived: `league_archived`) is logged once per run (`Invite Link no longer works`, naming the bot and the link's place in its list, never the code), skipped until the next restart, and never stops the bot's other Leagues. **Kicking a bot is not enough to keep it out**: like any Member, a kicked bot rejoins through a link that still works, here on its next tick. To remove a bot, kick it and reissue the Invite Link (or delete the link from the configuration and restart the sidecar). An Invite Link is a credential: keep the configuration file private (it is git-ignored under the names below) and reissue the link in KallBet if it leaks.
3. **Configuration file.** Start from one of `deploy/sidecar/`:

   | File | For |
   |---|---|
   | `sidecar.local.example.json` | a workstation: relative paths, `platform_url` is the public site |
   | `sidecar.compose.example.json` | the Compose service: `/data/...` paths, `platform_url` `http://kallbet:8095`, `claude`/`codex`/`antigravity` CLIs |
   | `sidecar.proxy.example.json` | the Compose service with an OAuth/API proxy instead of CLIs (small image) |

   Each has the three profiles: **AI Oracle** (`HybridAnchored`, Claude as Market Advocate, Codex as Devil's Advocate, Antigravity as Chief Arbiter, each falling back to the other two), **Market Favourite** (`MarketOnly`) and **VRS Baseline** (`VrsOnly`); the two baselines make no LLM calls. Drop any bot you do not want. Replace `REPLACE_WITH_INVITE_CODE`. The `debate` section tunes the Oracle (all keys optional; `docs/agents/codebase.md`, "HybridAnchored and the Debate"): `mode` (`tiered`, `always`, `never`), `lopsided`, the three seats' provider order, and `market_step_pp` (default 1): stored LLM answers are reused while the market line stays inside that many percentage points, which is what keeps quota use low between ticks. An LLM adjustment only counts with an evidence URL taken from the dossier (or, for a bot in `llm.web_search_bots` with live web access, from `hltv.org` or `liquipedia.net`); the examples leave `web_search_bots` empty, so the Oracle works from the dossier alone. A bot may instead run a Candidate Signal the Signal Lab promoted (`docs/agents/codebase.md`, "Promotion"): `"policy": {"Promoted": {"name": "rating_calibration", "report": "lab/report.json"}}`, where `report` is a `report.json` written by `kallbet-ai lab` and `name` is a signal marked `promote` in it, or `combination` for its frozen combination; a name the report did not promote stops start-up with the reason. Only `rating_calibration` and `learned_weights` compute live: the others read inputs the live sidecar has no port for (the results history, played maps and vetoes, the venue, rosters, player statistics, price histories), so a bot selecting one, or a combination with one (the research report's frozen `own_rating`), submits the anchor's pick for every Match and its Rationale and audit say why. A live results history is not wired: the sidecar's live ports read the KallBet server's own Matches and the odds, context and Valve feeds, none of which gives the completed cross-Event results the lab's `own_rating` was fitted on, so building one would mean a new collector, not a cheap adapter. The examples select none. Event-specific parts for PGL Major Singapore 2026 are the HLTV Event id `8302` in `context.liquipedia_pages` and in the odds variables below.
4. **Environment.** `deploy/sidecar/sidecar.env.example` lists every variable with its default and what it does. The ones that matter: `KALLBET_BOT_SECRET`, `SIDECAR_CONFIG`, and for market odds `ODDSPAPI_API_KEY` with `SIDECAR_ODDSPAPI_TOURNAMENTS` and `SIDECAR_POLYMARKET_TAGS` (without them the odds chain skips that source, and `MarketOnly` falls back to VRS).
5. **Valve standings.** Both baselines and the Oracle's statistical side need Valve's regional standings. `deploy/sidecar/fetch-vrs.sh <dir>` downloads the global snapshots (needs `curl`, no key) and skips the ones it already has. The sidecar lists its `vrs_files` directories again every 10 minutes while running and reads any new snapshot, so no restart is needed: run the script on a schedule. Valve publishes on the first Monday of a month; a daily run costs two GitHub API requests (of 60 an hour). On the VPS, in the deploy user's crontab:
   ```
   17 6 * * * cd /opt/kallbet && ./fetch-vrs.sh vrs >> vrs/fetch.log 2>&1
   ```
   Locally, the same with your checkout and its `vrs` directory (or Task Scheduler on Windows). `kallbet-ai` logs `vrs: new snapshot loaded` when it picks one up.

## 2. Local run (workstation)

```sh
cp deploy/sidecar/sidecar.local.example.json sidecar.local.json    # edit the Invite Links
cp deploy/sidecar/sidecar.env.example .env                          # set KALLBET_BOT_SECRET
deploy/sidecar/fetch-vrs.sh vrs
cargo run --release -p kallbet-ai
```

`.env` in the working directory is read automatically. The first tick happens at once, then one per `SIDECAR_TICK_SECONDS` (60). Ctrl-C stops it cleanly. `cargo run -p kallbet-ai -- run --once` does a single tick and exits (non-zero if it failed): good for a first check.

**Subscriptions locally:** sign each CLI in once, the way you normally do; the sidecar starts them as subprocesses with their tools disabled and uses your login.

```sh
claude auth login        # Claude subscription
codex login              # or: codex login --device-auth
agy                      # sign in on first start
```

On Windows an npm `.cmd` shim is not found by name: give the full path of the executable as `binary` in the provider (`"claude": {"kind": "claude", "binary": "C:\\...\\claude.exe"}`).

To try it against a local KallBet instead, set `platform_url` to `http://localhost:8095`, use the server's `KALLBET_BOT_SECRET` from its `.env`, and take Invite Links from that instance.

## 3. VPS run (Docker Compose)

Files go in the deploy directory (`/opt/kallbet`) beside `docker-compose.yml` and `kallbet.env`:

```sh
cd /opt/kallbet
cp sidecar.compose.example.json sidecar.json          # edit the Invite Links; chmod 600
cp sidecar.env.example sidecar.env                    # set KALLBET_BOT_SECRET, ODDSPAPI_API_KEY; chmod 600
mkdir -p vrs && ./fetch-vrs.sh vrs                    # Valve snapshots, bind-mounted read-only
```

(`deploy.sh` with `KALLBET_DEPLOY_SIDECAR=true` ships `Dockerfile.sidecar`'s image and these example files next to the compose file; it never copies `sidecar.json` or `sidecar.env`, which stay on the server.)

Choose the image with `KALLBET_AI_TARGET` (shell or `/opt/kallbet/.env`):

- `sidecar` (default, about 15 MB): the binary and its baseline bots, plus any `http` LLM provider. Use it with `sidecar.proxy.example.json`.
- `sidecar-cli` (about 400 MB more): adds Node.js and the `claude` and `codex` CLIs, pinned in `Dockerfile.sidecar`. **`agy` is not packaged** (this repository bundles no Antigravity install); in this image an `antigravity` provider is simply "not configured" and every chain skips it, so the Oracle debates on Claude and Codex. To use Antigravity on the VPS, run it behind an `http` provider.

```sh
docker compose --profile sidecar up -d --build sidecar      # or ship the image with deploy.sh
```

The container runs as an unprivileged user with a persistent volume `sidecar-data` on `/data`: the SQLite file (`/data/sidecar.db`, every dossier and debate turn, append-only), the heartbeat, and `$HOME=/data/home`, where the CLIs keep their sign-in. Logs are capped at 3 files of 10 MB.

### Authenticating the subscriptions on the VPS

**CLI image (`sidecar-cli`).** Sign in once inside the container; the credentials land on the volume and survive restarts and upgrades:

```sh
docker compose --profile sidecar run --rm -it --entrypoint claude sidecar auth login
docker compose --profile sidecar run --rm -it --entrypoint codex  sidecar login --device-auth
```

Each prints a URL; open it in any browser, sign in, paste the code back if asked. Check with `... --entrypoint claude sidecar auth status` and `... --entrypoint codex sidecar login status`. A subscription whose session expires makes its provider fail with `Auth`; the chain moves to the next one and the log says so (`llm: provider failed`). Sign in again the same way.

**OAuth proxy or API key (small image).** Run a lightweight subscription gateway as another service on the `internal` network (or use an API key), then point a provider at it:

```json
"llm": {"providers": {"proxy": {"kind": "http", "api": "anthropic",
        "base_url": "http://llm-proxy:8080/v1", "model": "claude-opus-5-5",
        "api_key_env": "KALLBET_AI_LLM_API_KEY"}}}
```

`api_key_env` names the variable that holds the key (set it in `sidecar.env`); leave it out for a proxy that holds the subscription itself. `api` is `anthropic` or `openai`. See `sidecar.proxy.example.json` and "LLM Runtimes" in `docs/agents/codebase.md`. Which proxy to run is your choice; the sidecar only needs an Anthropic- or OpenAI-compatible `/v1` endpoint.

## 4. Verify

| Check | How |
|---|---|
| Server accepts bots | `curl -s -o /dev/null -w '%{http_code}\n' -X POST https://kallbet.kulunchick.tech/api/auth/bot -H 'Authorization: Bearer wrong'` is `401` (`503` means `KALLBET_BOT_SECRET` is unset on the server) |
| Config and secret are right | `kallbet-ai run --once` (VPS: `docker compose --profile sidecar run --rm sidecar run --once`) logs `single tick ok` and exits 0 |
| Loop is alive | `docker compose --profile sidecar ps`: `sidecar` is `healthy`. Or `docker compose --profile sidecar exec sidecar kallbet-ai health`: `healthy: last activity 12 s ago, 0 failed ticks in a row`. It turns unhealthy after 30 minutes without a tick, or 10 failed ticks in a row (`SIDECAR_HEALTH_*`). |
| Bots joined | the three bots are among the League's Members, and their Predictions carry the bot badge after Reveal |
| Predictions arrive | after the first tick with an open Match, each bot has a Prediction in the League (hidden until Reveal) |
| Logs | `docker compose logs -f sidecar` shows `kallbet-ai starting`, then `tick ok submitted=N elapsed_ms=...` once per tick. `SIDECAR_LOG=debug`, `SIDECAR_LOG_FORMAT=json` for more or for machine-readable lines |

**Shutdown.** `SIGINT` and `SIGTERM` (what `docker stop` sends) end the loop at once and exit 0. A tick in progress is dropped, which is safe: every step is recorded in the audit file first, and a child CLI process dies with its tick. The next start continues from the audit.

**Secrets in logs.** The Bot secret, API keys, bearer tokens, `apiKey=` style query values and Invite Link codes are removed from every log line, and `Debug` output of the types that hold them shows `[REDACTED]`. Every environment variable whose name contains `SECRET`, `TOKEN`, `KEY` or `PASSWORD` is removed by value as well. Prompts and dossiers are not logged.

## 5. Operating notes

- **One sidecar per Bot identity.** Two processes with the same `bot_key` revoke each other's token on every registration: each one registers again on the 401 it then gets, so they keep revoking each other. Do not run the local sidecar and the VPS one with the same bot keys at once; use different `bot_key`s to compare.
- **Quota.** A subscription that hits its limit opens that provider's breaker for `llm.cooldown_minutes` (30) and the chain fails over (Claude → Codex → Antigravity). OddsPapi is capped at 200 requests a month by the sidecar itself, of which Drafts may use 150 so the pre-Hard-Lock refresh (one batch at most 10 minutes old, `SIDECAR_ODDS_PRELOCK_MAX_AGE_SECONDS`) keeps 50; one Major needs at most about 166 (arithmetic in `docs/agents/codebase.md`, "Odds and MarketOnly"). When the cap is reached the chain uses Polymarket, then Kalshi. Do not run a local sidecar with the same OddsPapi key beside the VPS one: they share the account's 250.
- **Upgrade.** `deploy.sh` (with the sidecar switch) or `docker compose --profile sidecar up -d --build sidecar`. The volume keeps the audit file and the CLI sign-in. Migrations of the audit file only move forward.
- **Stop for good.** `docker compose --profile sidecar stop sidecar`. The bots stay Members; kick them in the League if they should go.
- **Backtest.** The retrospective benchmark is a subcommand (`kallbet-ai backtest`, ticket #31).
- **HLTV collection (ticket #68).** Off unless `SIDECAR_HLTV_ENABLED=true` and the image was built with `KALLBET_AI_FEATURES=hltv-impersonate` ([`deploy.md`](deploy.md), "HLTV impersonation build"). The budget (`SIDECAR_HLTV_DAILY_BUDGET`, 400 requests per UTC day), connections (`SIDECAR_HLTV_CONCURRENCY`, 1) and spacing (`SIDECAR_HLTV_MIN_INTERVAL_SECONDS`, 9, at least 4) are in `sidecar.env`. The first 403, 429 or Cloudflare challenge stops every HLTV request until you clear it, also across restarts; `kallbet-ai health` turns unhealthy meanwhile. Optionally `SIDECAR_ALERT_TELEGRAM_BOT_TOKEN` and `SIDECAR_ALERT_TELEGRAM_CHAT_ID` send a Telegram message when a stop opens and when it is cleared. `kallbet-ai hltv status` shows the stop and today's requests, `kallbet-ai hltv clear-stop --note "<why>"` clears it (in the container: `docker compose --profile sidecar exec sidecar kallbet-ai hltv ...`).

## 6. Where to pick (operator tool)

`kallbet-ai forecast` shows the forecaster's own view of the upcoming Matches: for each PandaScore upcoming Match of the feature store with both teams known, the start (UTC), format, teams, P(team A wins), the pick, the model variant and version, and the fallback reason when the anchor had to decide. It reads only the feature store and the model files: it never reads a Prediction of a League member or a bot, and it does not call KallBet.

```text
kallbet-ai forecast [--event HLTV_EVENT_ID | --days N] [--variant ensemble|lgbm-ext|logreg-ext]
                    [--json] [--collect] [--db FILE] [--models DIR] [--tier s|a|b|c]
```

- **Window.** `--days N` (default 2): Matches starting within N days. `--event ID`: the KallBet Event (HLTV event id). Upcoming rows carry no HLTV id, so the event is mapped to its PandaScore serie through the stored HLTV records of that event that are linked to finished Matches; every upcoming Match of that serie is listed. An event with no linked record yet is refused (use `--days`).
- **Defaults.** `--db`, `--models`, `--variant` and `--tier` come from `SIDECAR_CONFIG`, from the first `Forecaster` bot (`models`, `variant`, `event_tier`), and the database is `feature_store` or else `audit_file`. Without such a bot the defaults are `ensemble` and tier `s`, and `--models` is required. The models are loaded as the live bot loads them: the newest version that loads.
- **Forecast.** It runs at cutoff = now, with the Pick'em hook's request (`LiveForecaster::pairwise`: teams by `team_key`, no Match page) and the Event tier that PandaScore lists. When the forecaster cannot predict (no model file, a team with no finished Match in the store, ...), the anchor decides. The anchor is the newest market quote and Valve estimate in the store, blended as the live anchor, and the reason is printed. With neither, there is no pick.
- **Coin flip.** `near_coin_flip` = max(p, 1 − p) < 55%. This is the catch-up rule: take the underdog there only while behind the League leader.
- **Exact score.** The most likely scoreline when maps are independent, from the series p (q from p = q²(3 − 2q) for a Bo3 and p = q³(10 − 15q + 6q²) for a Bo5). A Bo3 is always the favourite 2-0. A Bo5 is 3-1 when q < ⅔, else 3-0. A Bo1 has none. Research (`SCORE_MVP.md`, branch `Kulunchick/ml-score-mvp`): 41.4% exact hits on scored S/A Bo3.
- **MVP.** The best point-in-time form on the predicted winner, with the top 3. The candidates are the team's five in its newest HLTV record of the store. Form is the decayed series rating (half-life 120 days, prior 1.0 with weight 2), with decayed ADR breaking ties. A record counts once its Match finished; an unlinked one counts 12 h after its start. `no lineup data` means the store has no such record of five for the team. Research: 26.0% top-1 and 52.9% top-3 for the model; this simple rule gets 24.8% and 50.1%.
- **`--collect`** first runs the PandaScore upcoming pass (`PANDASCORE_TOKEN`, forced even if one ran within the hour). It runs the HLTV pass only with `SIDECAR_HLTV_ENABLED=true`, and then through the shared guard (stop rule, daily budget). Otherwise it sends no HLTV request.
- **Output.** A table by default. `--json` prints stable machine output (`"schema": "kallbet-forecast/1"`, a breaking change bumps the number). `stale` marks a Match that the latest upcoming pass no longer listed, which may mean it moved or was cancelled.

In the container: `docker compose --profile sidecar exec -T sidecar kallbet-ai forecast` (in `/opt/kallbet`).

**On the server it works only after the spec #67 deploy and the feature-store backfill.** It needs the image with `forecast`, the `fs_*` tables backfilled (`kallbet-ai feature-store backfill`, [`deploy.md`](deploy.md)), an upcoming list (`feature-store collect`, or `--collect`) and published models under `/data/forecaster/models`. Before that, it either fails (`unknown command "forecast"`) or prints no Matches, or every Match falls back with its reason.

### From Windows: `scripts/kallbet-picks.ps1`

The script runs the command with `--json` and prints a compact coloured table: time (local time zone), Match, pick with %, `coin flip` flag, score, and MVP (top-3). It works in Windows PowerShell 5.1 and later.

```powershell
# On the server, over ssh: host, key and known-hosts from parameters or env (never hard-coded or printed)
$env:KALLBET_SSH_HOST = 'deploy@your-server'
$env:KALLBET_SSH_KEY = "$HOME\.ssh\kallbet_ed25519"
$env:KALLBET_SSH_KNOWN_HOSTS = "$HOME\.ssh\kallbet_known_hosts"
.\scripts\kallbet-picks.ps1                        # next 2 days, the live bot's variant
.\scripts\kallbet-picks.ps1 -Days 1 -Variant lgbm-ext
.\scripts\kallbet-picks.ps1 -Event 8040            # one KallBet Event
.\scripts\kallbet-picks.ps1 -Collect -Json         # refresh the upcoming list, raw JSON

# Locally, against a local sidecar database and models directory
.\scripts\kallbet-picks.ps1 -Local -DbPath .\sidecar.db -Models .\forecaster\models
```

On the server it runs `cd /opt/kallbet && docker compose --profile sidecar exec -T sidecar kallbet-ai forecast --json ...` through `ssh -T -o BatchMode=yes`. `-RemoteDir` changes the directory. With a known-hosts file, `StrictHostKeyChecking=yes` is set. `-Local` defaults to `target\release\kallbet-ai.exe` (`-Binary` overrides it), and `-DbPath` / `-Models` default to `KALLBET_SIDECAR_DB` / `KALLBET_MODELS_DIR`.
