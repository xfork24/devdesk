#!/usr/bin/env bash
# Round 8 Host: this branch's binary, its own port (4320) and data directory, so it never
# touches another round's Host on 4318. Restart only between steps.
set -uo pipefail
WT="$(cd "$(dirname "$0")/../../.." && pwd)"
MAIN=/Users/hengliu/workspace/devdesk
DATA="${E2E_DATA:-$MAIN/data-e2e-r8}"
PORT="${E2E_PORT:-4320}"
cd "$WT"
pkill -f "devdesk-host --data $DATA --port $PORT" 2>/dev/null
for i in $(seq 1 60); do
  lsof -iTCP:$PORT -sTCP:LISTEN >/dev/null 2>&1 || pgrep -f "devdesk-host --data $DATA " >/dev/null 2>&1 || break
  sleep 1
done
mkdir -p target/e2e/logs
# A new data set must start from an empty directory; the publication policy is
# copied in once the Host has created it (run this script a second time).
if [ -d "$DATA/core" ] && [ "$(ls -A "$DATA/core")" ]; then
  cp "$MAIN/tests/e2e/pile_driving/evidence/github-publication-policy.json" "$DATA/core/github-publication-policy.json"
fi
./scripts/platform/macos/sign-macos.sh target/debug/devdesk-host >/dev/null 2>&1
source "$MAIN/.venv/bin/activate"
export DEVDESK_ENV_FILE="$MAIN/.env" DEVDESK_SDK="$WT/sdk/domain" DEVDESK_PYTHON="$MAIN/.venv/bin/python" DEVDESK_DOMAIN_SIGN_KEY="$HOME/.devdesk-e2e/publisher.ed25519.pem"
nohup python3 scripts/dev/run-host.py target/debug/devdesk-host --data "$DATA" --port "$PORT" --prepare-credentials --web-dir "$WT/web/dist/core" >> target/e2e/logs/host-$PORT.log 2>&1 &
for i in $(seq 1 60); do
  if curl -s -o /dev/null "http://127.0.0.1:$PORT/connection"; then
    pgrep -f "devdesk-host --data $DATA --port $PORT" >/dev/null && { echo up; exit 0; }
    echo "a Host on another data directory answers on $PORT"; exit 1
  fi
  sleep 1
done
echo "host did not come up"; exit 1
