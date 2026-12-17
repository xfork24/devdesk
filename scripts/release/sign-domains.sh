#!/usr/bin/env bash
set -euo pipefail
: "${DEVDESK_RELEASE_DOMAIN_KEY:?release environment must supply an Ed25519 key}"
: "${DEVDESK_RELEASE_DOMAIN_PUBLIC_KEY:?release environment must supply the approved public key}"
: "${DEVDESK_RELEASE_DOMAIN_KEY_ID:?release environment must supply the approved key ID}"
if [[ $# -eq 0 ]]; then
  printf '%s\n' 'Expected release domain archives' >&2
  exit 2
fi
directory="$(dirname "$1")"
python3 "$(dirname "$0")/domains.py" verify "$directory"
expected=("$directory"/*.zip)
if [[ $# -ne ${#expected[@]} ]]; then
  printf '%s\n' 'Expected one signature input per release domain' >&2
  exit 2
fi
for path in "${expected[@]}"; do
  found=false
  for selected in "$@"; do
    if [[ "$path" -ef "$selected" ]]; then found=true; fi
  done
  if [[ "$found" != true ]]; then echo "Missing signature input $path" >&2; exit 2; fi
done
umask 077
key_file="$(mktemp)"
trap 'rm -f "$key_file"' EXIT
printf '%s\n' "$DEVDESK_RELEASE_DOMAIN_KEY" > "$key_file"
unset DEVDESK_RELEASE_DOMAIN_KEY
sdk="$(dirname "$0")/../../sdk/domain/cli/devdesk-domain.mjs"
for archive in "$@"; do
  node "$sdk" sign "$archive" --key "$key_file" --key-id "$DEVDESK_RELEASE_DOMAIN_KEY_ID" --publisher DevDesk
  node "$sdk" verify "$archive" --public-key "$DEVDESK_RELEASE_DOMAIN_PUBLIC_KEY"
done
