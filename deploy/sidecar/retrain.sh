#!/bin/sh
# The forecaster retrain job (ticket #71), run on the VPS host by
# kallbet-retrain.timer (docs/deploy.md, "forecaster retraining" section).
#
#   1. asks the sidecar whether a retrain is due (weekly, or after a tier S/A
#      Event finished since the newest model's cutoff); `--force` skips this;
#   2. has the sidecar write the training matrix (the Rust features) to
#      forecaster/dump.json;
#   3. trains and publishes with the pinned Python job (retrain/, uv.lock)
#      into forecaster/models, which the running sidecar re-reads on its next
#      tick. A refused model (exit 3) publishes nothing.
#
# Runs from the deploy directory (beside docker-compose.yml). Everything at
# the lowest CPU and I/O priority.
set -eu
cd "$(dirname "$0")"
compose() { docker compose --profile sidecar "$@"; }

due=$(compose exec -T sidecar kallbet-ai feature-store retrain-due \
    --db /data/sidecar.db --models /data/forecaster/models)
echo "$(date -u +%FT%TZ) $due"
case "$due" in
    due:*) ;;
    *) [ "${1:-}" = "--force" ] || exit 0 ;;
esac

compose exec -T sidecar nice -n 19 kallbet-ai feature-store dump \
    --db /data/sidecar.db --out /data/forecaster/dump.json --threads 2
exec nice -n 19 ionice -c 3 uv run --frozen --project retrain \
    python retrain/retrain_forecaster.py \
    --dump forecaster/dump.json --models forecaster/models
