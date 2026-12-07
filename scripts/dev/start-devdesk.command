#!/bin/bash
set -euo pipefail

directory=$(cd "$(dirname "$0")" && pwd -P)
launcher="$directory/start-devdesk.sh"
port=4317
url="http://127.0.0.1:$port/"
dataset_lock="$directory/data/core/.devdesk.lock"

listeners() {
  /usr/sbin/lsof -nP -t -iTCP:"$port" -sTCP:LISTEN 2>/dev/null || true
}

is_devdesk_listener() {
  local pid
  [[ -f "$dataset_lock" ]] || return 1
  while IFS= read -r pid; do
    if [[ -n "$pid" ]] &&
       /usr/sbin/lsof -nP -a -p "$pid" "$dataset_lock" >/dev/null 2>&1; then
      return 0
    fi
  done <<< "$1"
  return 1
}

open_when_ready() {
  local launcher_pid=$1 attempt
  for ((attempt = 0; attempt < 100; attempt++)); do
    kill -0 "$launcher_pid" 2>/dev/null || return 1
    if /usr/bin/curl --noproxy '*' -fsS --max-time 1 -o /dev/null "$url" 2>/dev/null &&
       is_devdesk_listener "$(listeners)"; then
      /usr/bin/open "$url"
      return
    fi
    sleep 0.3
  done
  printf 'DevDesk 工作台尚未就绪，请查看终端中的启动信息。\n' >&2
  return 1
}

existing=$(listeners)
if [[ -n "$existing" ]]; then
  if ! is_devdesk_listener "$existing"; then
    printf '端口 %s 已被其他进程使用，请释放端口后重新启动 DevDesk。\n' "$port" >&2
    exit 1
  fi
  open_when_ready "$$"
  exit
fi

[[ -x "$launcher" ]] || { printf '找不到可执行的启动脚本：%s\n' "$launcher" >&2; exit 1; }
open_when_ready "$$" &
exec "$launcher" --port "$port"
