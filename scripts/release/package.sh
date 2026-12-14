#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

usage() {
  printf 'Usage: %s TARGET [TARGET ...]\n' "$0"
  printf 'Targets: host [--profile size|speed|symbols], web, sdk, or a plugin name\n'
  printf 'Example: %s ecommerce-outbound web sdk\n' "$0"
}

case "${1:-}" in
  --help|-h)
    usage
    exit 0
    ;;
  '')
    usage >&2
    exit 2
    ;;
esac

targets=()
profiles=()
while (( $# )); do
  target="$1"
  shift
  profile=release
  case "$target" in
    host)
      if [[ "${1:-}" == --profile ]]; then
        case "${2:-}" in
          size) ;;
          speed|symbols) profile="release-$2" ;;
          *)
            usage >&2
            exit 2
            ;;
        esac
        shift 2
      fi
      ;;
    web|sdk) ;;
    *)
      if [[ ! "$target" =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ || ! -f "plugins/$target/build.py" ]]; then
        printf 'Unknown release target: %s\n' "$target" >&2
        usage >&2
        exit 2
      fi
      ;;
  esac
  targets+=("$target")
  profiles+=("$profile")
done

output="${DEVDESK_RELEASE_OUT:-dist}"
mkdir -p "$output"
output="$(cd "$output" && pwd)"
build_root="$(mktemp -d "${TMPDIR:-/tmp}/devdesk-core.XXXXXX")"
trap 'rm -rf "$build_root"' EXIT
web_dependencies_ready=false

prepare_web_dependencies() {
  if [[ "$web_dependencies_ready" == false ]]; then
    npm --prefix web ci --no-audit
    web_dependencies_ready=true
  fi
}

package_target() {
  local target="$1" profile="$2" stage="$3"
  local artifact version name binary host builder
  mkdir "$stage"
  case "$target" in
    host)
      if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
      cargo build --profile "$profile" --locked -p devdesk-host
      binary="${CARGO_TARGET_DIR:-target}/$profile/devdesk-host"
      ./scripts/platform/macos/sign-macos.sh "$binary"
      version=$("$binary" --version)
      name="devdesk-core-host-${version##* }-$(rustc -vV | sed -n 's/^host: //p')${profile#release}"
      mkdir "$stage/$name"
      cp "$binary" "$stage/$name/"
      cp permissions/backends/docker/upstream/LICENSE.moby "$stage/$name/"
      artifact="$name.tar.gz"
      python3 scripts/release/archives.py create "$stage/$name" "$stage/$artifact"
      ;;
    web)
      prepare_web_dependencies
      npm --prefix web run build:core
      web/node_modules/.bin/tsc -p web/tsconfig.sdk.json
      version=$(node -p 'require("./web/package.json").version')
      name="devdesk-core-web-$version"
      mkdir "$stage/$name"
      cp -R web/dist/core/. "$stage/$name/"
      cp schemas/domain-{package,contributions,entity-types}.schema.json "$stage/$name/sdk/"
      artifact="$name.tar.gz"
      python3 scripts/release/archives.py create "$stage/$name" "$stage/$artifact"
      ;;
    sdk)
      host="${DEVDESK_SDK_HOST:-}"
      if [[ -z "$host" ]]; then
        if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
        cargo build --locked -p devdesk-host
        host="${CARGO_TARGET_DIR:-target}/debug/devdesk-host"
        ./scripts/platform/macos/sign-macos.sh "$host"
      fi
      prepare_web_dependencies
      version=$(node -p 'require("./sdk/domain/package.json").version')
      name="devdesk-domain-sdk-$version"
      mkdir -p "$stage/$name/schemas" "$stage/$name/kernel" "$stage/$name/web"
      cp -R sdk/domain/cli sdk/domain/lib sdk/domain/worker sdk/domain/package.json \
         sdk/domain/vite.mjs sdk/domain/eslint.mjs sdk/domain/tsconfig.web.json "$stage/$name/"
      web/node_modules/.bin/tsc -p web/tsconfig.sdk.json --outDir "$stage/$name/web"
      cp schemas/domain-package.schema.json schemas/domain-contributions.schema.json \
         schemas/domain-entity-types.schema.json schemas/domain-integration-templates.schema.json \
         schemas/domain-capability-discovery.schema.json schemas/domain-model-v1.schema.json \
         schemas/workflow.schema.json schemas/rpc.schema.json \
         schemas/orchestration.schema.json schemas/source-reference.schema.json \
         schemas/template-manifest.schema.json \
         schemas/source-definition.schema.json "$stage/$name/schemas/"
      # Keep the same hash-pinned lock in source and in a standalone SDK.
      sed 's|^-r ../../sdk/domain/|-r |' scripts/check/requirements.txt > "$stage/$name/requirements.txt"
      find "$stage/$name/lib" -type f \( -name '*.pyc' -o -name '*.pyo' \) -delete
      find "$stage/$name/lib" -type d -name __pycache__ -empty -delete
      cp -R kernel/core kernel/engineering "$stage/$name/kernel/"
      "$host" capabilities --describe > "$stage/$name/catalog.json"
      artifact="$name.tar.gz"
      python3 scripts/release/archives.py create "$stage/$name" "$stage/$artifact"
      ;;
    *)
      if [[ -L "plugins/$target/web/node_modules" ]]; then
        unlink "plugins/$target/web/node_modules"
      fi
      if [[ -f "plugins/$target/web/package.json" ]]; then
        npm --prefix "plugins/$target/web" ci --no-audit
      fi
      builder="plugins/$target/build.py"
      version=$(python3 "$builder" --version)
      artifact="$target-$version.zip"
      python3 "$builder" "$stage/$artifact"
      ;;
  esac
  (
    cd "$stage"
    if command -v sha256sum >/dev/null; then
      sha256sum "$artifact" > "$artifact.sha256"
    else
      shasum -a 256 "$artifact" > "$artifact.sha256"
    fi
  )
  mv "$stage/$artifact" "$stage/$artifact.sha256" "$output/"
  printf '%s\n' "$output/$artifact"
}

for index in "${!targets[@]}"; do
  package_target "${targets[index]}" "${profiles[index]}" "$build_root/$index"
done
