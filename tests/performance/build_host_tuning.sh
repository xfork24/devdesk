#!/usr/bin/env bash
# Prepare both Release variants without modifying a checkout or a live data directory.
set -euo pipefail
umask 077
cd "$(git rev-parse --show-toplevel)"
out=${1:?provide a dedicated build directory}
python=${PYTHON:-python3}
mkdir -p "$out"
out=$(cd "$out" && pwd)
export PYTHONPATH="$PWD/tests/performance"
before=$(git rev-parse "${2:-33acac5c}^{commit}")
after=$(git rev-parse HEAD)
git diff --quiet HEAD -- crates sql kernel tests Cargo.toml Cargo.lock .cargo || {
  echo "Commit the candidate inputs before freezing the pair" >&2
  exit 1
}
"$python" -B - "$out" "$before" "$after" <<'PY'
import json
from pathlib import Path
import sys
from host_tuning_compare import gate, save
out = Path(sys.argv[1])
state = {"before": sys.argv[2], "after": sys.argv[3]}
if (out / "revisions.json").exists() and json.loads((out / "revisions.json").read_text()) != state:
    raise SystemExit("This directory belongs to a different revision pair")
gate(out / "build-gate.jsonl", 0)
save(out / "revisions.json", state)
PY
mkdir -p "$out/bin"
for variant in before after; do
  src="$out/$variant/source"
  mkdir -p "$out/$variant"
  if [[ ! -d "$src" ]]; then
    tmp=$(mktemp -d "$out/$variant/checkout.XXXXXX")
    git archive "${!variant}" | tar -x -C "$tmp"
    mv "$tmp" "$src"
  fi
  for kind in build test; do
    flags=("$kind" --release --locked -j 2 -p devdesk-host --message-format=json-render-diagnostics)
    if [[ "$kind" = test ]]; then flags+=(--no-run); fi
    log="$out/$variant/$kind.jsonl"
    (cd "$src" && CARGO_TARGET_DIR="$out/$variant/target" nice -n 15 cargo "${flags[@]}") >"$log"
    "$python" - "$log" "$out/bin/$variant-$kind" "$kind" <<'PY'
import json
import shutil
import sys
with open(sys.argv[1]) as stream:
    items = (json.loads(line) for line in stream)
    binary, = [row["executable"] for row in items if row.get("executable")
               and row["target"]["name"] == "devdesk-host"
               and row["profile"]["test"] == (sys.argv[3] == "test")]
shutil.copy2(binary, sys.argv[2])
PY
  done
done
if [[ ! -d "$out/packages" ]]; then
  "$python" -B - "$out" <<'PY'
from pathlib import Path
import sys
import tempfile
from host_tuning_services import packages
root = Path(sys.argv[1])
with tempfile.TemporaryDirectory(dir=root) as folder:
    work = Path(folder) / "packages"
    packages(work)
    work.rename(root / "packages")
PY
fi
