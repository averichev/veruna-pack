#!/bin/bash
# Test copy only. Never change the supplied checkout or create a tag there.
set -euo pipefail
umask 077
unset FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE RELEASES_TOKEN
source_repo=${1:?Usage: prepare-fyva-test.sh FYVA_REPO NEW_DIRECTORY [COMMIT]}
work=${2:?Missing exchange directory}
commit=${3:-HEAD}
example="$(cd "$(dirname "$0")" && pwd)/fyva.release.toml"
[[ $work == /* && ! -e $work ]] || { echo "Expected a new absolute directory" >&2; exit 1; }
top=$(git -C "$source_repo" rev-parse --show-toplevel)
top=$(cd "$top" && pwd -P)
parent=$(cd "$(dirname "$work")" && pwd -P)
[[ "$parent/" != "$top/"* ]] || { echo "Use a directory outside the source repository" >&2; exit 1; }
mkdir "$work"
app="$work/Fyva test"
mkdir "$app"
git -C "$top" archive --format=tar "$commit" | tar -xf - -C "$app"
cd "$app"
# Never carry a publisher's endpoint or identity into the disposable test repository.
[[ ! -L release ]] || { echo "Unexpected release symlink" >&2; exit 1; }
rm -f -- release.toml release/updates.toml release/identity.json
git init -q -b main
git config user.name "VerunaPack local test"
git config user.email "native-test@example.invalid"
git config commit.gpgsign false
git add -A
git commit -qm "chore: Сохранён снимок для локальной проверки"
cp "$example" release.toml
mkdir -p release
openssl genpkey -algorithm Ed25519 -out "$work/test.pem"
openssl pkey -in "$work/test.pem" -pubout -outform DER | python3 -c '
import base64, json, sys, uuid
der = sys.stdin.buffer.read()
if len(der) != 44 or der[:12].hex() != "302a300506032b6570032100":
    sys.exit("Expected Ed25519 SubjectPublicKeyInfo")
key = base64.urlsafe_b64encode(der[12:]).decode().rstrip("=")
print(json.dumps({"product_id": str(uuid.uuid4()), "updates": {
    "public_key": {"kty": "OKP", "crv": "Ed25519", "x": key}
}}, indent=2))
' > release/identity.json
git add -- release.toml release/identity.json
git commit -qm "fix: Добавлены настройки тестовой сборки"
git bundle create "$work/fyva.bundle" refs/heads/main
echo "$app"
