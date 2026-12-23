"""Loopback-only fault injection and an optional read-only browser check."""
import base64
import contextlib
import hashlib
from html.parser import HTMLParser
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer, SimpleHTTPRequestHandler
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
from threading import Thread
from urllib.parse import urlsplit

MANIFEST = '/fyva/manifest.json?limit=1'


@contextlib.contextmanager
def serve(server):
    with server:
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield
        finally:
            server.shutdown()
            thread.join()


def certificates(root):
    def openssl(*args):
        subprocess.run(['openssl', *args], cwd=root, check=True, capture_output=True)
    openssl('req', '-new', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
            '-subj', '/CN=Fyva ephemeral CA', '-addext', 'basicConstraints=critical,CA:TRUE',
            '-addext', 'keyUsage=critical,keyCertSign,cRLSign',
            '-keyout', 'ca.key', '-out', 'ca.pem')
    openssl('req', '-new', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=127.0.0.1',
            '-keyout', 'server.key', '-out', 'server.csr')
    (root / 'ext').write_text('subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\n'
                              'keyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n'
                              'subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n')
    openssl('x509', '-req', '-in', 'server.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key',
            '-CAcreateserial', '-days', '1', '-extfile', 'ext', '-out', 'server.pem')
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(root / 'server.pem', root / 'server.key')
    return ctx


class Proxy(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        assert 'Authorization' not in self.headers and 'Cookie' not in self.headers
        if self.server.client:
            assert self.headers['User-Agent'] == 'veruna-desktop-updates'
        self.server.gets.append(self.path)
        if self.server.fault == 'missing':
            self.send_response(404)
            self.end_headers()
            return
        if self.server.fault == 'bad-read' and self.server.status == 201:
            self.send_response(307)
            self.send_header('Location', '/unexpected')
            self.end_headers()
            return
        with contextlib.closing(http.client.HTTPConnection('127.0.0.1', self.server.backend, timeout=60)) as conn:
            conn.request('GET', self.path)
            response = conn.getresponse()
            self.send_response(response.status)
            for key in ('Content-Length', 'Content-Type', 'Location'):
                if value := response.getheader(key):
                    self.send_header(key, value)
            self.end_headers()
            if self.path in self.server.rewrite:
                # Only test responses change. Keep the published store immutable.
                before, after = self.server.rewrite[self.path]
                data = response.read()
                assert before in data and len(before) == len(after)
                self.wfile.write(data.replace(before, after))
            elif self.path == self.server.interrupt:
                self.wfile.write(response.read(65536))
                self.close_connection = True
            else:
                shutil.copyfileobj(response, self.wfile)

    def do_POST(self):
        s = self.server
        assert self.path == '/api/v1/publish/fyva'
        assert self.headers['Authorization'] == 'Bearer ' + s.token
        s.posts += 1
        assert self.headers['Expect'] == '100-continue'
        self.send_response_only(100)
        self.end_headers()
        length = int(self.headers['Content-Length'])
        content = self.headers['Content-Type']
        assert content.startswith('multipart/form-data; boundary=')
        boundary = content.split('boundary=')[1].encode()
        # The proxy operates only on the test fixture, and keeps no request body on disk.
        data = self.rfile.read(length)
        assert s.token.encode() not in data and b'PRIVATE KEY' not in data
        parts = data.split(b'--' + boundary)
        assert len(parts) == 9
        headers, body = parts[1].split(b'\r\n\r\n', 1)
        assert b'name="release"' in headers and b'content-type: application/json' in headers.lower()
        preview = s.expected
        assert json.loads(body) == preview['release']
        for part, spec, artifact in zip(parts[2:-1], preview['parts'], preview['release']['artifacts'], strict=True):
            header, file = part.split(b'\r\n\r\n', 1)
            assert f'name="{spec["name"]}"'.encode() in header
            assert f'filename="{spec["filename"]}"'.encode() in header
            assert file.endswith(b'\r\n') and len(file) == artifact['size_bytes'] + 2
            assert hashlib.sha256(file[:-2]).hexdigest() == artifact['sha256']
        if s.fault == 'redirect':
            self.send_response(307)
            self.send_header('Location', '/unexpected')
            self.end_headers()
            return
        if s.fault == 'hash':
            digest = preview['release']['artifacts'][0]['sha256'].encode()
            data = data.replace(digest, b'0' * 64, 1)
        if s.fault == 'notes':
            data = data.replace(b'# ', b'* ', 1)
        if s.fault == 'filename':
            data = data.replace(b'filename="Fyva-osx-', b'filename="Test-osx-', 1)
        auth = self.headers['Authorization'] if s.fault != 'auth' else 'Bearer invalid'
        with contextlib.closing(http.client.HTTPConnection('127.0.0.1', s.backend, timeout=90)) as conn:
            # Releases authenticates before reading the multipart. Forward only
            # the headers in the negative auth case so we can see the early 401.
            payload = data[:length // 2] if s.fault == 'cut' else data
            conn.request('POST', self.path, None if s.fault == 'auth' else payload, {
                'Authorization': auth, 'Content-Type': content, 'Content-Length': str(length),
                'X-Forwarded-Proto': 'https'})
            if s.fault == 'cut':
                return
            response = conn.getresponse()
            body = response.read()
            s.status = response.status
            if s.status in (200, 201):
                response_json = json.loads(body)
                s.receipt = {k: response_json[k] for k in ('published_at', 'release_id', 'status', 'version')}
            if s.fault == 'lost':
                return
            self.send_response(s.status)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)


def foreign_signature(doc, root):
    """Keep the original kid and signing input, sign it with an unrelated test key."""
    data, signature = json.loads(doc)['jws'].encode().rsplit(b'.', 1)
    key, message = root / 'foreign.pem', root / 'signing-input'
    message.write_bytes(data)
    try:
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'Ed25519', '-out', key], check=True)
        wrong = subprocess.check_output(['openssl', 'pkeyutl', '-sign', '-rawin', '-inkey', key, '-in', message])
    finally:
        key.unlink(missing_ok=True)
        message.unlink(missing_ok=True)
    bad = doc.replace(signature, base64.urlsafe_b64encode(wrong).rstrip(b'='))
    assert bad != doc and len(doc) == len(bad)
    return bad


def client_checks(run, proxy, paths, v, cases):
    """Compare every SDK GET, independently from browser, publisher and audit traffic."""
    for os_name in ('mac', 'win'):
        update = paths[os_name + '_update']
        package = paths[os_name + '_package']
        metadata = [MANIFEST, update]
        for case in cases:
            expected = metadata.copy()
            if case == 'signature':
                part, = [p for p in run.previews[v]['parts'] if p['name'] == os_name + '_update']
                doc = (run.directories[v] / part['filename']).read_bytes()
                bad = foreign_signature(doc, run.tmp)
                proxy.rewrite = {
                    MANIFEST: (hashlib.sha256(doc).hexdigest().encode(), hashlib.sha256(bad).hexdigest().encode()),
                    update: (doc, bad),
                }
            elif case == 'interrupted':
                proxy.interrupt = package
                expected.append(package)
            elif case == 'roundtrip':
                expected += [package] + metadata + metadata + [package]
            env = dict(os.environ, TEST_OS=os_name, TEST_CASE=case, TEST_ORIGIN=run.origin,
                       TEST_CA=str(run.tmp / 'ca.pem'), TEST_INSTALLED='0.2.1' if case == 'older'
                       else v if case == 'current' else '0.2.0',
                       TEST_IDENTITY=str(run.sources['0.2.0'] / 'release/identity.json'))
            proxy.gets.clear()
            proxy.client = True
            try:
                result = subprocess.run([run.client_test, '--ignored', '--exact',
                                         'tests::client::staging_client'], cwd=run.tmp,
                                        env=env, timeout=120, text=True, capture_output=True)
                assert result.returncode == 0 and '1 passed' in result.stdout, result.stdout + result.stderr
                assert proxy.gets == expected, (case, os_name, proxy.gets, expected)
            finally:
                proxy.client, proxy.rewrite, proxy.interrupt = False, {}, None
            print(f'{v} SDK {os_name} {case}: {len(expected)} GET, '
                  f'{expected.count(package)} full, no installer OK', flush=True)


def browser(run, backend, v, paths, production=False):
    site = run.tmp / ('web-' + v)
    shutil.copytree(run.sources[v] / 'website', site)
    index = site / 'index.html'
    links = index.read_bytes()
    prefix = b'https://app.releases.veruna.systems/fyva/latest/'
    assert links.count(prefix) == 2
    if production:
        assert backend is None and run.click and run.origin == 'https://app.releases.veruna.systems'
        endpoint = run.origin
    else:
        endpoint = f'http://127.0.0.1:{backend}'
        base = endpoint + '/fyva/latest/'
        index.write_bytes(links.replace(prefix, base.encode()))

    class Website(SimpleHTTPRequestHandler):
        def __init__(self, *args):
            super().__init__(*args, directory=site)

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Website)
    with serve(server):
        website = f'http://127.0.0.1:{server.server_port}/'
        if run.click:
            command = Path(__file__).with_name('fyva-downloads.cjs')
            inputs = dict(site=website, base=endpoint, paths=paths, production=production,
                          preview=run.previews[v])
            subprocess.run(['node', command, run.chrome], check=True, timeout=120,
                           input=json.dumps(inputs), text=True, cwd=run.tmp)
            return
        page = subprocess.run([run.chrome, '--headless', '--disable-background-networking',
                               '--no-first-run', '--user-data-dir=' + str(run.tmp / ('browser-' + v)),
                               '--virtual-time-budget=10000', '--dump-dom',
                               website], check=True, timeout=60,
                              text=True, capture_output=True).stdout
    class Downloads(HTMLParser):
        def __init__(self):
            super().__init__()
            self.links = []
            self.state = None

        def handle_starttag(self, tag, attrs):
            attr = dict(attrs)
            if attr.get('id') == 'downloads':
                self.state = attr.get('data-state')
            if tag == 'a' and attr.get('class') == 'download':
                assert 'aria-disabled' not in attr, self.state
                self.links.append(attr.get('href'))

    dom = Downloads()
    dom.feed(page)
    assert dom.state == 'ready' and len(dom.links) == 2, dom.state
    for a in run.previews[v]['release']['artifacts']:
        if a['distribution_role'] == 'installer':
            fmt = a['file_type']
            size = a['size_bytes'] / 1e6
            label = f'{size:.1f}'.removesuffix('.0').replace('.', ',')
            assert f'v{v} · {fmt.upper()} · {label} МБ' in page
            assert f"{base}{a['target']}?type=installer&format={fmt}" in dom.links
    print(f'{v} Chromium: both links enabled, targets, versions and sizes OK', flush=True)


def smoke(run, backend, token, history, A, B):
    host = urlsplit(run.origin)
    assert host.hostname == '127.0.0.1' and host.port and host.port >= 1024
    proxy = ThreadingHTTPServer(('127.0.0.1', host.port), Proxy)
    proxy.socket = certificates(run.tmp).wrap_socket(proxy.socket, server_side=True)
    proxy.backend, proxy.token = backend, token
    proxy.posts, proxy.gets, proxy.fault = 0, [], None
    proxy.client, proxy.rewrite, proxy.interrupt = False, {}, None
    ctx = ssl.create_default_context(cafile=run.tmp / 'ca.pem')
    journal = run.tmp / 'publisher'
    journal.mkdir()

    def recorded(v):
        data = (journal / f'fyva-{v}.status.json').read_text()
        assert token not in data and json.loads(data)['digest'] == run.previews[v]['digest']
        return json.loads(data)

    def request(v, fault='', error=None, check=False, guarded=False, skip=False):
        proxy.expected, proxy.fault, proxy.status = run.previews[v], fault, None
        before = proxy.posts
        proxy.gets.clear()
        env = dict(os.environ, TEST_CA=str(run.tmp / 'ca.pem'), TEST_MODE='get' if check else 'post',
                   TEST_RELEASE_DIR=str(run.directories[v]))
        if not check:
            env['RELEASES_TOKEN'] = token
        if guarded:
            env['TEST_JOURNAL'] = str(journal)
        result = subprocess.run([run.test, '--exact', 'publish::tests::loopback', '--ignored', '--nocapture'],
                                cwd=run.sources[v], env=env, text=True, capture_output=True, timeout=300)
        logs = result.stdout + result.stderr
        assert token not in logs
        assert proxy.posts == before + int(not check and not skip), logs
        assert (result.returncode != 0) == bool(error), logs
        if error:
            assert error in logs, logs
        elif not guarded:
            assert len(proxy.gets) == 7 and '"public_verified":true' in logs, logs
        if guarded:
            if skip:
                assert '"state":"published"' in logs
            elif fault == 'bad-read':
                assert recorded(v)['status'] == 'published_unverified'
                assert recorded(v)['receipt'] == dict(proxy.receipt, http_status=201)
            elif fault == 'lost':
                assert recorded(v)['status'] == 'unknown'
                assert recorded(v)['receipt'] is None
        elif not error or fault == 'bad-read':
            info, = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
            expected = None if check else dict(proxy.receipt, http_status=proxy.status)
            assert info == dict(origin=run.origin, version=v, receipt=expected, public_verified=not error)
        print(v, fault or ('GET only' if check else 'publish'), proxy.status, error or 'OK', flush=True)
        proxy.fault = ''
        return proxy.status

    def inspect(v, state, guarded=False):
        before = proxy.posts
        proxy.gets.clear()
        env = dict(os.environ, TEST_CA=str(run.tmp / 'ca.pem'), TEST_MODE='inspect',
                   TEST_RELEASE_DIR=str(run.directories[v]))
        if guarded:
            env.update(TEST_MODE='get', TEST_JOURNAL=str(journal))
        result = subprocess.run([run.test, '--exact', 'publish::tests::loopback', '--ignored', '--nocapture'],
                                cwd=run.sources[v], env=env, text=True, capture_output=True, timeout=300)
        assert token not in result.stdout + result.stderr and proxy.posts == before
        if state == 'missing':
            assert result.returncode and 'HTTP 404' in result.stderr and proxy.gets == [MANIFEST]
            print('404 blocked before POST', flush=True)
            return
        assert result.returncode == 0, result.stdout + result.stderr
        report, = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
        assert report['state'] == state and report['digest'] == run.previews[v]['digest']
        if guarded:
            suffix = 'remote' if state == 'published' else 'before'
            snapshot = journal / f"{report['digest']}.{suffix}.json"
            assert json.loads(snapshot.read_bytes()) == report
        assert proxy.gets[:2] == [MANIFEST, '/api/v1/public/applications/fyva/releases?limit=20&offset=0']
        print(v, 'read-only', state, len(proxy.gets), 'GET', flush=True)

    with serve(proxy):
        probe = subprocess.run([run.probe], capture_output=True, text=True, timeout=60,
                               env=dict(os.environ, VERUNA_STAGING_ORIGIN=run.origin))
        assert probe.returncode and 'UnknownIssuer' in probe.stderr and not proxy.gets, probe.stderr
        print('SDK rejected the private CA (UnknownIssuer)', flush=True)
        # The unmodified production CLI must reject this private test CA.
        result = subprocess.run([run.cli, 'publish', run.directories[A], '--check-only'],
                                cwd=run.sources[A], capture_output=True, text=True, timeout=120)
        assert result.returncode and 'TLS' in result.stderr and not proxy.gets
        proxy.fault = 'missing'
        inspect(A, 'missing')
        proxy.fault = ''
        inspect(A, 'first', guarded=True)
        assert request(A, 'auth', '401') == 401
        request(A, 'redirect', '307')
        assert request(A, 'bad-read', 'Опубликовано', guarded=True) == 201
        assert len(proxy.gets) == 5
        first = proxy.receipt
        inspect(A, 'published', guarded=True)
        assert recorded(A)['status'] == 'public_verified'
        request(A, check=True)
        assert request(A) == 200 and proxy.receipt == first
        print('A', first, flush=True)
        inspect(B, 'upgrade', guarded=True)
        paths = run.audit(A, ctx, keep='mac_installer')
        client_checks(run, proxy, paths, A, ['current', 'older'])
        if run.chrome:
            browser(run, backend, A, paths)
        request(B, 'cut', 'неизвестен')
        run.audit(A, ctx)
        assert request(B, 'hash', '422') == 422
        run.audit(A, ctx)
        assert request(B, 'lost', 'неизвестен', guarded=True) == 201
        second = proxy.receipt
        inspect(B, 'published', guarded=True)
        assert recorded(B)['status'] == 'public_verified'
        request(B, guarded=True, skip=True)
        print('Saved 201 before failed GET. Lost response resolved without duplicate POST.', flush=True)
        assert request(B) == 200 and proxy.receipt == second
        print('B', second, flush=True)
        assert request(B, 'notes', '409') == 409
        assert request(B, 'filename', '409') == 409
        inspect(A, 'historical')
        paths = run.audit(B, ctx, keep='mac_package')
        client_checks(run, proxy, paths, B, ['signature', 'interrupted', 'roundtrip', 'current'])
        from fyva_mac_apply import replace
        replace(run.tmp / 'Fyva-osx-universal-Setup.pkg', run.tmp / 'Fyva-0.2.1-osx-universal-full.nupkg')
        if run.chrome:
            browser(run, backend, B, paths)
        events = history()
        assert len(events) == 2 and {e['release_id'] for e in events} == {first['release_id'], second['release_id']}
        print('Two publication events. Smoke OK.')
