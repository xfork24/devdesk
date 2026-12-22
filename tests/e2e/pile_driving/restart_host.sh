#!/usr/bin/env bash
# Rebuild-free restart of the e2e Host on 4318, signing the fresh binary first.
# The data directory is E2E_DATA (default ./data-e2e); round 5 uses ./data-e2e-r5.
set -uo pipefail
DATA="${E2E_DATA:-./data-e2e}"
# An optimized Host: a debug build spends its time encoding large records, which
# stretches write transactions until operator writes lose the lock (round 9).
BIN="${E2E_HOST_BIN:-target/release/devdesk-host}"
cd /Users/hengliu/workspace/devdesk
# Stop whatever Host serves the e2e port, whichever data directory it was started on:
# a Host left running on another directory would otherwise keep answering on 4318.
pkill -f "run-host.py target/[a-z]*/devdesk-host --data .* --port 4318" 2>/dev/null; pkill -f "devdesk-host --data .* --port 4318" 2>/dev/null
# Wait until the old launcher and Host have exited, not just the port: a new launcher
# started while the old one still holds the data-directory lock exits immediately.
for i in $(seq 1 60); do
  lsof -iTCP:4318 -sTCP:LISTEN >/dev/null 2>&1 || pgrep -f "devdesk-host --data $DATA " >/dev/null 2>&1 || break
  sleep 1
done
[ -x "$BIN" ] || { echo "missing $BIN: cargo build --release -p devdesk-host --locked"; exit 1; }
./scripts/platform/macos/sign-macos.sh "$BIN" >/dev/null 2>&1
source .venv/bin/activate
export DEVDESK_ENV_FILE="$PWD/.env" DEVDESK_SDK="$PWD/sdk/domain" DEVDESK_PYTHON="$PWD/.venv/bin/python" DEVDESK_DOMAIN_SIGN_KEY="$HOME/.devdesk-e2e/publisher.ed25519.pem"
# Optional: another model name behind L1 ocr.local/1 (the Host offers GLM-OCR by default).
export DEVDESK_LOCAL_OCR_MODEL="${DEVDESK_LOCAL_OCR_MODEL:-glm-ocr:latest}"
nohup python3 scripts/dev/run-host.py "$BIN" --data "$DATA" --port 4318 --prepare-credentials --web-dir "$PWD/web/dist/core" >> target/e2e/logs/host-4318.log 2>&1 &
for i in $(seq 1 40); do
  if curl -s -o /dev/null http://127.0.0.1:4318/connection; then
    # Make sure the Host that answers is the one on $DATA.
    pgrep -f "devdesk-host --data $DATA --port 4318" >/dev/null && { echo up; exit 0; }
    echo "a Host on another data directory answers on 4318"; exit 1
  fi
  sleep 1
done
echo "host did not come up"; exit 1
