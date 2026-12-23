#!/bin/bash
# Secondary check on a Mac with a pre-provisioned cargo-xwin cache. Never a native MSVC run.
set -euo pipefail
umask 077
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE CARGO_ENCODED_RUSTFLAGS
work=${1:?Usage: fyva-cross-check.sh EXCHANGE VERSION}
v=${2:?Missing version}
[[ "$work" == /* && "$v" =~ ^0\.2\.[01]$ ]]
cd "$work/Fyva test"
[[ -z $(git remote) && -z $(git status --porcelain --untracked-files=all -- . ':!releases') ]]
commit=$(git rev-parse HEAD)
python3 - "$work/$v.json" "$v" "$commit" <<'PY'
import json, sys
p = json.load(open(sys.argv[1]))
if [p['version'], p['source_commit']] != sys.argv[2:] or p['delivery'] != 'staging':
    sys.exit('Wrong plan')
PY
triple=x86_64-pc-windows-msvc
cache="$work/xwin"
sdk=${XWIN_CACHE_DIR:-"$HOME/Library/Caches/cargo-xwin"}/xwin
[[ -d "$sdk/sdk/include" ]] || { echo "Provision cargo-xwin first" >&2; exit 1; }
export VERUNA_RELEASE_VERSION="$v" VERUNA_TARGET=windows-x86_64
mkdir -p "$cache"
cargo run --quiet --locked --offline --target-dir "$cache" --example native_metadata -- windows "$cache/Fyva.rc"
RUSTFLAGS='-C target-feature=+crt-static' cargo xwin build --manifest-path desktop/runtime/Cargo.toml \
    --release --locked --offline --lib --target-dir "$cache" --target "$triple"
src="$PWD/desktop/windows"
cd "$cache"
llvm-rc /fo Fyva.res Fyva.rc
clang-cl -fuse-ld=lld --target="$triple" /nologo /std:c11 /utf-8 /O2 /MT /DFYVA_UPDATES /Fefyva.exe \
    -imsvc"$sdk/crt/include" -imsvc"$sdk/sdk/include/ucrt" -imsvc"$sdk/sdk/include/um" \
    -imsvc"$sdk/sdk/include/shared" "$src"/{Fyva,Editor,Icons,Applications}.c Fyva.res \
    "$triple/release/fyva_runtime.lib" user32.lib gdi32.lib shell32.lib advapi32.lib comdlg32.lib \
    imm32.lib kernel32.lib ntdll.lib userenv.lib ws2_32.lib dbghelp.lib synchronization.lib \
    /link /SUBSYSTEM:WINDOWS /OPT:REF "/libpath:$sdk/crt/lib/x86_64" \
    "/libpath:$sdk/sdk/lib/um/x86_64" "/libpath:$sdk/sdk/lib/ucrt/x86_64"
llvm-readobj --coff-imports fyva.exe > "imports-$v.txt"
if grep -Eiq 'Name: (VCRUNTIME|MSVCP|MSVCR|ucrtbase|api-ms-win-crt-).*\.dll' "imports-$v.txt"; then
    echo "Unexpected dynamic CRT" >&2; exit 1
fi
if [[ -n ${FYVA_CROSS_TEST_SIGNER:-} ]]; then
    "$FYVA_CROSS_TEST_SIGNER" "$cache/fyva.exe"
fi
python3 - "$work/Cross $v" "$v" "$commit" "$work/$v.json" <<'PY'
import hashlib, json, pathlib, sys
out = pathlib.Path(sys.argv[1])
(out / 'payload').mkdir(parents=True)
data = pathlib.Path('fyva.exe').read_bytes()
plan = json.load(open(sys.argv[4]))
(out / 'payload/fyva.exe').write_bytes(data)
(out / 'stage.json').write_text(json.dumps(dict(source_commit=sys.argv[3], version=sys.argv[2],
    delivery=plan['delivery'], config_sha256=plan['config_sha256'],
    target='windows-x86_64', file_name='fyva.exe', size_bytes=len(data), sha256=hashlib.sha256(data).hexdigest())))
PY
