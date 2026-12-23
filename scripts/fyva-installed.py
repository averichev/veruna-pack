#!/usr/bin/env python3
"""Check a running installation against a trusted full package, without starting the GUI."""
import argparse
import ctypes
import hashlib
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import time
from zipfile import ZipFile


def exited(pid):
    if pid is None:
        return True
    if sys.platform == 'darwin':
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return True
        return False
    # os.kill(pid, 0) on Windows could terminate a process.
    script = f'[bool](Get-Process -Id {pid} -ErrorAction SilentlyContinue)'
    result = subprocess.check_output(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', script])
    return result.strip() == b'False'


def running():
    if sys.platform == 'darwin':
        ids = subprocess.run(['pgrep', '-ix', 'Fyva'], capture_output=True, text=True, check=False)
        if ids.returncode not in (0, 1):
            raise RuntimeError('pgrep failed')
        result = []
        lib = ctypes.CDLL('/usr/lib/libproc.dylib')
        for pid in map(int, ids.stdout.split()):
            path = ctypes.create_string_buffer(4096)
            if lib.proc_pidpath(pid, path, len(path)) <= 0:
                return []
            result.append((pid, Path(os.fsdecode(path.value))))
        return result
    script = """[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    $apps = @(Get-Process -Name 'fyva' -ErrorAction SilentlyContinue | Select-Object Id,Path)
    ConvertTo-Json -InputObject $apps -Compress"""
    data = subprocess.check_output(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', script])
    apps = json.loads(data.decode('utf-8-sig'))
    if any(not p.get('Path') for p in apps):
        return []  # Process exiting, or path unavailable. Never count that as success.
    return [(p['Id'], Path(p['Path'])) for p in apps]


def mapped_executable(pid, exe):
    # A renamed app may leave its original inode mapped while --version already
    # launches the replacement at the same path. Intersect PID, text and file.
    result = subprocess.run(['/usr/sbin/lsof', '-nP', '-a', '-p', str(pid), '-d', 'txt', '-Fp', exe],
                            capture_output=True, timeout=10)
    return result.returncode == 0 and f'p{pid}'.encode() in result.stdout.splitlines()


def staging_record(package, version, platform):
    """Require the checked B package from the same test release on both hosts."""
    manifest = json.loads(package.with_name('release.json').read_bytes())
    target = {'darwin': 'macos', 'win32': 'windows'}[platform]
    with package.open('rb') as f:
        digest = hashlib.file_digest(f, 'sha256').hexdigest()
    matches = [a for a in manifest['artifacts'] if a['os'] == target and a['name'] == package.name
               and a['roles'] == ['archive'] and a['sha256'] == digest and a['size_bytes'] == package.stat().st_size]
    if (manifest.get('delivery') != 'staging' or manifest.get('test_only') is not True
            or manifest['version'] != version or manifest['application'] != 'fyva' or len(matches) != 1):
        raise ValueError('Expected the verified staging package for this platform')
    return dict(delivery='staging', source_commit=manifest['source_commit'],
                config_sha256=manifest['config_sha256'], package_sha256=digest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('version')
    parser.add_argument('package', type=Path, help='Full nupkg from a separately verified release')
    parser.add_argument('--after', type=int, help='PID of the previous running instance')
    parser.add_argument('--staging', action='store_true', help='Bind the VM result to the adjacent staging release.json')
    args = parser.parse_args()
    if not re.fullmatch(r'(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}', args.version) or \
            any(int(x) > 65535 for x in args.version.split('.')):
        parser.error('Expected a stable version X.Y.Z')
    if args.after is not None and args.after <= 0:
        parser.error('Expected a positive PID')
    if sys.platform == 'darwin':
        app = Path('/Applications/Fyva.app')
        relative = 'Contents/MacOS/Fyva'
        exe = app / relative
    elif sys.platform == 'win32':
        relative = 'fyva.exe'
        exe = Path(os.environ['LOCALAPPDATA']) / 'Fyva/current' / relative
    else:
        sys.exit('Use a clean Mac or Windows test machine')
    record = staging_record(args.package, args.version, sys.platform) if args.staging else {}
    with ZipFile(args.package) as package:
        expected = hashlib.sha256(package.read('lib/app/' + relative)).digest()
    end = time.monotonic() + 120
    while time.monotonic() < end:
        current = running()
        if len(current) == 1 and current[0][1] == exe and exited(args.after):
            break
        time.sleep(1)
    else:
        sys.exit('Expected one new Fyva process at the installation path')
    pid, actual = current[0]
    if exe.resolve(strict=True) != exe or hashlib.sha256(exe.read_bytes()).digest() != expected:
        sys.exit('Installation path or binary differs from the trusted package')
    if sys.platform == 'darwin':
        if not mapped_executable(pid, exe):
            sys.exit('The running process is not using the installed executable')
        subprocess.run(['codesign', '--verify', '--strict', '--all-architectures', app], check=True)
    version = subprocess.check_output([exe, '--version'], text=True, timeout=10)
    time.sleep(2)
    if (version != args.version + '\n' or running() != current
            or hashlib.sha256(exe.read_bytes()).digest() != expected
            or (sys.platform == 'darwin' and not mapped_executable(pid, exe))):
        sys.exit('Unexpected version or unstable process count')
    print(json.dumps(dict(pid=pid, after=args.after, platform=sys.platform,
                          path=str(actual), version=args.version, sha256=expected.hex(), **record)))


if __name__ == '__main__':
    os.environ.pop('RELEASES_TOKEN', None)
    main()
