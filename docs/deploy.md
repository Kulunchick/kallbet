# Deploying KallBet

KallBet runs on one small VPS as a docker compose stack behind the server's existing Caddy, at `https://kallbet.kulunchick.tech` (the domain is behind Cloudflare). Nothing that identifies the server is committed: the deploy script takes the host from your environment or an untracked file.

## What runs where

| Piece | Where | Notes |
|---|---|---|
| `kallbet` | container, published on `127.0.0.1:8095` only | One Rust binary: API plus the built SPA. SQLite lives in the named volume `kallbet-data` (`/data/kallbet.db`, ADR-0002). |
| `chrome` | container, `chromedp/headless-shell:stable` | No published port. Reachable only from `kallbet` over the compose network. |
| Caddy | already on the server | Gets one site block (`deploy/Caddyfile.snippet`). |
| backups | host cron + `backups/` in the deploy directory | `deploy/backup.sh`, daily, 7 days kept. |
| `sidecar` (optional) | container, no port, compose profile `sidecar` | The AI sidecar (Bot Users). Not started by a plain `docker compose up -d`. Setup, logins and checks: [`sidecar.md`](sidecar.md). |

Files: `Dockerfile`, `.dockerignore`, `docker-compose.yml`, and `deploy/` (`deploy.sh`, `backup.sh`, `restore.sh`, `Caddyfile.snippet`, `deploy.env.example`).

The image is multi-stage (Node builds `web/dist`, Rust builds the binary on musl, the runtime is Alpine with the binary, the SPA and the `sqlite3` CLI), about 9 MB. The `chrome` image is about 160 MB and is pulled once. The deploy script keeps the two newest `kallbet` image tags on the server for rollback and prunes everything else.

## Configuration

The server's env file `kallbet.env` (in the deploy directory, never committed) holds the secrets:

```
BOT_TOKEN=...
BOT_USERNAME=...        # the bot's @username without the @, needed by the Telegram login button
PANDASCORE_TOKEN=...
KALLBET_BOT_SECRET=...  # optional: lets an AI sidecar register its Bot Users (long and random; unset = no Bot Users)
```

`docker-compose.yml` fixes the rest, so the env file cannot break them: `KALLBET_BIND=0.0.0.0:8095` (inside the container; the host side is loopback only), `DATABASE_URL=sqlite:///data/kallbet.db`, `KALLBET_DEV_LOGIN=false`, `KALLBET_CHROME_URL=http://chrome:9222`, `KALLBET_LOGO_DIR=/data/logos`.

**Chrome endpoint for the HLTV adapter (ticket #8):** `KALLBET_CHROME_URL`, set by compose to `http://chrome:9222`. Chrome's DevTools HTTP endpoint rejects a `Host` header that is neither `localhost` nor an IP, so the adapter resolves the service name to an IP before connecting (`src/sources/hltv/chrome.rs`). Local development without Docker can point it at any local Chrome or Edge started with `--headless=new --remote-debugging-port=9222`. Team logos are downloaded once into `KALLBET_LOGO_DIR` (on the data volume; they are not in the database backups and are simply re-downloaded if lost).

## First-time setup (once)

On the server (needs Docker with the compose plugin, and `ssh` access for you):

1. Create the deploy directory and the env file:
   ```sh
   sudo mkdir -p /opt/kallbet/backups && sudo chown -R "$USER" /opt/kallbet
   install -m 600 /dev/null /opt/kallbet/kallbet.env
   $EDITOR /opt/kallbet/kallbet.env      # BOT_TOKEN=..., BOT_USERNAME=..., PANDASCORE_TOKEN=...
   ```
   Use another directory if you prefer and set `KALLBET_DEPLOY_DIR` to match.
2. Run the first deploy from your machine (next section). It copies the compose file and scripts into the directory.
3. Caddy, in this order:
   ```sh
   sudo cp /etc/caddy/Caddyfile /etc/caddy/Caddyfile.bak-$(date +%Y%m%d)   # back it up first; adjust the path to where your Caddyfile lives
   sudo tee -a /etc/caddy/Caddyfile < deploy/Caddyfile.snippet               # or paste the block by hand
   sudo caddy validate --config /etc/caddy/Caddyfile
   sudo systemctl reload caddy
   ```
   If validation fails, restore the `.bak` copy. The server's Caddy already trusts Cloudflare's `CF-Connecting-IP`; the snippet does not touch that.
4. Schedule the backup (cron, as the user that can run docker):
   ```sh
   ( crontab -l 2>/dev/null; echo '17 3 * * * /opt/kallbet/backup.sh >> /opt/kallbet/backups/backup.log 2>&1' ) | crontab -
   ```
   This takes a backup at 03:17 server time. `backup.sh` deletes its own `kallbet-*.db.gz` files older than 7 days (`KALLBET_BACKUP_DAYS` changes that). Run it once by hand to see it work.
5. Manual steps outside the repo (owner only), see the last section.

## Deploying

On your machine, with Docker and `ssh` access:

```sh
cp deploy/deploy.env.example deploy/deploy.env      # once; git-ignored
$EDITOR deploy/deploy.env                           # KALLBET_DEPLOY_HOST, KALLBET_DEPLOY_DIR
deploy/deploy.sh
```

The same variables can be exported in the shell instead. The script: builds `kallbet:<git sha>`, copies `docker-compose.yml`, `backup.sh` and `restore.sh` to the server, checks that `kallbet.env` exists there, streams the image over ssh (`docker save | gzip | ssh ... docker load`), tags it `kallbet:latest`, runs `docker compose up -d`, then removes `kallbet` image tags beyond the newest two and runs `docker image prune -f`.

Check afterwards: `ssh <host> 'cd /opt/kallbet && docker compose ps'` (both services up, `kallbet` healthy) and `curl https://kallbet.kulunchick.tech/api/health` returns `{"status":"ok"}`.

Rollback: `ssh <host>`, then `docker tag kallbet:<previous-tag> kallbet:latest && cd /opt/kallbet && docker compose up -d`. Tags are listed by `docker images kallbet`. Migrations only move forward, so after a schema change roll back with a restore (below) rather than an older image.

Logs: `docker compose logs -f kallbet`.

## CI/CD

Since 2026-12-18 GitHub Actions builds and deploys the server image on every merge to `main`.

- `.github/workflows/ci.yml` runs on every pull request: `cargo test`, and in `web/` `npm run build` and `npm run check:locales`.
- `.github/workflows/image.yml` runs on `main`: it builds the `Dockerfile` image, pushes `ghcr.io/kulunchick/kallbet:<sha>` and `:latest`, then deploys over SSH.
- The deploy key is restricted on the server to one command, `deploy kallbet <40-char sha>` (forced command in the `studyflow-infra` repository, `deploy/ssh-entry.sh`). The server side is `deploy/kallbet-deploy.sh` there: it pulls the image, takes `docker-compose.yml`, `backup.sh` and `restore.sh` of that commit from this repository (the compose file is validated first), restarts `kallbet`, waits for the health check and rolls back to the previous image if it does not come up. The two newest image tags stay on the host.
- Repository secrets: `DEPLOY_HOST`, `DEPLOY_SSH_KEY`, `DEPLOY_KNOWN_HOSTS`; the workflow uses the GitHub environment `production`.
- The AI sidecar is not deployed by CI: it is a binary in `/opt/kallbet` run by the systemd unit `kallbet-ai`. The manual `deploy/deploy.sh` still works.

## HLTV impersonation build

The server's Event poller can adopt local fallback Matches using the upcoming entries in the existing HLTV `/matches` load. Look for `adopted local Match from HLTV listing` with the Event ID and both Match IDs. Debug logs report missing or ambiguous candidates and already-stored IDs.

HLTV collection on the server (spec #67) goes only through the shared `hltv-client` crate's iOS-impersonating transport (`wreq` on BoringSSL). It is a Cargo feature, off by default, so the default images do not change:

| Binary | Feature | Image |
|---|---|---|
| `kallbet-ai` | `hltv-impersonate` (forwards to `hltv-client/impersonate`) | `Dockerfile.sidecar`, build argument `KALLBET_AI_FEATURES=hltv-impersonate` |
| `kallbet` | `hltv-impersonate` (same forwarding) | `Dockerfile.hltv` (glibc, Debian): `deploy.sh` uses it whenever `KALLBET_SERVER_FEATURES=hltv-impersonate` is set |

The server uses the glibc/Debian image in `Dockerfile.hltv`. The musl build encountered Cloudflare challenges at 21:45 and 22:23 UTC on 2026-12-01. The glibc build also encountered a challenge at 00:07 UTC on 2026-12-02, after a burst of 148 requests in about 25 minutes under the old Match-detail cadence. The server now budgets 120 requests per UTC day, including redirect hops. The sidecar default is 400. An open server stop still requires an operator decision to clear it.

**Since 2026-12-04 the server loads Match pages through FlareSolverr** (compose service `flaresolverr`, `KALLBET_FLARESOLVERR_URL=http://flaresolverr:8191`, `src/sources/hltv/flaresolverr.rs`), not through the guarded `wreq` client. The headless Chrome of the Event pages was tried first: Cloudflare let it through on Event pages but not on Match pages (2026-12-04 17:22 UTC), while FlareSolverr was served the Match page in 10 s. Without `KALLBET_FLARESOLVERR_URL` Match pages go through that Chrome. Operator decision (2026-12-04), at the operator's own responsibility, after the guarded client's stop stayed open for two days and lineups and ratings had to be loaded by hand. A Chrome load that fails (a challenge that does not clear, a timeout) or a page that does not parse pauses Match details for 2 hours (`polls` key `match_details_backoff`, kept across restarts), then they try again; there is no permanent stop. Page loads are capped at 120 per UTC day (`hltv_daily_requests`). Watch `HLTV Match page through Chrome failed` in the logs. The open row in `hltv_stops` no longer blocks anything on the server.

To ship it, set `KALLBET_AI_FEATURES=hltv-impersonate` next to `KALLBET_DEPLOY_SIDECAR=true` in `deploy/deploy.env` (or the shell). `deploy.sh` passes it to `docker build --build-arg`. `docker compose --profile sidecar build` on the server reads the same variable from the shell or `/opt/kallbet/.env`. The binary is still copied to `/opt/kallbet` the usual way: `deploy.sh` streams the `kallbet-ai:<sha>` image over ssh, and compose starts it. Then turn collection on in `sidecar.env` (`SIDECAR_HLTV_ENABLED=true`, budget, concurrency, interval: see `deploy/sidecar/sidecar.env.example`).

**Build dependencies (BoringSSL, via `btls-sys`).** BoringSSL is compiled from source by its build script. The Alpine build stage installs these only when `KALLBET_AI_FEATURES` is set:

| Need | Alpine package | Why |
|---|---|---|
| CMake and make | `cmake`, `make` | BoringSSL's build |
| C and C++ compiler, libstdc++ | `g++` (with `musl-dev`) | BoringSSL is C/C++; the binary links `libstdc++` |
| Perl | `perl` | BoringSSL's assembly generators |
| Kernel headers | `linux-headers` | BoringSSL's `crypto/` |
| Git | `git` | `btls-sys` applies its patches to the vendored BoringSSL with `git apply` |
| libclang | `clang-dev` | `bindgen` generates the Rust bindings and loads libclang at build time |

`bindgen` loads libclang with `dlopen` from a build script, which a statically linked (`crt-static`) musl build script cannot do. A featured build therefore sets `RUSTFLAGS="-C target-feature=-crt-static"`: the binary links dynamically against musl and libstdc++, and the runtime stage adds `libstdc++` and `libgcc` (about 2 MB). The default build stays fully static. Expect the first featured build to take several minutes longer (BoringSSL); the dependency layer is cached after that.

On a workstation (Linux or macOS: cmake, a C++ compiler, perl, clang; Windows: Visual Studio C++ tools, CMake, NASM, LLVM): `cargo build -p kallbet-ai --release --features hltv-impersonate`.

**Stop rule.** The first HTTP 403, 429, `cf-mitigated` header or Cloudflare challenge stops every HLTV request of the sidecar. The stop is kept in `sidecar.db` (`hltv_stops`), so a restart does not resume. The operator sees it in the logs (`alert="hltv_stop"`), in `docker compose --profile sidecar ps` (`kallbet-ai health` is unhealthy while the stop is open and collection is enabled) and with `kallbet-ai hltv status`. With `SIDECAR_ALERT_TELEGRAM_BOT_TOKEN` and `SIDECAR_ALERT_TELEGRAM_CHAT_ID` in `sidecar.env` (both or neither; the token never reaches a log), the sidecar also sends one Telegram message when the stop opens (time, status, reason and the URL path without its query) and one when it is cleared; a failed send is logged and blocks nothing. There is no retry. After checking, clear it: `docker compose --profile sidecar exec sidecar kallbet-ai hltv clear-stop --note "<why>"`. A running sidecar resumes on its next request. `kallbet-ai hltv stops` lists every stop and how it was cleared.

## Forecaster retraining

Only needed when a bot runs the `Forecaster` policy (ticket #72) with `"models": "/data/forecaster/models"`. The job (ticket #71) retrains `lgbm-ext` and `logreg-ext` from the sidecar's feature store and publishes versioned model files that the running sidecar picks up on its next tick, without a restart. Nothing here is deployed yet; these are the steps.

How it runs: `kallbet-retrain.timer` starts `retrain.sh` hourly. The script asks the sidecar `kallbet-ai feature-store retrain-due` (due when there is no model, when the newest is 7 days old, or when a tier S/A Event that is no qualifier has had no result for 24 h and finished after the newest model's cutoff) and stops there unless it is due. Then the sidecar container writes the training matrix (`feature-store dump`: every finished Match with the Rust p3_all / p3_rw features, label and Event) to `forecaster/dump.json`, and the host runs the Python job (`retrain/retrain_forecaster.py`, dependencies pinned with hashes in `uv.lock`) under `nice 19` / idle I/O. A model whose walk-forward validation log-loss is worse than the anchor's, or worse than the previous model's by more than 0.01, is refused: nothing is published, the unit exits 3 (shown as failed), the bots keep the model they have, and the next hourly check finds the job due again. Published models: `forecaster/models/<variant>/<version>/`, the 5 newest kept per variant.

Each Match's features replay the whole history before its cutoff, so a full computation grows with the store. Measured on the full backfilled research archive (12,936 Matches, release build, 6 threads on a 12-thread workstation, 2026-11-29): 985 s without the cache (`--no-cache`), 816 s for the first cached run (which computes and stores every row), 13 s for the next run (all 12,936 rows from the cache); the three outputs are byte-identical. That is about 5,900 CPU-seconds for a cold run: roughly 16 to 25 min on a 6-core VPS with all cores, and about an hour with `retrain.sh`'s `--threads 2`, once. After that the dump computes only Matches new since the last run or whose visible inputs changed (a late HLTV record, a re-run backfill), so a weekly run takes seconds plus the new Matches. The cache lives in `sidecar.db` (`fs_feature_cache`, about 9 MB for the archive). The dump runs inside the sidecar container, under its 512 MB limit; lower `--threads` in `retrain.sh` if memory is tight. To pre-fill the cache before installing the timer: `docker compose --profile sidecar exec sidecar nice -n 19 kallbet-ai feature-store dump --db /data/sidecar.db --out /data/forecaster/dump.json --threads 4`.

Once, on the server (as the deploy user, in `/opt/kallbet`):

1. Install `uv` for the deploy user (`curl -LsSf https://astral.sh/uv/install.sh | sh`, or the distribution package). The job's Python (3.12) and packages are fetched on the first run from `uv.lock`.
2. Copy the job from a checkout of this repository: `retrain.sh`, `kallbet-retrain.service` and `kallbet-retrain.timer` from `deploy/sidecar/`, and `sidecar/scripts/retrain/{pyproject.toml,uv.lock,.python-version,retrain_forecaster.py}` into `/opt/kallbet/retrain/`. For example from your machine: `scp deploy/sidecar/retrain.sh deploy/sidecar/kallbet-retrain.* <host>:/opt/kallbet/` and `scp sidecar/scripts/retrain/{pyproject.toml,uv.lock,.python-version,retrain_forecaster.py} <host>:/opt/kallbet/retrain/`.
3. Create the bind-mounted directory, writable by the container user (uid 10002): `mkdir -p forecaster/models && sudo chown 10002:"$(id -g)" forecaster forecaster/models && sudo chmod 2775 forecaster forecaster/models`, so the container writes the dump and the host job (through the group) the models. Recreate the sidecar so it gets the new mount: `docker compose --profile sidecar up -d sidecar`.
4. Seed the feature store once (ticket #69): `docker compose --profile sidecar exec sidecar kallbet-ai feature-store backfill --db /data/sidecar.db --archive <archive>` (or let the collectors fill it).
5. First run by hand, and read its output: `./retrain.sh --force`. Check `ls forecaster/models/*/` and, in the metadata JSON of each version, `validation` (walk-forward log-loss, the anchor's, Matches, Events).
6. Install the timer: adjust `User=` and `WorkingDirectory=` in the service if your deploy user or directory differ, then `sudo cp kallbet-retrain.service kallbet-retrain.timer /etc/systemd/system/ && sudo systemctl daemon-reload && sudo systemctl enable --now kallbet-retrain.timer`. Check with `systemctl list-timers kallbet-retrain.timer` and `journalctl -u kallbet-retrain`.

What the sidecar does with a new version: at the start of every tick it re-reads the models directory when anything in it changed and takes, per variant, the newest version that loads. A version that does not (missing file, feature order differing from the code's, LightGBM checksum mismatch, invalid parameters) is passed over and the model in use is kept; the reason is logged (`forecaster model file not used`) and recorded in the dossier fact (`forecaster.model_notes`). With no valid model at all the anchor decides and the Rationale says why (#72). To roll back, delete the newest version directory.

## Backup and restore

`backup.sh` runs `sqlite3 .backup` inside the running container (safe while the app writes), checks the copy with `PRAGMA integrity_check`, and writes `backups/kallbet-<UTC timestamp>.db.gz` on the host through a `.partial` file, so a failed run leaves no half file. Then it deletes backups older than the retention.

The backups sit on the same disk as the database, so they cover mistakes and corruption, not the loss of the VPS. Copy `backups/` elsewhere from time to time if that matters.

Restore (the app is down for a few seconds):

```sh
cd /opt/kallbet
ls backups/                                   # pick a file
./restore.sh backups/kallbet-20260101T031700Z.db.gz
```

`restore.sh` stops `kallbet`, copies the current database to `/data/kallbet.db.before-restore` inside the volume, writes the backup in place (checked with `integrity_check` before the swap), and starts `kallbet` again. Verify with `curl http://127.0.0.1:8095/api/health` on the server.

## Manual steps left to the owner

- Put `BOT_TOKEN`, `BOT_USERNAME` and `PANDASCORE_TOKEN` in the server's `kallbet.env`.
- Add the Caddy site block (with the Caddyfile backup first) and reload Caddy.
- Make sure the DNS record for `kallbet.kulunchick.tech` exists and is proxied through Cloudflare.
- Install the backup cron line.
- Optional, with a `Forecaster` bot: install the forecaster retrain job and its timer ("Forecaster retraining" above).
- BotFather: send `/setdomain` to the bot and give it `kallbet.kulunchick.tech`. Telegram login does not work until this is done (ticket #19).
