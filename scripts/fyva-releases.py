#!/usr/bin/env python3
"""Run a disposable Releases on loopback. Only the publishing process receives a bearer."""
import argparse
import contextlib
import hashlib
import http.client
import http.cookiejar
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import tomllib
from urllib.parse import urlsplit
from urllib.request import build_opener, HTTPCookieProcessor, ProxyHandler, Request

ROOT = Path(__file__).resolve().parents[1]
A, B = '0.2.0', '0.2.1'
for name in ('RELEASES_TOKEN', 'FYVA_SIGNING_KEY', 'FYVA_KEY_PASSPHRASE'):
    os.environ.pop(name, None)


def command(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def cargo_binary(repo, *args):
    build = command('cargo', *args, '--locked', '--message-format=json-render-diagnostics', cwd=repo,
                    stdout=subprocess.PIPE, text=True)
    paths = [entry['executable'] for entry in map(json.loads, build.stdout.splitlines())
             if entry.get('executable') and entry['reason'] == 'compiler-artifact']
    if len(paths) != 1:
        raise RuntimeError('Expected one cargo executable')
    return paths[0]


@contextlib.contextmanager
def releases(binary, root, port, origin):
    if not port:
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', 0))
            port = listener.getsockname()[1]
    addr = f'127.0.0.1:{port}'
    base = 'http://' + addr
    env = dict(PATH=os.environ['PATH'], HOME=str(root), SERVER__BIND=addr,
               SERVER__AUTO_PORT='false', SERVER__OPEN_BROWSER='false',
               DATABASE__PATH=str(root / 'db/releases.sqlite'),
               STORAGE__DIRECTORY=str(root / 'store/artifacts'),
               STORAGE__ICONS_DIRECTORY=str(root / 'store/icons'),
               DOWNLOAD__PUBLIC_BASE_URL=origin, SELF_UPDATE__MANIFEST_URL='')
    password = secrets.token_urlsafe(27)
    command(binary, 'admin', 'bootstrap', '--stdin', cwd=root, env=env, timeout=30,
            input=f'owner\n{password}\n', capture_output=True, text=True)
    log = root / 'releases.log'
    with log.open('w') as stream:
        process = subprocess.Popen([binary], cwd=root, env=env, stdout=stream, stderr=stream)
    try:
        for _ in range(150):
            if process.poll() is not None:
                raise RuntimeError('Releases exited during startup')
            if 'Veruna Releases started' in log.read_text():
                break
            time.sleep(.1)
        else:
            raise TimeoutError('Releases startup')
        opener = build_opener(ProxyHandler({}), HTTPCookieProcessor(http.cookiejar.CookieJar()))
        headers = {'Origin': base, 'X-Veruna-Request': '1', 'Content-Type': 'application/json'}

        def admin(path, payload=None, method='POST'):
            data = json.dumps(payload).encode() if payload is not None else None
            req = Request(base + '/api/v1/' + path, data=data, method=method, headers=headers)
            with opener.open(req, timeout=15) as result:
                return json.loads(result.read() or 'null')

        session = admin('auth/login', dict(username='owner', password=password))
        headers['X-CSRF-Token'] = session['csrf_token']
        app = admin('admin/applications', dict(name='Фыва', slug='fyva'))
        path = 'admin/applications/' + app['id']
        app = admin(path, dict(visibility='public'), 'PATCH')
        assert app['status'] == 'active' and app['visibility'] == 'public'
        key = admin(path + '/publication-tokens', dict(name='Fyva isolated run'))
        print(f'Releases {base}, fyva active/public, public_base_url={origin}', flush=True)
        try:
            yield port, key['token'], lambda: admin(path + '/publication-history', method='GET')
        finally:
            admin(path + '/publication-tokens/' + key['id'] + '/revoke', {})
            assert all(val not in log.read_text() for val in (password, key['token']))
    finally:
        if process.poll() is None:
            process.send_signal(signal.SIGTERM)
            try:
                process.wait(timeout=25)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


class Run:
    def __init__(self, args, tmp):
        self.work = args.work.resolve(strict=True)
        self.app = self.work / 'Fyva test'
        self.tmp = tmp
        # Each independent CLI invocation rechecks both full packages and installers.
        self.cli = cargo_binary(ROOT, 'build', '--release', '--bin', 'veruna-pack')
        self.server = cargo_binary(args.releases, 'build', '--release', '--bin', 'veruna-releases')
        self.chrome = args.chrome
        self.click = args.browser_downloads
        self.sources = {}
        self.previews = {}
        self.directories = {}
        for v in (A, B):
            plan = json.loads((self.work / f'{v}.json').read_bytes())
            source = tmp / ('source-' + v)
            command('git', 'clone', '-q', '--no-hardlinks', '--no-checkout', self.app, source)
            command('git', 'remote', 'remove', 'origin', cwd=source)
            command('git', 'checkout', '-q', '--detach', 'v' + v + '^{commit}', cwd=source)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=source, text=True).strip()
            assert sha == plan['source_commit'] and plan['version'] == v
            self.sources[v] = source
            directory = (self.app / plan['release_dir']).resolve(strict=True)
            self.directories[v] = directory
            preview = json.loads(subprocess.check_output(
                [self.cli, 'publish', directory, '--dry-run', '--json'], cwd=source))
            if not preview['can_publish']:
                raise ValueError(preview['reason'])
            # The CLI has compared the operator's origin to the verified Git snapshot.
            if v == A:
                self.origin = preview['origin']
            assert self.origin == preview['origin'] and preview['version'] == v
            self.previews[v] = preview
        for path in ('release/identity.json', 'release/updates.toml', 'release.toml', 'desktop/runtime/Cargo.toml'):
            assert (self.sources[A] / path).read_bytes() == (self.sources[B] / path).read_bytes()
        # Build the verifier and the TLS probe from the exact SDK used by both clients.
        with (self.sources[A] / 'desktop/runtime/Cargo.toml').open('rb') as f:
            deps = tomllib.load(f)['workspace']['dependencies']
        rev = deps['veruna-desktop-updates']['rev']
        sdk = tmp / 'sdk'
        command('git', 'clone', '-q', '--no-hardlinks', '--no-checkout', args.sdk, sdk)
        command('git', 'checkout', '-q', '--detach', rev, cwd=sdk)
        assert subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=sdk, text=True).strip() == rev
        self.fixture = cargo_binary(sdk, 'build', '--example', 'verify_fixture')
        if args.mode == 'smoke':
            self.test = cargo_binary(ROOT, 'test', '--release', '--bin', 'veruna-pack', '--no-run')
            shutil.copy(ROOT / 'scripts/fyva-tls.rs', sdk / 'examples/')
            self.probe = cargo_binary(sdk, 'build', '--example', 'fyva-tls')
            # Add only test code to the disposable SDK checkout. Neither the installed
            # app nor the stock TLS probe above can see the temporary loopback root.
            shutil.copy(ROOT / 'scripts/fyva-client.rs', sdk / 'src/tests/')
            with (sdk / 'src/tests/client.rs').open('a') as f:
                f.write('\n#[cfg(unix)]\ninclude!("fyva-client.rs");\n')
            with (sdk / 'src/transport.rs').open('a') as f:
                f.write('\n#[cfg(test)]\npub(crate) fn for_test(agent: ureq::Agent) -> Https { Https(agent) }\n')
            self.client_test = cargo_binary(sdk, 'test', '--lib', '--no-run')

    def audit(self, v, context=None, keep=None):
        """Independent public GETs with trusted local names and SDK identity. No redirects."""
        host = urlsplit(self.origin)

        def get(path, status=200, dest=None):
            client = http.client.HTTPSConnection(host.hostname, host.port, context=context, timeout=60)
            try:
                client.request('GET', path, headers={'User-Agent': 'fyva-audit'})
                response = client.getresponse()
                assert response.status == status, (path, response.status)
                if status == 307:
                    return response.getheader('Location')
                if dest is None:
                    return json.loads(response.read(1048576))
                with dest.open('xb') as f:
                    shutil.copyfileobj(response, f)
            finally:
                client.close()

        doc = get('/fyva/manifest.json?limit=1')
        assert doc['schema_version'] == 2 and doc['app'] == 'fyva'
        preview = self.previews[v]
        paths = {}
        names = {p['name']: p['filename'] for p in preview['parts']}
        with tempfile.TemporaryDirectory(dir=self.tmp) as download:
            for a in preview['release']['artifacts']:
                role, target, fmt = a['distribution_role'], a['target'], a['file_type']
                latest = doc['latest_by_type'][role][target]
                assert latest['version'] == v and len(latest['artifacts']) == (1 if role == 'installer' else 2)
                remote, = [f for f in latest['artifacts'] if f['format'] == fmt]
                assert remote['purpose'] == role and remote['target'] == target
                path = f"/fyva/releases/{v}/artifacts/{remote['id']}/download"
                assert remote['download_url'] == self.origin + path
                paths[a['file']] = path
                if role == 'installer':
                    assert get(f'/fyva/latest/{target}?type=installer&format={fmt}', 307) == path
                name = names[a['file']]
                dest = Path(download) / name
                get(path, dest=dest)
                assert dest.stat().st_size == a['size_bytes'] == remote['size_bytes']
                with dest.open('rb') as f:
                    assert hashlib.file_digest(f, 'sha256').hexdigest() == a['sha256'] == remote['sha256']
                assert dest.read_bytes() == (self.directories[v] / name).read_bytes()
            for os_name, part in [('macos', 'mac_update'), ('windows', 'win_update')]:
                command(self.fixture, os_name, self.sources[A] / 'release/identity.json', Path(download) / names[part])
            if keep:
                (Path(download) / names[keep]).rename(self.tmp / names[keep])
        print(f'{v} manifest, 6 downloads, both /latest redirects and both SDK signatures OK', flush=True)
        return paths

    def serve(self, token):
        receipts = {}
        print('Commands: publish 0.2.0 | check 0.2.0 | publish 0.2.1 | check 0.2.1 | exit')
        while True:
            try:
                words = input('fyva> ').split()
            except EOFError:
                return
            if words == ['exit']:
                return
            if len(words) != 2 or words[0] not in ('publish', 'check') or words[1] not in (A, B):
                continue
            action, v = words
            env = dict(os.environ)
            if action == 'publish':
                env['RELEASES_TOKEN'] = token
            flag = '--staging' if action == 'publish' else '--check-only'
            result = subprocess.run([self.cli, 'publish', self.directories[v], flag, '--json'],
                                    cwd=self.sources[v], env=env, stdout=subprocess.PIPE, text=True)
            # A POST receipt is valid even if the subsequent public GET failed.
            if result.stdout:
                info = json.loads(result.stdout)
                print(result.stdout, end='', flush=True)
                if receipt := info['receipt']:
                    identity = (receipt['release_id'], receipt['published_at'])
                    if v in receipts and (receipt['http_status'] != 200 or receipts[v] != identity):
                        raise RuntimeError('Unexpected publication identity on retry')
                    receipts[v] = identity
            if result.returncode == 0:
                try:
                    self.audit(v)
                except Exception as e:
                    print('Independent audit failed', type(e).__name__, 'Retry check', v)


def main():
    if not __debug__:
        raise RuntimeError('Run without python -O')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['serve', 'smoke'])
    parser.add_argument('work', type=Path)
    parser.add_argument('--releases', type=Path, default=ROOT.parent / 'Релизы')
    parser.add_argument('--sdk', type=Path, default=ROOT.parent / 'veruna-desktop-updates')
    parser.add_argument('--port', type=int)
    parser.add_argument('--chrome', type=Path)
    parser.add_argument('--browser-downloads', action='store_true',
                        help='Click both installer links in Chromium (needs Node and playwright-core)')
    args = parser.parse_args()
    if args.browser_downloads and (not args.chrome or args.mode != 'smoke'):
        parser.error('--browser-downloads requires smoke and --chrome')
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix='fyva-stage-') as tmp:
        run = Run(args, Path(tmp))
        with releases(run.server, Path(tmp), args.port, run.origin) as (port, token, history):
            if args.mode == 'smoke':
                from fyva_smoke import smoke
                smoke(run, port, token, history, A, B)
            else:
                run.serve(token)


if __name__ == '__main__':
    main()
