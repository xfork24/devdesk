#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

usage() {
  printf 'Usage: %s TARGET [TARGET ...]\n' "$0"
  printf 'Targets: all, host, web, sdk, sdk-template, or a domain in scripts/release/domains.json\n'
  printf '  all builds host, web, sdk and repository-owned domains (uses scripts/release/domains.json)\n'
  printf '  host and all accept --profile size|speed|symbols for the Host\n'
  printf '  sdk-template refreshes the pinned build SDK for new domain repositories\n'
  printf 'Example: %s all\n' "$0"
  printf 'Example: %s domain-onboarding web sdk\n' "$0"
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

joint=false
targets=()
profiles=()
add_target() {
  local target="$1" profile="${2:-release}" index
  case "$target" in
    host|web|sdk|sdk-template) ;;
    *)
      if ! python3 scripts/release/domains.py list --include-external | grep -Fxq -- "$target"; then
        printf 'Unknown release target: %s\n' "$target" >&2
        usage >&2
        exit 2
      fi
      ;;
  esac
  for index in "${!targets[@]}"; do
    if [[ "${targets[index]}" == "$target" && "${profiles[index]}" == "$profile" ]]; then
      return 0
    fi
  done
  targets+=("$target")
  profiles+=("$profile")
}

while (( $# )); do
  target="$1"
  shift
  profile=release
  case "$target" in
    host|all)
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
  esac
  if [[ "$target" == all ]]; then
    add_target host "$profile"
    add_target web
    add_target sdk
    joint=true
    for plugin in $(python3 scripts/release/domains.py list); do
      add_target "$plugin"
    done
  else
    add_target "$target" "$profile"
  fi
done

output="${DEVDESK_RELEASE_OUT:-dist}"
mkdir -p "$output"
output="$(cd "$output" && pwd)"
build_root="$(mktemp -d "${TMPDIR:-/tmp}/devdesk-core.XXXXXX")"
trap 'rm -rf "$build_root"' EXIT
verify_dir="$build_root/verify"
mkdir "$verify_dir"
web_dependencies_ready=false
sdk_host="${DEVDESK_SDK_HOST:-}"
plugin_python="${DEVDESK_PYTHON:-python3}"
if [[ -z "${DEVDESK_PYTHON:-}" && -z "${VIRTUAL_ENV:-}" && -x .venv/bin/python3 ]]; then
  plugin_python="$PWD/.venv/bin/python3"
fi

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
      # Extensions that ship with the Host are enabled at start by a release key compiled into
      # the binary, so the key must be known before the build. Unset, the Host has none.
      bundled_extensions=false
      if [[ -n "${DEVDESK_BUILTIN_EXTENSION_KEY_FILE:-}" ]]; then
        : "${DEVDESK_BUILTIN_EXTENSION_KEY_ID:?release environment must name the extension signing key}"
        : "${DEVDESK_PYTHON_RUNTIME:?release environment must supply a relocatable CPython tree}"
        extension_public_key="$(node --input-type=module -e 'import { publicKeyBase64FromPrivateKey } from "./sdk/domain/lib/sign.mjs"; import fs from "node:fs"; process.stdout.write(publicKeyBase64FromPrivateKey(fs.readFileSync(process.argv[1], "utf8")))' "$DEVDESK_BUILTIN_EXTENSION_KEY_FILE")"
        export DEVDESK_BUILTIN_EXTENSION_KEYS="[{\"key_id\":\"$DEVDESK_BUILTIN_EXTENSION_KEY_ID\",\"publisher\":\"DevDesk\",\"public_key\":\"$extension_public_key\"}]"
        bundled_extensions=true
      fi
      if [[ -n "${DEVDESK_HOST_BINARY:-}" ]]; then
        # Already built for this platform, such as by an earlier CI job. It is packed as it is.
        binary="$DEVDESK_HOST_BINARY"
      else
        cargo build --profile "$profile" --locked -p devdesk-host
        binary="${CARGO_TARGET_DIR:-target}/$profile/devdesk-host"
        ./scripts/platform/macos/sign-macos.sh "$binary"
      fi
      sdk_host="${sdk_host:-$binary}"
      version=$("$binary" --version)
      name="devdesk-core-host-${version##* }-$(rustc -vV | sed -n 's/^host: //p')${profile#release}"
      mkdir "$stage/$name"
      cp "$binary" "$stage/$name/devdesk-host"
      cp scripts/release/{platform-release,source-client,source-inspect,source-host}.mjs "$stage/$name/"
      cp permissions/backends/docker/upstream/LICENSE.moby "$stage/$name/"
      # What an operator needs for `--role control|runtime|adapter`: the ledger scripts, the
      # operation tools and the service templates. The paths match the repository, because
      # the tools find the SQL files relative to themselves.
      mkdir -p "$stage/$name/sql" "$stage/$name/scripts"
      cp -R sql/runtime "$stage/$name/sql/"
      mkdir -p "$stage/$name/schemas"
      cp schemas/runtime-deployment.schema.json "$stage/$name/schemas/"
      cp -R scripts/domain "$stage/$name/scripts/"
      find "$stage/$name/scripts" -type d -name __pycache__ -prune -exec rm -rf -- {} +
      if [[ "$bundled_extensions" == true ]]; then
        # poppler's tools, Tesseract and its language data are packed into the bundle. These
        # pick builds other than the ones on PATH (they must match the runtime's platform).
        python3 extensions/material-document/build.py --runtime "$DEVDESK_PYTHON_RUNTIME" \
          ${DEVDESK_POPPLER_BIN:+--poppler-bin "$DEVDESK_POPPLER_BIN"} \
          ${DEVDESK_TESSERACT_BIN:+--tesseract-bin "$DEVDESK_TESSERACT_BIN"} \
          ${DEVDESK_TESSDATA:+--tessdata "$DEVDESK_TESSDATA"} \
          --output "$stage/$name/extensions/material-document"
        node extensions/material-document/sign.mjs "$stage/$name/extensions/material-document" \
          --key "$DEVDESK_BUILTIN_EXTENSION_KEY_FILE" --key-id "$DEVDESK_BUILTIN_EXTENSION_KEY_ID" \
          --publisher DevDesk
      fi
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
    sdk|sdk-template)
      host="$sdk_host"
      if [[ -z "$host" ]]; then
        if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
        cargo build --locked -p devdesk-host
        host="${CARGO_TARGET_DIR:-target}/debug/devdesk-host"
        ./scripts/platform/macos/sign-macos.sh "$host"
      fi
      version=$(node -p 'require("./sdk/domain/package.json").version')
      name="devdesk-domain-sdk-$version"
      mkdir -p "$stage/$name/schemas" "$stage/$name/kernel" "$stage/$name/web"
      cp -R sdk/domain/cli sdk/domain/lib sdk/domain/worker sdk/domain/package.json \
         sdk/domain/vite.mjs sdk/domain/eslint.mjs sdk/domain/tsconfig.web.json \
         sdk/domain/testing.mjs sdk/domain/templates sdk/domain/rules "$stage/$name/"
      if [[ "$target" == sdk ]]; then
        prepare_web_dependencies
        web/node_modules/.bin/tsc -p web/tsconfig.sdk.json --outDir "$stage/$name/web"
        # The kit for target systems. A domain repository never needs it, so the SDK pinned in
        # the package template goes without.
        cp -R sdk/domain/target "$stage/$name/"
        cp schemas/target-protocol.schema.json "$stage/$name/schemas/"
      fi
      # @devdesk/service-client: the bearer client for external platforms.
      mkdir -p "$stage/$name/service-client"
      cp sdk/service-client/package.json sdk/service-client/index.mjs sdk/service-client/index.d.ts \
         sdk/service-client/types.d.ts sdk/service-client/transactions.mjs \
         sdk/service-client/transactions.d.ts sdk/service-client/transaction-types.d.ts \
         "$stage/$name/service-client/"
      # The generator and its repository-local schema inputs are maintainer tools.
      python3 - "$stage/$name/service-client/package.json" <<'PYTHON'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
manifest = json.loads(path.read_text())
manifest.pop("scripts", None)
manifest["files"].remove("generate-types.mjs")
path.write_text(json.dumps(manifest, indent=2) + "\n")
PYTHON
      cp schemas/domain-package.schema.json schemas/domain-service.schema.json \
         schemas/service-acceptance-rules.json \
         schemas/domain-contributions.schema.json \
         schemas/domain-entity-types.schema.json schemas/domain-integration-templates.schema.json \
         schemas/domain-capability-discovery.schema.json schemas/domain-model-v1.schema.json \
         schemas/workflow.schema.json schemas/rpc.schema.json schemas/service-api.schema.json \
         schemas/service-transactions.schema.json schemas/orchestration.schema.json schemas/source-reference.schema.json \
         schemas/template-manifest.schema.json \
         schemas/source-definition.schema.json "$stage/$name/schemas/"
      # Bootstrapping a service build needs schema validation only, no OCR or document libraries.
      sed '/^-r /,$d' scripts/check/requirements.txt > "$stage/$name/schema-requirements.txt"
      # Keep the same hash-pinned lock in source and in a standalone SDK.
      sed 's|^-r ../../sdk/domain/|-r |' scripts/check/requirements.txt > "$stage/$name/requirements.txt"
      find "$stage/$name/lib" -type f \( -name '*.pyc' -o -name '*.pyo' \) -delete
      find "$stage/$name/lib" -type d -name __pycache__ -empty -delete
      # Local lint/test caches can contain absolute paths to the build machine.
      find "$stage/$name/lib" -type d \( -name .ruff_cache -o -name .pytest_cache \) -prune -exec rm -rf -- {} +
      cp -R kernel/core kernel/engineering "$stage/$name/kernel/"
      "$host" capabilities --describe > "$stage/$name/catalog.json"
      if [[ "$target" == sdk-template ]]; then
        # Never include the previous archive in the next one.
        local pin="sdk/domain/templates/package-v3/.devdesk/ci"
        rm -rf "$stage/$name/templates/package-v3/.devdesk/ci"
        mkdir -p "$pin"
        python3 scripts/release/archives.py create "$stage/$name" "$stage/sdk.tar.gz"
        cp "$stage/sdk.tar.gz" "$pin/sdk.tar.gz"
        (cd "$pin" && python3 -c 'import hashlib;print(hashlib.sha256(open("sdk.tar.gz","rb").read()).hexdigest(), " sdk.tar.gz")' >sdk.tar.gz.sha256)
        printf '%s\n' "$pin/sdk.tar.gz"
        return
      fi
      artifact="$name.tar.gz"
      python3 scripts/release/archives.py create "$stage/$name" "$stage/$artifact"
      ;;
    pile-driving-report)
      version=$("$plugin_python" scripts/release/domains.py version --name "$target")
      artifact="$target-$version.zip"
      "$plugin_python" scripts/release/domains.py build --name "$target" --expected-version "$version" "$stage/$artifact"
      ;;
    *)
      if [[ -L "plugins/$target/web/node_modules" ]]; then
        unlink "plugins/$target/web/node_modules"
      fi
      if [[ -f "plugins/$target/web/package.json" ]]; then
        npm --prefix "plugins/$target/web" ci --no-audit
      fi
      builder="plugins/$target/build.py"
      version=$("$plugin_python" "$builder" --version)
      artifact="$target-$version.zip"
      "$plugin_python" "$builder" "$stage/$artifact"
      ;;
  esac
  if [[ "$artifact" == *.zip ]]; then
    if [[ "$target" != pile-driving-report ]]; then
      "$plugin_python" scripts/release/domains.py record --name "$target" "$stage/$artifact"
    fi
    mv "$stage/$artifact.source.json" "$output/"
  fi
  (
    cd "$stage"
    if command -v sha256sum >/dev/null; then
      sha256sum "$artifact" > "$artifact.sha256"
    else
      shasum -a 256 "$artifact" > "$artifact.sha256"
    fi
  )
  mv "$stage/$artifact" "$stage/$artifact.sha256" "$output/"
  if [[ "$artifact" == *.zip ]]; then
    ln -s "$output/$artifact" "$verify_dir/$artifact"
    ln -s "$output/$artifact.source.json" "$verify_dir/$artifact.source.json"
  fi
  printf '%s\n' "$output/$artifact"
}

for index in "${!targets[@]}"; do
  package_target "${targets[index]}" "${profiles[index]}" "$build_root/$index"
done

if [[ "$joint" == true ]]; then
  "$plugin_python" scripts/release/domains.py verify "$verify_dir"
fi
