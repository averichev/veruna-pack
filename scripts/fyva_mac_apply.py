"""Exercise the real UpdateMac on verified downloads only, never /Applications."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from zipfile import ZipFile


def replace(installer, package):
    with tempfile.TemporaryDirectory(prefix='fyva-apply-', dir='/private/tmp') as temp:
        home = Path(temp)
        env = dict(PATH='/usr/bin:/bin:/usr/sbin:/sbin', HOME=temp, CFFIXED_USER_HOME=temp, TMPDIR=temp)
        expanded = home / 'expanded'
        subprocess.run(['pkgutil', '--expand-full', installer, expanded], env=env, check=True)
        source, = expanded.glob('*.pkg/Payload/Fyva.app')
        app = home / 'Fyva.app'
        source.rename(app)
        exe = app / 'Contents/MacOS/Fyva'
        updater = exe.with_name('UpdateMac')
        cache = home / 'packages'
        cache.mkdir()
        target = cache / package.name
        shutil.copyfile(package, target)
        profile = f'''(version 1)
(allow default)
(deny network*)
(deny file-write*)
(allow file-write* (subpath "{temp}") (literal "/dev/null"))
(deny process-exec)
(allow process-exec (literal "{updater}") (literal "{exe}"))
'''
        def verify(version):
            subprocess.run(['codesign', '--verify', '--strict', '--all-architectures', app], check=True, env=env)
            output = subprocess.check_output(['sandbox-exec', '-p', profile, exe, '--version'], env=env, timeout=10)
            assert output == (version + '\n').encode()
            return hashlib.sha256(exe.read_bytes()).digest()

        old = verify('0.2.0')
        for blocked in (True, False):
            log = home / f'apply-{blocked}.log'
            policy = profile
            if blocked:
                policy += f'(deny file-write* (subpath "{app}"))'
            # The disposable PID models the wait only. No desktop session or input hooks.
            with subprocess.Popen(['/bin/sleep', '2'], env=env) as host:
                args = ['sandbox-exec', '-p', policy, updater, 'apply', '--package', target,
                        '--waitPid', str(host.pid), '--silent', '--norestart', '--root', app,
                        '--packageDir', cache, '--log', log]
                with subprocess.Popen(args, cwd=home, env=env, stdout=subprocess.DEVNULL) as child:
                    time.sleep(.5)
                    assert child.poll() is None and old == hashlib.sha256(exe.read_bytes()).digest()
                    host.wait()
                    result = child.wait(timeout=45)
            events = log.read_text()
            assert 'Replacing bundle' in events, events
            if blocked:
                assert result != 0 and verify('0.2.0') == old, events
                print('UpdateMac: replacement denied after PID exit, original 0.2.0 intact')
            else:
                assert result == 0, events
                with ZipFile(package) as archive:
                    expected = hashlib.sha256(archive.read('lib/app/Contents/MacOS/Fyva')).digest()
                assert verify('0.2.1') == expected != old
                print('UpdateMac: replacement OK, 0.2.1 --version, codesign and binary match, no GUI restart')
