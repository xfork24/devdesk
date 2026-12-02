#!/usr/bin/env bash
# Web development entry: every macOS rebuild receives the configured stable identity.
set -euo pipefail
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
cd "$(dirname "$0")/../.."
if [ -z "${DEVDESK_ENV_FILE:-}" ] && [ -f "$PWD/.env" ]; then
  export DEVDESK_ENV_FILE="$PWD/.env"
fi
if [ ! -d web/node_modules ]; then npm --prefix web ci; fi
npm --prefix web run build:core
cargo build --locked -p devdesk-host
if [ "$(uname -s)" = Darwin ] && [ -z "${DEVDESK_CODESIGN_IDENTITY:-}" ] &&
   [ ! -s "$HOME/Library/Application Support/DevDesk/signing/identity.txt" ]; then
  echo 'DevDesk: 正在安装本机开发签名。如 macOS 提示，请确认。' >&2
  ./scripts/platform/macos/setup-macos-signing.sh --import
fi
./scripts/platform/macos/sign-macos.sh target/debug/devdesk-host
exec python3 scripts/dev/run-host.py target/debug/devdesk-host "$@" --web-dir web/dist/core --prepare-credentials
