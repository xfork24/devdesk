#!/bin/sh
set -eu

commit="$1"
expected="$2"
destination="$3"

case "$(uname -m)" in
  aarch64) node_package=node-linux-arm64 ;;
  x86_64) node_package=node-linux-x64 ;;
  *) echo 'Unsupported ZCode CLI build architecture' >&2; exit 1 ;;
esac

archive=$(mktemp)
build_dir=$(mktemp -d)
cleanup() {
  rm -rf "$archive" "$build_dir" /root/.local/share/pnpm /root/.npm /root/.cache /tmp/npm-* /tmp/v8-compile-cache*
}
trap cleanup EXIT HUP INT TERM

mkdir -p "$build_dir/workspace" "$build_dir/toolchain" "$destination"
if [ -n "${DEVDESK_ZCODE_SOURCE_ARCHIVE:-}" ]; then
  cp "$DEVDESK_ZCODE_SOURCE_ARCHIVE" "$archive"
else
  curl --fail --silent --show-error --location --retry 2 --max-time 300 \
    "https://codeload.github.com/zai-org/ZCode/tar.gz/$commit" -o "$archive"
fi
printf '%s  %s\n' "$expected" "$archive" | sha256sum --check
tar -xzf "$archive" --strip-components=1 -C "$build_dir/workspace"

npm install --prefix "$build_dir/toolchain" --ignore-scripts --no-audit --no-fund \
  "$node_package@24.14.0" pnpm@10.33.2
node="$build_dir/toolchain/node_modules/$node_package/bin/node"
pnpm="$build_dir/toolchain/node_modules/pnpm/bin/pnpm.cjs"
export PATH="$(dirname "$node"):$PATH"
export CI=1 HUSKY=0
cd "$build_dir/workspace"
"$node" "$pnpm" --filter zcode-cli --filter @zcode/cli... install --frozen-lockfile --ignore-scripts
"$node" "$pnpm" --filter @zcode/cli... build

rm -f apps/zcode-cli/packages/cli/dist/zcode.cjs.map
rm -rf "$destination/dist"
cp -R apps/zcode-cli/packages/cli/dist "$destination/dist"

cat > "$destination/zcode" <<'SH'
#!/bin/sh
set -eu
runtime=$(dirname "$(readlink -f "$0")")
exec /usr/local/bin/node "$runtime/dist/zcode.cjs" "$@"
SH
chmod 0755 "$destination/zcode"
