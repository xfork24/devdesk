#!/usr/bin/env bash
# Web development entry: every macOS rebuild receives the configured stable identity.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd -P)
source "$repo/scripts/dev/start-devdesk.sh"
if [[ ${1:-} == --drain ]]; then
  devdesk_drain "$@"
  exit 0
fi
devdesk_read_options "$repo/web/dist/core" "$repo/data" "$@"
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
cd "$repo"
if [ -z "${DEVDESK_ENV_FILE:-}" ] && [ -f "$PWD/.env" ]; then
  export DEVDESK_ENV_FILE="$PWD/.env"
fi
if [[ $devdesk_serving == true ]]; then
  if [[ $devdesk_web_overridden == false ]]; then
    if [ ! -d web/node_modules ]; then npm --prefix web ci; fi
    npm --prefix web run build:core
  fi
  devdesk_host_args+=(--prepare-credentials)
  # The packages of this checkout. The Host compares them with the enabled ones at
  # start and enables newer versions; work that is already running keeps its own.
  if [[ " ${devdesk_host_args[*]} " != *" --builtin-packages "* ]]; then
    builtin_packages="$repo/target/web/builtin"
    mkdir -p "$builtin_packages"
    package_python=python3
    [ ! -x .venv/bin/python ] || package_python=.venv/bin/python
    for package in software-development domain-onboarding; do
      archive="$builtin_packages/$package.zip"
      changed=$(find "plugins/$package" sdk/domain schemas kernel web/src/sdk web/src/kit \
        \( -name node_modules -o -name __pycache__ \) -prune -o \
        -type f ! -name .DS_Store -newer "$archive" -print 2>/dev/null | head -n 1 || true)
      if [[ ! -f "$archive" || -n "$changed" ]]; then
        "$package_python" "plugins/$package/build.py" "$archive.tmp"
        mv "$archive.tmp" "$archive"
      fi
    done
    devdesk_host_args+=(--builtin-packages "$builtin_packages" --enable-builtin-packages)
  fi
fi
cargo build --locked -p devdesk-host
if [ "$(uname -s)" = Darwin ] && [ -z "${DEVDESK_CODESIGN_IDENTITY:-}" ] &&
   [ ! -s "$HOME/Library/Application Support/DevDesk/signing/identity.txt" ]; then
  echo 'DevDesk: 正在安装本机开发签名。如 macOS 提示，请确认。' >&2
  ./scripts/platform/macos/setup-macos-signing.sh --import
fi
./scripts/platform/macos/sign-macos.sh target/debug/devdesk-host
devdesk_start python3 scripts/dev/run-host.py target/debug/devdesk-host
