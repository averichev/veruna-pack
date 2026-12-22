#!/bin/bash
# Separate, opt-in test with real vpk. No installation, upload or tag in a working repository.
set -euo pipefail
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE
root=$(cd "$(dirname "$0")/.." && pwd)
base=$(mktemp -d)
work="$base/local exchange"
echo "Test directory: $work"
trap 'rm -f "$work/test.pem"' EXIT
"$root/examples/prepare-fyva-test.sh" "$1" "$work" "${2:-HEAD}"
cd "$work/Fyva test"
if [[ -f desktop/runtime/Cargo.toml ]]; then
    CARGO_NET_GIT_FETCH_WITH_CLI=true cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
fi
veruna-pack plan --platform all --json > "$work/plan.json"
cat "$work/plan.json"
veruna-pack plan --platform macos --json > "$work/mac.json"
dir=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["release_dir"] or sys.exit(1))' < "$work/mac.json")
FYVA_SIGNING_KEY="$work/test.pem" veruna-pack build --platform macos
rm "$work/test.pem"
veruna-pack verify "$dir" --platform macos
veruna-pack build --platform macos
ls -1 "$dir"
