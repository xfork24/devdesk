#!/usr/bin/env bash
# 托管文件，由 devdesk-domain template upgrade 刷新。本地步骤写在 build.local.sh。
# ./build.sh [build|ci|check|test]，缺省 build。
set -euo pipefail

if [[ -n "${DEVDESK_SDK:-}" ]]; then
  DEVDESK_SDK="$(cd -- "$DEVDESK_SDK" && pwd -P)"
  export DEVDESK_SDK
fi
if [[ "${DEVDESK_PYTHON:-}" == */* && "$DEVDESK_PYTHON" != /* ]]; then
  export DEVDESK_PYTHON="$PWD/$DEVDESK_PYTHON"
fi
cd -- "$(dirname -- "$0")"
bundle=.devdesk/ci/sdk.tar.gz
if [[ -z "${DEVDESK_SDK:-}" && ( -f "$bundle" || -f "$bundle.sha256" ) ]]; then
  # A fresh directory also keeps SDK files out of the domain ZIP.
  scratch="$(mktemp -d "${TMPDIR:-/tmp}/devdesk-build.XXXXXXXX")"
  trap 'rm -rf -- "$scratch"' EXIT
  export DEVDESK_SDK="$scratch/sdk"
  mkdir "$DEVDESK_SDK"
  python="${DEVDESK_PYTHON:-python3}"
  "$python" -I - "$bundle" "$DEVDESK_SDK" <<'PY'
import hashlib
from pathlib import Path
import sys
import tarfile

if sys.version_info < (3, 12):
    sys.exit("构建配套 SDK 需要 Python 3.12 或更高版本。")
archive, dest = map(Path, sys.argv[1:])
if not archive.is_file() or not Path(str(archive) + ".sha256").is_file():
    sys.exit("仓库缺少配套的 sdk.tar.gz 或 sdk.tar.gz.sha256")
checksum = Path(str(archive) + ".sha256").read_text().split()
with archive.open("rb") as stream:
    if checksum != [hashlib.file_digest(stream, "sha256").hexdigest(), archive.name]:
        sys.exit("仓库 SDK 的 SHA-256 校验失败")
    stream.seek(0)
    with tarfile.open(fileobj=stream, mode="r:gz") as sdk:
        sdk.extractall(dest, filter="data")
PY
  # The release archive contains a single, versioned SDK directory.
  roots=("$DEVDESK_SDK"/devdesk-domain-sdk-*)
  [[ ${#roots[@]} == 1 && -f "${roots[0]}/cli/devdesk-domain.mjs" ]] || { echo "仓库 SDK 不完整" >&2; exit 1; }
  export DEVDESK_SDK="${roots[0]}"
  locks=(-r "$DEVDESK_SDK/schema-requirements.txt")
  libraries='import jsonschema; from referencing import Registry, Resource'
  # Tests that write and read real files run the document operations, which need more libraries.
  if grep -rqsF --include='*.mjs' --exclude-dir=node_modules materialDesk .; then
    locks+=(-r "$DEVDESK_SDK/lib/materials/requirements.txt")
    libraries+='; import openpyxl, defusedxml, PIL'
  fi
  if ! "$python" -I -c "$libraries" 2>/dev/null; then
    "$python" -I -m venv "$scratch/python"
    export DEVDESK_PYTHON="$scratch/python/bin/python3"
    "$DEVDESK_PYTHON" -I -m pip install --quiet --disable-pip-version-check --only-binary=:all: \
      --require-hashes "${locks[@]}" >&2
    # Tests that start python3 find the same libraries as in the managed test image.
    export PATH="$scratch/python/bin:$PATH"
  fi
fi
if [[ -n "${DEVDESK_SDK:-}" ]]; then
  cli=(node "$DEVDESK_SDK/cli/devdesk-domain.mjs")
elif [[ -x node_modules/.bin/devdesk-domain ]]; then
  cli=(node_modules/.bin/devdesk-domain)
elif command -v devdesk-domain >/dev/null; then
  cli=(devdesk-domain)
else
  echo "缺少仓库 SDK，请恢复 .devdesk/ci 或设置 DEVDESK_SDK。" >&2
  exit 1
fi
"${cli[@]}" "${1:-build}" . "${@:2}"
if [[ -x ./build.local.sh ]]; then ./build.local.sh "$@"; fi
