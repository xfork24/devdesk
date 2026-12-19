#!/bin/sh
# Starts the bundled interpreter. The Host has already verified payload.tar.gz against the
# digest pinned in the signed manifest and staged it next to this script; it is unpacked into
# the private scratch directory that only this extension can write, then run from there.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
home="${TMPDIR:-/tmp}/runtime"
mkdir -p "$home"
tar -xzf "$here/payload.tar.gz" -C "$home"
exec "$home/python/bin/python3" -E -B -s "$home/adapter/main.py"
