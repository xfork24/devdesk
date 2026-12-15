#!/usr/bin/env bash
# Build the domain from source using the DevDesk SDK. No running Host required.
set -euo pipefail

package="$(cd -- "$(dirname -- "$0")" && pwd -P)"
repo="$package"
if git -C "$package" ls-files --error-unmatch -- domain.json >/dev/null 2>&1; then
  repo="$(git -C "$package" rev-parse --show-toplevel)"
fi

# Resolve tools before changing directory, including relative environment paths.
sdk="${DEVDESK_SDK:-}"
if [[ -z "$sdk" && -f "$repo/../devdesk/sdk/domain/cli/devdesk-domain.mjs" ]]; then
  sdk="$repo/../devdesk/sdk/domain"
fi
if [[ -n "$sdk" ]]; then
  if [[ ! -f "$sdk/cli/devdesk-domain.mjs" ]]; then
    echo "Missing $sdk/cli/devdesk-domain.mjs. Check DEVDESK_SDK." >&2
    exit 1
  fi
  export DEVDESK_SDK="$(cd -- "$sdk" && pwd -P)"
  cli=(node "$DEVDESK_SDK/cli/devdesk-domain.mjs")
  if [[ -z "${DEVDESK_PYTHON:-}" ]]; then
    if [[ -x "$DEVDESK_SDK/.venv/bin/python3" ]]; then
      export DEVDESK_PYTHON="$DEVDESK_SDK/.venv/bin/python3"
    elif [[ "$DEVDESK_SDK" == */sdk/domain && -x "$DEVDESK_SDK/../../.venv/bin/python3" ]]; then
      export DEVDESK_PYTHON="$DEVDESK_SDK/../../.venv/bin/python3"
    fi
  fi
elif command -v devdesk-domain >/dev/null; then
  cli=(devdesk-domain)
else
  echo "Set DEVDESK_SDK to the extracted DevDesk Domain SDK directory. See BUILD.md." >&2
  exit 1
fi
if [[ "${DEVDESK_PYTHON:-}" == */* && "$DEVDESK_PYTHON" != /* ]]; then
  export DEVDESK_PYTHON="$PWD/$DEVDESK_PYTHON"
fi

# The SDK validates domain.json and names the ZIP using its id and version.
mkdir -p "$repo/dist"
cd "$repo/dist"
exec "${cli[@]}" build "$package"
