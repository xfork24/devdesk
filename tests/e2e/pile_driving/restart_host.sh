#!/usr/bin/env bash
# Rebuild-free restart of the e2e Host on 4318, signing the fresh binary first.
# The data directory is E2E_DATA (default ./data-e2e); round 5 uses ./data-e2e-r5.
set -uo pipefail
DATA="${E2E_DATA:-./data-e2e}"
cd /Users/hengliu/workspace/devdesk
pkill -f "devdesk-host --data $DATA " 2>/dev/null; pkill -f "run-host.py target/debug/devdesk-host --data $DATA " 2>/dev/null
# Wait until the old launcher and Host have exited, not just the port: a new launcher
# started while the old one still holds the data-directory lock exits immediately.
for i in $(seq 1 60); do
  lsof -iTCP:4318 -sTCP:LISTEN >/dev/null 2>&1 || pgrep -f "devdesk-host --data $DATA " >/dev/null 2>&1 || break
  sleep 1
done
./scripts/platform/macos/sign-macos.sh target/debug/devdesk-host >/dev/null 2>&1
source .venv/bin/activate
export DEVDESK_ENV_FILE="$PWD/.env" DEVDESK_SDK="$PWD/sdk/domain" DEVDESK_PYTHON="$PWD/.venv/bin/python" DEVDESK_DOMAIN_SIGN_KEY="$HOME/.devdesk-e2e/publisher.ed25519.pem"
nohup python3 scripts/dev/run-host.py target/debug/devdesk-host --data "$DATA" --port 4318 --prepare-credentials --web-dir "$PWD/web/dist/core" >> target/e2e/logs/host-4318.log 2>&1 &
for i in $(seq 1 40); do curl -s -o /dev/null http://127.0.0.1:4318/connection && { echo up; exit 0; }; sleep 1; done
echo "host did not come up"; exit 1
