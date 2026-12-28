#!/usr/bin/env bash
# Optional loopback acceptance instrumentation for curl >= 8.3. Copy to a private
# directory as "curl", then prepend that directory only for the test process.
# The wrapping shell is replaced, preserving cancellation and exit status.
# Collect transport totals, never addresses, headers, payloads or command lines.
set -eu
: "${RUNTIME_WIRE_PROFILE:?set an absolute local path for the counters}"
[[ "$RUNTIME_WIRE_PROFILE" == /* && "$RUNTIME_WIRE_PROFILE" != *'}'* ]] || exit 2
group=
headers=0
bytes=0
fmt=
args=()
while (( $# )); do
  case "$1" in
    --aws-sigv4) group=objects ;;
    --no-buffer) group=gateway ;;
    --max-filesize) if [[ "$2" == "200000" ]]; then group=target; fi ;;
    --header) if [[ "$2" == @/* ]]; then headers=$((headers + 1)); fi ;;
    --upload-file)
      if [[ -f "$2" ]]; then
        bytes=$(wc -c < "$2")
        bytes=${bytes//[[:space:]]/}
      fi ;;
    --write-out)
      fmt=$2
      if [[ "$fmt" == *http_code* ]]; then group=control; fi
      shift 2
      continue ;;
  esac
  args+=("$1")
  shift
done
if [[ -n "$group" ]]; then
  fmt="$fmt%output{>>$RUNTIME_WIRE_PROFILE}$group $headers $bytes %{time_connect} %{num_connects} %{time_total} %{exitcode}\n"
fi
if [[ -n "$fmt" ]]; then args+=(--write-out "$fmt"); fi
exec /usr/bin/curl "${args[@]}"
