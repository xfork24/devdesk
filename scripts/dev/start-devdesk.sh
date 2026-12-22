#!/usr/bin/env bash
# Run a packaged Host with a Web Core directory or release archive.
set -eo pipefail

devdesk_error() {
  printf 'DevDesk: %s\n' "$*" >&2
  exit 1
}

devdesk_usage() {
  cat <<'EOF'
用法：启动脚本 [--web-dir 目录或文件.tar.gz] [--port 端口] [--data 数据目录 | --setup] [Host 参数]
      启动脚本 --drain [--port 端口]
默认端口为 4317，可通过 --port 指定其他端口。
--drain 让该端口上正在运行的 Host 停止启动新工作，等执行中的轮次结束后退出。没有时限，Ctrl+C 只结束等待，不影响排空。
其他 Host 参数会原样传递，例如 --authorize-credential github。
脚本旁有 builtin-packages 目录时，Host 启动时会用其中的领域包 ZIP 比对已启用的版本。加上 --enable-builtin-packages 会安装并启用其中较新的版本。
独立运行本脚本时，默认使用脚本旁的 devdesk-host、data 和最近下载或构建的 devdesk-core-web-*.tar.gz。
EOF
}

# Ask the running Host to finish its turns and stop, then wait until it has.
devdesk_drain() {
  local port=4317 pid
  while (( $# )); do
    case $1 in
      --drain) shift ;;
      --port)
        [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]] || devdesk_error "--port 需要端口号。"
        port=$2
        shift 2 ;;
      *) devdesk_error "--drain 只能和 --port 一起使用。" ;;
    esac
  done
  # An older Host would be killed by the signal, so ask it first what it supports.
  curl -fsS --max-time 5 "http://127.0.0.1:$port/connection" 2>/dev/null |
    grep -q '"drain":true' ||
    devdesk_error "端口 $port 上没有支持排空的 Host。"
  pid=$(lsof -nP -tiTCP:"$port" -sTCP:LISTEN | head -n 1)
  [[ -n "$pid" ]] || devdesk_error "找不到监听端口 $port 的 Host 进程。"
  kill -s USR1 "$pid"
  printf 'DevDesk: Host（进程 %s）正在排空，等待执行中的轮次结束。\n' "$pid" >&2
  while kill -0 "$pid" 2>/dev/null; do sleep 1; done
  printf 'DevDesk: Host 已退出，可以重新部署。\n' >&2
}

devdesk_default_web() {
  local directory="$1" candidate selected="$1/devdesk-core-web.tar.gz"
  for candidate in "$directory"/devdesk-core-web-*.tar.gz; do
    [[ -f "$candidate" ]] || continue
    if [[ ! -f "$selected" || "$candidate" -nt "$selected" ]]; then
      selected="$candidate"
    fi
  done
  printf '%s\n' "$selected"
}

devdesk_read_options() {
  devdesk_web_input=$1
  local default_data=$2
  local use_default_data=true
  local port=4317
  shift 2
  devdesk_host_args=()
  devdesk_web_overridden=false
  devdesk_serving=true
  case ${1:-} in
    capabilities|sandbox-policy)
      devdesk_serving=false
      use_default_data=false ;;
    storage) devdesk_serving=false ;;
  esac

  while (( $# )); do
    case $1 in
      --help|-h) devdesk_usage; exit 0 ;;
      --web-dir|--data)
        [[ $# -ge 2 && -n "$2" && "$2" != --* ]] || devdesk_error "$1 需要路径。"
        if [[ $1 == --web-dir ]]; then
          devdesk_web_input=$2
          [[ $devdesk_web_input == /* ]] || devdesk_web_input="$PWD/$devdesk_web_input"
          devdesk_web_overridden=true
        else
          devdesk_host_args+=("$1" "$2")
          use_default_data=false
        fi
        shift 2 ;;
      --port)
        [[ $# -ge 2 && -n "$2" && "$2" != --* ]] || devdesk_error "--port 需要端口号。"
        port=$2
        shift 2 ;;
      --setup)
        use_default_data=false
        devdesk_host_args+=("$1")
        shift ;;
      --authorize-credential|--version|-V)
        devdesk_serving=false
        devdesk_host_args+=("$1")
        shift ;;
      *)
        devdesk_host_args+=("$1")
        shift ;;
    esac
  done
  if [[ $use_default_data == true ]]; then
    devdesk_host_args+=(--data "$default_data")
  fi
  if [[ $devdesk_serving == true ]]; then
    devdesk_host_args+=(--port "$port")
  fi
}

devdesk_web_directory() {
  [[ -f "$1/index.html" && -d "$1/assets" ]]
}

devdesk_start() {
  if [[ $devdesk_serving == false ]]; then
    exec "$@" "${devdesk_host_args[@]}"
  fi
  if [[ -d "$devdesk_web_input" ]]; then
    devdesk_web_directory "$devdesk_web_input" || devdesk_error "Web Core 目录缺少 index.html 或 assets：$devdesk_web_input"
    exec "$@" "${devdesk_host_args[@]}" --web-dir "$devdesk_web_input"
  fi
  [[ -f "$devdesk_web_input" && $devdesk_web_input == *.tar.gz ]] ||
    devdesk_error "找不到 Web Core 目录或 .tar.gz 文件：$devdesk_web_input"

  devdesk_web_tmp=$(mktemp -d "${TMPDIR:-/tmp}/devdesk-web.XXXXXXXX")
  trap 'rm -rf -- "$devdesk_web_tmp"' EXIT
  tar -xzf "$devdesk_web_input" -C "$devdesk_web_tmp"
  local candidate web_dir=""
  for candidate in "$devdesk_web_tmp" "$devdesk_web_tmp"/*; do
    if devdesk_web_directory "$candidate"; then
      [[ -z "$web_dir" ]] || devdesk_error "压缩包中包含多个 Web Core 目录。"
      web_dir=$candidate
    fi
  done
  [[ -n "$web_dir" ]] || devdesk_error "压缩包中找不到包含 index.html 和 assets 的 Web Core。"

  # Keep the extracted files until the Host has finished shutting down.
  local child status
  "$@" "${devdesk_host_args[@]}" --web-dir "$web_dir" <&0 &
  child=$!
  trap 'kill -s INT "$child" 2>/dev/null || true' INT
  trap 'kill -s TERM "$child" 2>/dev/null || true' TERM HUP
  trap 'kill -s USR1 "$child" 2>/dev/null || true' USR1
  while true; do
    if wait "$child"; then
      exit 0
    else
      status=$?
    fi
    kill -0 "$child" 2>/dev/null || exit "$status"
  done
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  if [[ ${1:-} == --drain ]]; then
    devdesk_drain "$@"
    exit 0
  fi
  directory=$(cd "$(dirname "$0")" && pwd -P)
  devdesk_read_options "$(devdesk_default_web "$directory")" "$directory/data" "$@"
  if [[ $devdesk_serving == true && -d "$directory/builtin-packages" &&
        " ${devdesk_host_args[*]} " != *" --builtin-packages "* ]]; then
    devdesk_host_args+=(--builtin-packages "$directory/builtin-packages")
  fi
  [[ -x "$directory/devdesk-host" ]] || devdesk_error "找不到可执行的 $directory/devdesk-host"
  devdesk_start "$directory/devdesk-host"
fi
