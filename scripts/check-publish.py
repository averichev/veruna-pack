"""POST signed fixtures to disposable Releases on loopback. No external server or credentials."""
import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(root / 'scripts/fyva-releases.py'))
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--releases', type=Path, default=root.parent / 'Релизы')
parser.add_argument('--native', type=Path, nargs='+', help='Separate Fyva builds from the same checkout')
parser.add_argument('--together', type=Path, help='Fyva checkout with matching local builds of both platforms')
args = parser.parse_args()
os.umask(0o077)
build = helpers['cargo_binary']
test = build(root, 'test', '--bin', 'veruna-pack', '--no-run')
binary = build(args.releases, 'build', '--release', '--bin', 'veruna-releases')
fixture = json.loads((root / 'tests/fixtures/native-update.json').read_bytes())
identity = dict(product_id=fixture['payload']['product_id'], public_key=fixture['public_key']['x'])


def check(profile, directories):
    with tempfile.TemporaryDirectory(prefix='vp-releases-') as tmp:
        with helpers['releases'](binary, Path(tmp), 0, '', identity if profile == 'standalone' else None) as (port, token, history):
            for directory in directories:
                env = dict(os.environ, TEST_PORT=str(port), RELEASES_TOKEN=token,
                           TEST_PROFILE=profile, TEST_RELEASE_DIR=str(directory.resolve()))
                result = subprocess.run([test, '--exact', 'publish::tests::profile_loopback',
                                         '--ignored', '--nocapture'], cwd=directory, env=env,
                                        capture_output=True, text=True, timeout=300)
                logs = result.stdout + result.stderr
                if token in logs or result.returncode or '1 passed' not in logs:
                    raise RuntimeError(logs.replace(token, '[redacted]'))
                print(profile, logs.strip())
            if len(history()) != len(directories):
                raise RuntimeError('Unexpected publication count')


check('standalone', [root])
check('tauri', [root])
if args.native:
    for directory in args.native:
        check('native', [directory])
if args.together:
    check('pair', [args.together])
