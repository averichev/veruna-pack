#!/usr/bin/env python3
"""Invoked as the tracked stage script or as vpk on PATH in an isolated CLI test."""
from hashlib import sha256
from pathlib import Path
import json
import os
import plistlib
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile


env = os.environ
args = sys.argv[1:]
mode = env.get("TEST_FAILURE")
identity = env.get("TEST_APP_IDENTITY", "-")
assert not {"TEST_KEY", "TEST_PASSWORD", "FYVA_SIGNING_KEY", "FYVA_KEY_PASSPHRASE",
            "CARGO_BUILD_TARGET", "RELEASES_TOKEN"} & env.keys()
assert not any(k.upper().startswith("VPK_") for k in env)
assert not any("PRIVATE KEY" in a for a in sys.argv)


def run(*cmd, **kwargs):
    subprocess.run(cmd, check=True, **kwargs)


def stage():
    assert args == ["--stage"]
    assert Path.cwd().name == "source" and not Path(".git").exists()
    out, cache = map(Path, (env["VERUNA_OUTPUT_DIR"], env["CARGO_TARGET_DIR"]))
    assert out.is_absolute() and cache.is_absolute() and not list(out.iterdir())
    assert cache != out and ".git" in cache.parts
    version = env["VERUNA_RELEASE_VERSION"]
    if env["VERUNA_TARGET"] == "windows-x86_64":
        from pe import pe
        (out / "fyva.exe").write_bytes(pe("9.8.7" if mode == "windows-version" else version))
        if mode == "windows-extra":
            (out / "extra").touch()
        return
    assert env["VERUNA_TARGET"] == "macos-universal"
    with (cache / "versions").open("a") as log:
        print(version, file=log)
    app = out / "Fyva.app"
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    (contents / "Resources/test.txt").write_text("test data")
    (contents / "Info.plist").write_bytes(plistlib.dumps(dict(
        CFBundlePackageType="APPL", CFBundleIdentifier="local.fyva.Fyva",
        CFBundleShortVersionString=version, CFBundleVersion=version,
        CFBundleExecutable="Fyva", LSUIElement=True,
    )))
    result = "1.2.3" if mode == "app-version" else version
    code = ('#include <string.h>\n#include <stdio.h>\n'
            'int main(int argc, char **argv) {'
            'if (argc != 2 || strcmp(argv[1], "--version")) return 1;'
            'puts("' + result + '"); return 0;}')
    (cache / "main.c").write_text(code)
    run("clang", "-arch", "arm64", "-arch", "x86_64", cache / "main.c",
        "-o", contents / "MacOS/Fyva")
    run("codesign", "--force", "--sign", identity, "--timestamp=none", app)


def macos(app, installer, spec, archive, version):
    with tempfile.TemporaryDirectory() as work:
        root = Path(work) / "root"
        contents = root / app.name / "Contents"
        shutil.copytree(app, root / app.name)
        shutil.copy("/usr/bin/true", contents / "MacOS/UpdateMac")
        (contents / "Resources/sq.version").write_bytes(spec)
        (contents / "MacOS/sq.version").symlink_to("../Resources/sq.version")
        if mode != "broken-signature":
            signer = "-" if mode == "ad-hoc-downgrade" else identity
            run("codesign", "--force", "--sign", signer, "--timestamp=none", contents.parent)
        component = Path(work) / "1.pkg"
        run("pkgbuild", "--root", root, "--install-location", "/Applications",
            "--identifier", "local.fyva.Fyva", "--version", version, component)
        run("productbuild", "--package", component, installer)
        for file in contents.rglob("*"):
            name = "lib/app/" + file.relative_to(contents.parent).as_posix()
            if file.is_symlink():
                archive.writestr(name + ".__symlink", os.readlink(file))
            elif file.is_file():
                archive.write(file, name)


def pack():
    windows = args[0] == "[win]"
    assert args[:2] == ["[win]", "pack"] if windows else args[0] == "pack"
    options = args[2 if windows else 1:]
    for flag in ["--skip-updates", "--noPortable"]:
        options.remove(flag)
    assert len(set(options[::2])) * 2 == len(options)
    options = dict(zip(options[::2], options[1::2]))
    out = Path(options.pop("--outputDir"))
    source = Path(options.pop("--packDir"))
    assert out.is_absolute() and source.is_absolute() and not list(out.iterdir())
    assert out.parent == Path.cwd() and Path.cwd().name.startswith(".work-")
    version = options.pop("--packVersion")
    channel = "win-x64" if windows else "osx-universal"
    main = "fyva.exe" if windows else "Fyva"
    expected = {"--packId": "Fyva", "--channel": channel, "--mainExe": main, "--delta": "None"}
    icon = None
    if windows:
        expected["--runtime"] = "win-x64"
        snapshot = Path.cwd() / "source"
        if 'icon = "assets/app icon.ico"' in (snapshot / "release.toml").read_text():
            icon = snapshot / "assets/app icon.ico"
            assert Path(options.pop("--icon")) == icon
        assert source.parent == Path.cwd() and [f.name for f in source.iterdir()] == [main]
    else:
        expected.update({"--bundleId": "local.fyva.Fyva", "--packTitle": "Fyva", "--signAppIdentity": identity})
        assert source.name == "Fyva.app"
    assert options == expected, options
    os_name, rid = ("win", "win-x64") if windows else ("osx", "osx")
    entry = main if windows else "Contents/MacOS/" + main
    package = out / f"Fyva-{version}-{channel}-full.nupkg"
    installer = out / (f"Fyva-{channel}-Setup." + ("exe" if windows else "pkg"))
    spec = (f"<package><metadata><id>Fyva</id><version>{version}</version>"
            f"<channel>{channel}</channel><mainExe>{entry}</mainExe><os>{os_name}</os>"
            f"<rid>{rid}</rid>" + ("<machineArchitecture>x64</machineArchitecture>" if windows else "")
            + "</metadata></package>").encode()
    if windows and mode == "nuspec":
        spec = spec.replace(b"win-x64", b"win-arm64")
    with zipfile.ZipFile(package, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("Fyva.nuspec", spec)
        if windows:
            if icon and mode != "missing-icon":
                data = icon.read_bytes()
                archive.writestr("setup.ico", data if mode != "replace-icon" else data[:-1] + b"!")
            exe = (source / main).read_bytes()
            archive.writestr("lib/app/" + main, (exe[:-1] + b"!" if mode == "replace" else exe))
            archive.writestr("lib/app/sq.version", spec)
            archive.writestr("lib/app/Squirrel.exe", exe)
            archive.writestr("lib/app/Fyva_ExecutionStub.exe", exe)
            if mode == "traversal":
                archive.writestr("lib/app/../../outside", b"unexpected")
            if mode == "duplicate-name":
                archive.writestr("lib/app/" + main, exe)
            if mode == "duplicate-case":
                archive.writestr("lib/app/" + main.upper(), exe)
        else:
            macos(source, installer, spec, archive, version)
    data = package.read_bytes()
    if windows:
        marker = sha256(b"squirrel bundle").digest()
        setup = bytearray(exe + struct.pack("<QQ", len(exe) + 48, len(data)) + marker +
                          (data[:-1] if mode == "setup" else data))
        if mode in ("certificate", "bad-padding", "bad-range", "bad-table"):
            # Structural ContentInfo fixture only, no Authenticode trust claim.
            if mode == "bad-range":
                setup[-1] ^= 1
            setup.extend(bytes(-len(setup) % 8))
            cert = bytes.fromhex("300f06092a864886f70d010702a0023000")
            struct.pack_into("<II", setup, 0x98 + 144, len(setup), 31 if mode == "bad-table" else 32)
            setup.extend(struct.pack("<IHH", 32, 0x200, 2) + cert + bytes(7))
            if mode == "bad-padding":
                setup[-1] = 1
        if mode == "trailing":
            setup.extend(b"extra")
        installer.write_bytes(setup)
    full = dict(PackageId="Fyva", Version=version, Type="Full", FileName=package.name,
                Size=len(data), SHA256=sha256(data).hexdigest().upper())
    assets = [full]
    if windows:
        if mode == "missing":
            assets.clear()
        if mode in ["delta", "duplicate"]:
            assets.append(dict(full, Type="Delta" if mode == "delta" else "Full"))
        if mode == "extra":
            (out / "extra.nupkg").write_bytes(data)
        full.update({
            "case": dict(FileName=package.name.lower()),
            "path": dict(FileName="../" + package.name),
            "hash": dict(SHA256="0" * 64),
            "size": dict(Size=len(data) + 1),
            "version": dict(Version="0.0.1"),
            "id": dict(PackageId="Other"),
            "channel": dict(Channel="other"),
        }.get(mode, {}))
    (out / f"releases.{channel}.json").write_text(json.dumps(dict(Assets=assets)))
    (out / f"assets.{channel}.json").write_text("{}")
    (out / f"RELEASES-{channel}").write_text("service index")


if Path(__file__).name == "run.sh":
    stage()
elif args == ["--help", "--skip-updates"]:
    print("Velopack CLI " + ("1.2.160" if mode == "old" else "1.2.161") + ", test double")
else:
    pack()
