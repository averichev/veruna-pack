#!/bin/bash
# Audit both signed slices in both containers without installing the application.
set -euo pipefail
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE
work=${1:?Exchange directory}
v=${2:?Version}
id=${3:?Expected certificate SHA-1}
[[ $id =~ ^[[:xdigit:]]{40}$ && $v =~ ^0\.2\.[01]$ ]]
cd "$work/Fyva test"
dir="releases/$v"
pkg="$dir/Fyva-osx-universal-Setup.pkg"
out=$(mktemp -d "$work/check-$v.XXXXXXXX")
pkgutil --expand-full "$pkg" "$out/pkg"
exe=$(find "$out/pkg" -path '*/Fyva.app/Contents/MacOS/Fyva' -type f -print -quit)
[[ -n $exe ]]
app=${exe%/Contents/MacOS/Fyva}
codesign --verify --strict --all-architectures "$app"
unzip -p "$dir/Fyva-$v-osx-universal-full.nupkg" lib/app/Contents/MacOS/Fyva >"$out/update"
cmp "$exe" "$out/update"
for file in "$exe" "$out/update"; do
    for arch in arm64 x86_64; do
        prefix="$out/$(basename "$file")-$arch-"
        codesign --display --arch "$arch" --extract-certificates="$prefix" "$file"
        [[ $(shasum -a 1 "$prefix"0 | cut -d' ' -f1) == "$(echo "$id" | tr A-F a-f)" ]]
        cert=$(shasum -a 256 "$prefix"0 | cut -d' ' -f1)
        if [[ $v == 0.2.0 && ! -e "$work/mac-cert.sha256" ]]; then
            echo "$cert" > "$work/mac-cert.sha256"
        fi
        [[ $cert == "$(cat "$work/mac-cert.sha256")" ]]
        echo "$v $arch $cert"
    done
done
python3 tests/updates/native_startup.py "$exe" "$v"
audit() {
    local rc=0
    "$@" || rc=$?
    printf '%s exit=%s\n' "$1" "$rc"
    if [[ $rc != 0 && -n ${VERUNA_MACOS_NOTARY_PROFILE:-} ]]; then return "$rc"; fi
}
{
    audit pkgutil --check-signature "$pkg"
    audit spctl --assess --type install --verbose=2 "$pkg"
    audit spctl --assess --type execute --verbose=2 "$app"
    if [[ -n ${VERUNA_MACOS_NOTARY_PROFILE:-} ]]; then
        audit xcrun stapler validate "$pkg"
    else
        echo 'Notarization not requested. No online ticket lookup.'
    fi
} >"$out/trust.txt" 2>&1
cat "$out/trust.txt"
echo "$out"
