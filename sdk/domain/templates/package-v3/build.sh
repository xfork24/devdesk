#!/usr/bin/env bash
# 托管文件：由 devdesk-domain template upgrade 整份覆盖，不要手改；本地步骤写在 build.local.sh。
# 用法：./build.sh [build|ci|check|test]，缺省 build。逻辑都在 SDK 里。
set -euo pipefail
cd -- "$(dirname -- "$0")"
if [[ -n "${DEVDESK_SDK:-}" ]]; then cli=(node "$DEVDESK_SDK/cli/devdesk-domain.mjs"); else cli=(npx --no-install devdesk-domain); fi
"${cli[@]}" "${1:-build}" . "${@:2}"
if [[ -x ./build.local.sh ]]; then ./build.local.sh "$@"; fi
