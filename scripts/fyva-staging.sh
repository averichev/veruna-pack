#!/bin/bash
# Keep the publisher key out of Git and out of all commands except a new build.
set -euo pipefail
umask 077
unset RELEASES_TOKEN FYVA_SIGNING_KEY FYVA_KEY_PASSPHRASE
root=$(cd "$(dirname "$0")/.." && pwd -P)
action=${1:?Usage: fyva-staging.sh prepare|next|build EXCHANGE ...}
work=${2:?Missing absolute exchange directory}
[[ "$work" == /* ]]
app="$work/Fyva test"
export CARGO_NET_GIT_FETCH_WITH_CLI=true
if ! veruna-pack publish --help >/dev/null 2>&1; then
    echo 'В PATH нет veruna-pack с командой publish. Соберите CLI из текущего VerunaPack и добавьте его каталог в начало PATH.' >&2
    exit 1
fi
if [[ $action == prepare ]]; then
    fyva=${3:?Missing Fyva repository}
    origin=${4:?Missing HTTPS origin}
    bash "$root/examples/prepare-fyva-test.sh" "$fyva" "$work" "${5:-HEAD}"
    # The local-only bundle predates the staging profile and cannot be used on Windows.
    rm -- "$work/fyva.bundle"
    cd "$app"
    python3 - "$origin" <<'PY'
import json, sys
from pathlib import Path
profile = Path('release.toml')
data = profile.read_text()
assert data.count('[native]') == 1
profile.write_text(data.replace('[native]', '[native]\ndelivery = "staging"'))
Path('release/updates.toml').write_text('origin = ' + json.dumps(sys.argv[1]) + '\n')
PY
    git add -- release.toml release/updates.toml
    git commit -qm 'feat: Встроен адрес изолированного стенда'
    git tag v0.2.0
    cp "$root/examples/fyva-windows-stage.ps1" "$work/"
    v=0.2.0
else
    cd "$app"
    [[ -d .git && ! -L .git && ! -L "$app" && -z $(git remote) && $(git branch --show-current) == main ]]
    [[ -f "$work/0.2.0.json" && -f "$work/test.pem" && ! -L "$work/test.pem" ]]
    [[ -z $(git status --porcelain --untracked-files=all -- . ':!releases') ]]
    if [[ $action == next ]]; then
        [[ $(git rev-parse HEAD) == "$(git rev-parse 'v0.2.0^{commit}')" && ! -e update-test.txt ]]
        veruna-pack verify releases/0.2.0 --platform all
        printf '%s\n' 'Проверка второго пакета' >update-test.txt
        git add -- update-test.txt
        git commit -qm 'fix: Подготовлен второй тестовый пакет'
        v=0.2.1
    elif [[ $action == build ]]; then
        v=${3:?Expected version}
        [[ $v == 0.2.0 || $v == 0.2.1 ]]
        stage=${4:-"$work/Windows $v"}
        identity=${FYVA_SIGN_IDENTITY:-}
        if [[ -z $identity && -f "$HOME/.config/fyva/codesign.sha1" ]]; then
            identity=$(<"$HOME/.config/fyva/codesign.sha1")
        fi
        [[ $identity =~ ^[[:xdigit:]]{40}$ ]] || { echo 'Set a permanent FYVA_SIGN_IDENTITY (SHA-1)' >&2; exit 1; }
        dir=$(python3 - "$work/$v.json" "$v" "$(git rev-parse HEAD)" <<'PY'
import json, sys
plan = json.load(open(sys.argv[1]))
if [plan['version'], plan['source_commit']] != sys.argv[2:] or plan['delivery'] != 'staging':
    sys.exit('Wrong commit or plan')
print(plan['release_dir'])
PY
)
        FYVA_SIGN_IDENTITY="$identity" FYVA_SIGNING_KEY="$work/test.pem" \
            veruna-pack build --platform all --windows-stage "$stage"
        veruna-pack verify "$dir" --platform all
        veruna-pack publish "$dir" --dry-run --json > "$work/$v.preview.json"
        bash "$root/scripts/fyva-mac-signatures.sh" "$work" "$v" "$identity"
        exit 0
    else
        echo 'Expected prepare, next or build' >&2
        exit 1
    fi
fi
[[ -z $(git remote) ]]
veruna-pack plan --platform all --json > "$work/$v.json"
python3 - "$work" "$v" "$(git rev-parse HEAD)" <<'PY'
import json, pathlib, shutil, sys
work = pathlib.Path(sys.argv[1])
p = json.loads((work / (sys.argv[2] + '.json')).read_bytes())
if [p['version'], p['source_commit']] != sys.argv[2:] or not p['test_only'] or p['delivery'] != 'staging':
    sys.exit('Wrong version or plan')
if p['version'] == '0.2.0':
    shutil.copytree('website', work / 'website')
    site = work / 'website/index.html'
    links = site.read_bytes()
    prefix = b'https://app.releases.veruna.systems/fyva/latest/'
    if links.count(prefix) != 2:
        sys.exit('Expected exactly two installer links')
    site.write_bytes(links.replace(prefix, p['origin'].encode() + b'/fyva/latest/'))
PY
git bundle create "$work/$v.bundle" refs/heads/main --tags
git bundle verify "$work/$v.bundle"
cargo fetch --locked
cargo fetch --locked --manifest-path desktop/runtime/Cargo.toml
