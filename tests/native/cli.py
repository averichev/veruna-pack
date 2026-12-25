"""Exercise the CLI and local Git transaction with a mock or opt-in real vpk."""
import base64
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import socket
import struct
import subprocess
import sys
import uuid

from pe import pe


cli, work, public, packer = sys.argv[1:]
work = Path(work).resolve()
here = Path(__file__).resolve().parent
repo = work / "test repository"
tools = work / "test tools"
stage = work / "windows stage"
exe = stage / "payload/fyva.exe"
key = work / "test.pem"
password = uuid.uuid4().hex
token = uuid.uuid4().hex
private = key.read_text().splitlines()[1]
git_bin = shutil.which("git")
env = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG") if k in os.environ}
if identity := os.environ.get("VERUNA_TEST_MACOS_IDENTITY"):
    assert len(identity) == 40 and all(c in "0123456789abcdefABCDEF" for c in identity)
    env["TEST_APP_IDENTITY"] = identity.lower()
env.update(RELEASES_TOKEN=token, PATH=str(tools) + os.pathsep + env["PATH"], GIT_CONFIG_GLOBAL="/dev/null",
           GIT_CONFIG_NOSYSTEM="1", VPK_CHANNEL="wrong", VPK_SKIP_VELOPACK_APP_CHECK="true",
           CARGO_BUILD_TARGET="invalid")
repo.mkdir()
tools.mkdir()
exe.parent.mkdir(parents=True)


def check_live_executable():
    # Test the installation probe without starting Fyva or inspecting another user's processes.
    probe = runpy.run_path(str(here.parents[1] / "scripts/fyva-installed.py"))
    binary = work / "running binary"
    shutil.copy("/bin/sleep", binary)
    with subprocess.Popen([binary, "15"]) as child:
        try:
            assert probe["mapped_executable"](child.pid, binary)
            binary.rename(work / "old binary")
            shutil.copy("/bin/sleep", binary)
            assert not probe["mapped_executable"](child.pid, binary)
            assert child.poll() is None
        finally:
            child.terminate()


if packer == "mock":
    check_live_executable()


def git(*args):
    return subprocess.check_output([git_bin, *args], cwd=repo, env=env, text=True).strip()


def commit(message):
    git("add", "Cargo.toml", "release.toml", "identity.json", "run.sh")
    git("commit", "-qm", message)


def vp(*args, failure=None, mode=""):
    result = subprocess.run([cli, *args], env=dict(env, TEST_FAILURE=mode),
                            cwd=repo, text=True, capture_output=True, timeout=90)
    logs = result.stdout + result.stderr
    assert password not in logs and private not in logs and token not in logs
    assert result.returncode == (0 if failure is None else 1), (args, mode, logs)
    if failure is not None:
        assert failure in logs, (args, mode, logs)
    return result.stdout


def plan(os_name="all"):
    return json.loads(vp("plan", "--platform", os_name, "--json"))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def prepare(p, data=None, **changes):
    if data is None:
        data = pe(p["version"])
    exe.write_bytes(data)
    meta = dict(source_commit=p["source_commit"], version=p["version"], target="windows-x86_64",
                file_name=exe.name, size_bytes=len(data), sha256=digest(data))
    meta.update(changes)
    (stage / "stage.json").write_text(json.dumps(meta))


def build(platform="all", **kwargs):
    args = [] if platform == "macos" else ["--windows-stage", stage]
    vp("build", "--platform", platform, *args, **kwargs)


def check(p):
    directory = repo / p["release_dir"]
    vp("verify", directory, "--platform", "all" if len(p["platforms"]) == 2 else p["platforms"][0].split("-")[0])
    assert sorted(f.name for f in directory.iterdir()) == p["files"]
    manifest = json.loads((directory / "release.json").read_bytes())
    assert manifest["test_only"] and manifest["source_commit"] == git("rev-parse", "HEAD")
    for item in manifest["artifacts"]:
        assert "signature" not in item and item["roles"] in [["archive"], ["installer"]]
        target = "darwin-universal" if item["os"] == "macos" else "windows-x86_64"
        assert item["update_targets"] == [target]
        if item["name"].endswith("-update.json"):
            envelope = json.loads((directory / item["name"]).read_bytes())
            assert list(envelope) == ["jws"]
            data = json.loads(base64.urlsafe_b64decode(envelope["jws"].split(".")[1] + "=="))
            assert data["target"] == target and data["version"] == p["version"]
            for field in ("installer", "package"):
                info = data[field]
                content = (directory / info["file_name"]).read_bytes()
                assert len(content) == info["size_bytes"] and digest(content) == info["sha256"]
    return {f.name: f.read_bytes() for f in directory.iterdir()}


def tamper(directory, original, changes):
    # Recompute both unsigned records, leaving only the publisher's signature to catch this.
    manifest = json.loads(original["release.json"])
    for item in manifest["artifacts"]:
        if item["name"] in changes:
            content = changes[item["name"]]
            (directory / item["name"]).write_bytes(content)
            item.update(sha256=digest(content), size_bytes=len(content))
    (directory / "release.json").write_text(json.dumps(manifest))
    (directory / "SHA256SUMS").write_text("".join(
        f"{digest((directory / name).read_bytes())}  {name}\n"
        for name in sorted(original) if name != "SHA256SUMS"))
    vp("verify", directory, failure="JWS")
    vp("publish", directory, "--staging", failure="JWS")
    for name in [*changes, "release.json", "SHA256SUMS"]:
        (directory / name).write_bytes(original[name])


git("init", "-q", "-b", "main")
git("config", "user.name", "Local Test")
git("config", "user.email", "test@example.invalid")
config = (here.parents[1] / "examples/fyva.release.toml").read_text()
config = config.replace("release/identity.json", "identity.json")
config = config.replace("FYVA_SIGNING_KEY", "TEST_KEY").replace("FYVA_KEY_PASSPHRASE", "TEST_PASSWORD")
# The first release supplies its own ICO. Later releases omit the option.
icon = repo / "assets/app icon.ico"
icon.parent.mkdir()
bitmap = struct.pack("<IiiHHIIiiII", 40, 16, 32, 1, 32, 0, 0, 0, 0, 0, 0) + b"\x10\x20\x80\xff" * 256 + bytes(64)
icon.write_bytes(struct.pack("<HHHBBBBHHII", 0, 1, 1, 16, 16, 0, 0, 1, 32, len(bitmap), 22) + bitmap)
git("add", "assets/app icon.ico")
(repo / "release.toml").write_text(config.replace("[native.windows]", '[native.windows]\nicon = "assets/app icon.ico"'))
(repo / "Cargo.toml").write_text("[package]\nname='test'\nversion='0.2.0'\n")
(repo / "identity.json").write_text(json.dumps(dict(product_id=str(uuid.uuid4()),
    updates=dict(public_key=dict(kty="OKP", crv="Ed25519", x=public)))))
shutil.copy(here / "tools.py", repo / "run.sh")
(repo / "run.sh").chmod(0o755)
commit("fix: first release")
p = plan()
assert p["source_commit"] == git("rev-parse", "HEAD") and p["test_only"]
assert p["platforms"] == ["macos-universal", "windows-x86_64"]
assert p["version"] == "0.2.1" and p["release_dir"] == "releases/0.2.1"
assert p["files"] == sorted(["release.json", "CHANGELOG.md", "SHA256SUMS",
    "Fyva-0.2.1-osx-universal-full.nupkg", "Fyva-osx-universal-Setup.pkg",
    "Fyva-0.2.1-win-x64-full.nupkg", "Fyva-win-x64-Setup.exe",
    "fyva-0.2.1-macos-universal-update.json", "fyva-0.2.1-windows-x86_64-update.json"])
assert not git("status", "--porcelain") and not git("tag") and not (repo / "releases").exists()
assert len(plan("windows")["files"]) == len(plan("macos")["files"]) == 6

(tools / "git").write_text("""#!/bin/sh
test -z "$TEST_KEY$TEST_PASSWORD$VPK_CHANNEL$RELEASES_TOKEN" || exit 89
exec /usr/bin/git "$@"
""")
(tools / "git").chmod(0o755)
env.update(TEST_KEY=key.read_text(), TEST_PASSWORD=password)
if packer == "real":
    env.update({k: v for k, v in os.environ.items() if k.startswith("DOTNET_")})
    prepare(p)
    build()
    check(p)
    sys.exit(0)

vp("build", "--platform", "all", failure="--windows-stage")
for field, value in [("source_commit", "f" * 40), ("version", "1.0.0"), ("target", "windows-arm64"),
                     ("file_name", "FYVA.EXE"), ("size_bytes", 1), ("sha256", "0" * 64),
                     ("config_sha256", "a" * 64), ("delivery", "production")]:
    prepare(p, **{field: value})
    build(failure="stage.json" if field != "size_bytes" else "размер")
prepare(p)
extra = exe.parent / "extra"
extra.touch()
build(failure="состав")
extra.unlink()
exe.rename(work / "link-target")
exe.symlink_to(work / "link-target")
build(failure="файл")
exe.unlink()
prepare(p, b"broken")
build(failure="Повреждённый PE")
for offset in (0x84, 0x98 + 68):
    data = bytearray(pe(p["version"]))
    struct.pack_into("<H", data, offset, 3)
    prepare(p, data)
    build(failure="PE x64 GUI")
valid = pe(p["version"])
fixed = valid.index(bytes.fromhex("bd04effe"))
for offset in (fixed + 8, fixed + 12, fixed + 16, fixed + 20,
               valid.index("0.2.1".encode("utf-16le")), valid.rindex("0.2.1".encode("utf-16le"))):
    data = bytearray(valid)
    data[offset] ^= 1
    prepare(p, data)
    build(failure="VERSIONINFO")
assert not (repo / ".git/veruna-pack-cache/native-desktop/versions").exists()
prepare(p)
original_path = env["PATH"]
env["PATH"] = "/bin:/usr/bin"
build("windows", failure="dotnet tool install")
env["PATH"] = original_path
shutil.copy(here / "tools.py", tools / "vpk")
(tools / "vpk").chmod(0o755)
for mode, error in [
    ("old", "dotnet tool install"), ("missing", "один Full"), ("duplicate", "один Full"),
    ("delta", "один Full"), ("extra", "Лишний файл"), ("hash", "SHA-256"), ("size", "SHA-256"),
    ("path", "индексе"), ("case", "индексе"), ("id", "индексе"), ("channel", "индексе"),
    ("version", "индексе"), ("replace", "vpk изменил"), ("nuspec", "nuspec"),
    ("missing-icon", "setup.ico"), ("replace-icon", "vpk изменил setup.ico"),
    ("traversal", "путь ZIP"), ("setup", "Windows Setup"),
    ("trailing", "Windows Setup"), ("bad-padding", "WIN_CERTIFICATE"),
    ("bad-range", "Windows Setup"), ("bad-table", "Windows Setup"),
    ("duplicate-name", "Повтор имён"), ("duplicate-case", "путь ZIP"),
]:
    build("windows", failure=error, mode=mode)
build("macos", failure="не подтвердило", mode="app-version")
build("macos", failure="подписи", mode="broken-signature")
if "TEST_APP_IDENTITY" in env:
    build("macos", failure="vpk изменил сертификат", mode="ad-hoc-downgrade")
build(failure="один Full", mode="delta")
assert not git("tag") and not list((repo / "releases").glob("0.*"))
build()
first = check(p)
directory = repo / p["release_dir"]
preview = json.loads(vp("publish", directory, "--dry-run", "--json"))
assert preview["origin"] is None and not preview["can_publish"] and preview["reason"]
assert preview == json.loads(vp("--config", "release.toml", "publish", directory, "--json"))
vp("publish", directory, "--staging", failure="Локальная сборка")
for field, value in [("delivery", "staging"), ("origin", "https://stage.internal"), ("test_only", False)]:
    (directory / "release.json").write_text(json.dumps({**json.loads(first["release.json"]), field: value}))
    vp("publish", directory, "--staging", failure=field)
(directory / "release.json").write_bytes(first["release.json"])
for name in ("Fyva-0.2.1-win-x64-full.nupkg", "Fyva-osx-universal-Setup.pkg"):
    tamper(directory, first, {name: first[name] + b"!"})
a, b = [name for name in first if name.endswith("-update.json")]
tamper(directory, first, {a: first[b], b: first[a]})
assert check(p) == first

(repo / "Cargo.toml").write_text((repo / "Cargo.toml").read_text() + "# patch\n")
listener = socket.socket()
listener.bind(("127.0.0.1", 0))
listener.listen()
origin = "https://127.0.0.1:" + str(listener.getsockname()[1])
env["VERUNA_STAGING_ORIGIN"] = origin + "/"
(repo / "release.toml").write_text(config.replace("[native]", "[native]\ndelivery='staging'"))
updates = repo / "release/updates.toml"
updates.parent.mkdir()
updates.write_text(f"origin='{origin}'\n")
git("add", "release/updates.toml")
commit("fix: second release")
second = plan()
assert second["delivery"] == "staging" and second["test_only"] and second["origin"] == origin
vp("publish", directory, "--staging", failure="Лишний файл")
assert second["version"] == "0.2.2" and second["previous_tag"] == "v0.2.1"
shutil.rmtree(stage)
mac = plan("macos")
build("macos")
check(mac)
vp("publish", repo / mac["release_dir"], "--staging", failure="Отсутствуют файлы")
exe.parent.mkdir(parents=True)
prepare(second, delivery=second["delivery"], config_sha256=second["config_sha256"])
build(mode="certificate")
saved = check(second)
directory2 = repo / second["release_dir"]
manifest = json.loads(saved["release.json"])
assert manifest["delivery"] == "staging" and manifest["origin"] == origin
record = runpy.run_path(str(here.parents[1] / "scripts/fyva-installed.py"))["staging_record"]
win_package = directory2 / "Fyva-0.2.2-win-x64-full.nupkg"
assert record(win_package, "0.2.2", "win32")["source_commit"] == second["source_commit"]
try:
    record(win_package, "0.2.2", "darwin")
    raise AssertionError("Wrong platform accepted")
except ValueError:
    pass
preview = json.loads(vp("publish", directory2, "--json"))
assert preview["can_publish"] and preview["origin"] == origin
assert preview["digest"] == digest(saved["SHA256SUMS"]) and preview["signatures"]["jws"]
assert preview["config_sha256"] == manifest["config_sha256"] == second["config_sha256"]
send = ["--production", "--confirm-version", second["version"], "--confirm-sha256", preview["digest"]]
vp("publish", directory2, *send, failure="delivery=production")
env["VERUNA_PRODUCTION_CONFIG"] = str(work / "absent.toml")
vp("publish", directory2, "--staging", failure="Отделите окружение")
del env["VERUNA_PRODUCTION_CONFIG"]
setup = directory2 / "Fyva-win-x64-Setup.exe"
setup.write_bytes(saved[setup.name] + b"bad")
vp("publish", directory2, *send, failure=setup.name)
setup.write_bytes(saved[setup.name])
assert preview["release"]["notes"] == saved["CHANGELOG.md"].decode()
assert [p["name"] for p in preview["parts"]] == [
    "mac_installer", "mac_package", "mac_update", "win_installer", "win_package", "win_update"]
for part, item, source in zip(preview["parts"], preview["release"]["artifacts"], manifest["artifacts"], strict=True):
    assert part["filename"] == source["name"]
    assert item == dict(file=part["name"], distribution_role=source["roles"][0],
                        file_type=source["name"].rsplit(".", 1)[1], target=source["update_targets"][0],
                        sha256=source["sha256"], size_bytes=source["size_bytes"])
tamper(directory2, saved, {"fyva-0.2.2-windows-x86_64-update.json": first[b]})
for field, value in [("origin", "https://other.invalid"), ("source_commit", p["source_commit"]), ("delivery", None)]:
    (directory2 / "release.json").write_text(json.dumps({**manifest, field: value}))
    vp("publish", directory2, "--staging", failure=field)
(directory2 / "release.json").write_bytes(saved["release.json"])
updates.write_text("origin='https://other.invalid'\n")
vp("publish", directory2, "--staging", failure="снимка Git")
updates.write_text(f"origin='{origin}'\n")
env["VERUNA_STAGING_ORIGIN"] = "https://other.invalid"
vp("publish", directory2, "--staging", failure="не совпадает")
env["VERUNA_STAGING_ORIGIN"] = origin
versions = (repo / ".git/veruna-pack-cache/native-desktop/versions").read_text().splitlines()
assert versions[-3:] == ["0.2.1", "0.2.2", "0.2.2"]
assert {f.name: f.read_bytes() for f in directory.iterdir()} == first

# Recovery after the directory move, before the tag. No key, input, or vpk remains.
test_key = env.pop("TEST_KEY")
del env["TEST_PASSWORD"]
del env["RELEASES_TOKEN"]
key.unlink()
assert json.loads(vp("publish", directory2, "--dry-run", "--json")) == preview
vp("publish", directory2, "--staging", failure="RELEASES_TOKEN")
listener.settimeout(0.1)
try:
    listener.accept()
    raise AssertionError("Unexpected network access")
except TimeoutError:
    listener.close()
shutil.rmtree(stage)
shutil.rmtree(tools)
env["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"
git("tag", "-d", "v0.2.2")
vp("build", "--platform", "all")
assert git("rev-parse", "v0.2.2^{}") == second["source_commit"]
vp("build", "--platform", "all")
assert check(second) == saved
for file in (repo / "releases").rglob("*"):
    if file.is_file():
        blob = file.read_bytes()
        assert all(secret.encode() not in blob for secret in (password, private, token)), file

# Production profile with test keys. No issuer, token, or network.
del env["VERUNA_STAGING_ORIGIN"]
raw = (here.parents[1] / "examples/fyva.release.toml").read_text()
(repo / "release.toml").write_text(raw.replace("[native]", "[native]\ndelivery='production'"))
updates.write_text('origin = "https://app.releases.veruna.systems"\n')
shutil.copy(repo / "identity.json", repo / "release/identity.json")
shutil.copy(here / "pe.py", repo / "pe.py")
git("add", "release", "pe.py")
commit("fix: production profile test")
prod = plan()
assert prod["delivery"] == "production" and not prod.get("test_only")
assert prod["config_sha256"] != second["config_sha256"]
script = (here.parents[1] / "examples/fyva-windows-stage.ps1").read_text()
preflight = script.split("@'\n", 1)[1].split("\n'@", 1)[0]
for modifications in [{}, {"config_sha256": second["config_sha256"]}, {"delivery": "staging"},
                      {"origin": origin}, {"test_only": True}]:
    path = work / "prod plan.json"
    path.write_text(json.dumps({**prod, **modifications}))
    proc = subprocess.run([sys.executable, "-I", "-", path], cwd=repo, input=preflight,
                          capture_output=True, text=True, timeout=10)
    assert proc.returncode == int(bool(modifications)), proc.stderr

# Neither single-platform build may become the two-OS release or reserve its tag.
mac = plan("macos")
win = plan("windows")
assert win["release_dir"] == f"releases/{prod['version']}-windows-x86_64"
assert "Production для Windows" in vp("plan", "--platform", "windows")
for single in (mac, win):
    assert single["publication_blocked"] and single["delivery"] == "production" and single["tag"] is None
    assert single["origin"] == prod["origin"] and single["source_commit"] == prod["source_commit"]
    assert len(single["files"]) == 6 and len(prod["files"]) == 9
env.update(PATH=original_path, FYVA_SIGNING_KEY=test_key, FYVA_KEY_PASSPHRASE=password)
tools.mkdir()
shutil.copy(here / "tools.py", tools / "vpk")
(tools / "vpk").chmod(0o755)
build(failure="VERUNA_PRODUCTION_CONFIG")
env["VERUNA_WINDOWS_SIGNER"] = "/missing"
vp("build", "--platform", "all", failure="VERUNA_PRODUCTION_CONFIG")
vp("build", "--platform", "windows", failure="VERUNA_PRODUCTION_CONFIG")
del env["VERUNA_WINDOWS_SIGNER"]
env["VERUNA_MACOS_NOTARY_PROFILE"] = "requested"
vp("build", "--platform", "all", failure="VERUNA_PRODUCTION_CONFIG")
build("macos", failure="VERUNA_PRODUCTION_CONFIG")
del env["VERUNA_MACOS_NOTARY_PROFILE"]
env["VERUNA_PRODUCTION_CONFIG"] = str(work / "missing.toml")
vp("build", "--platform", "all", failure="missing.toml")
build("macos", failure="missing.toml")
vp("build", "--platform", "windows", failure="missing.toml")
del env["VERUNA_PRODUCTION_CONFIG"]
exe.parent.mkdir(parents=True)
prepare(win, config_sha256="0" * 64, delivery="production")
build("windows", failure="stage.json")
prepare(win, config_sha256=win["config_sha256"], delivery="production")
build("windows", failure="Windows Setup", mode="setup")
shutil.rmtree(stage)
vp("build", "--platform", "windows", failure="VERSIONINFO", mode="windows-version")
vp("build", "--platform", "windows", failure="состав", mode="windows-extra")
# Local "all" completes both targets from the same commit, with a resumable first output.
vp("build", "--platform", "all", failure="VERSIONINFO", mode="windows-version")
assert not (repo / win["release_dir"]).exists()
vp("publish", "--together", "--dry-run", failure="Проверьте сборку")
mac_sums = (repo / mac["release_dir"] / "SHA256SUMS").read_bytes()
vp("build", "--platform", "all", mode="app-version")
assert (repo / mac["release_dir"] / "SHA256SUMS").read_bytes() == mac_sums
assert not (repo / prod["release_dir"]).exists()
del env["FYVA_SIGNING_KEY"], env["FYVA_KEY_PASSPHRASE"]
shutil.rmtree(tools)
vp("build")
for platform, single in [("windows", win), ("macos", mac)]:
    component = repo / single["release_dir"]
    assert sorted(f.name for f in component.iterdir()) == single["files"]
    metadata = (component / "release.json").read_bytes()
    meta = json.loads(metadata)
    assert meta["delivery"] == "production" and meta["publication_blocked"] and meta["tag"] is None
    assert len(meta["artifacts"]) == 3 and not meta.get("test_only")
    vp("verify", component)
    vp("build", "--platform", platform)
    assert prod == plan() and prod["tag"] not in git("tag").splitlines()
    preview = json.loads(vp("publish", component, "--dry-run", "--json"))
    assert preview["requires_wizard"] and preview["can_publish"]
    assert preview["version"] == single["version"] and preview["platforms"] == single["platforms"]
    assert len(preview["parts"]) == len(preview["release"]["artifacts"]) == 3
    assert {a["distribution_role"] for a in preview["release"]["artifacts"]} == {"archive", "installer"}
    assert {part["filename"] for part in preview["parts"]} == {a["name"] for a in meta["artifacts"]}
    vp("publish", component, "--wizard", failure="требует терминал")
    vp("publish", component, "--manifest-url", "https://other.invalid/fyva/manifest.json",
       failure="закреплён")
    vp("publish", component, "--production", "--confirm-version", prod["version"], "--confirm-sha256",
       digest((component / "SHA256SUMS").read_bytes()), failure="Отдельную сборку")
    meta["publication_blocked"] = False
    (component / "release.json").write_text(json.dumps(meta))
    vp("verify", component, failure="publication_blocked")
    vp("publish", "--together", "--dry-run", failure="publication_blocked")
    (component / "release.json").write_bytes(metadata)

pair = json.loads(vp("publish", "--together", "--dry-run", "--json"))
assert pair["requires_wizard"] and pair["can_publish"]
assert pair["platforms"] == prod["platforms"] and pair["version"] == prod["version"]
assert pair["source_commit"] == prod["source_commit"]
assert len(pair["parts"]) == len(pair["release"]["artifacts"]) == 6
assert {part["filename"] for part in pair["parts"]} == {
    item["name"] for p in (mac, win)
    for item in json.loads((repo / p["release_dir"] / "release.json").read_bytes())["artifacts"]}
assert not (repo / prod["release_dir"]).exists()
vp("publish", "--together", "--wizard", failure="требует терминал")
vp("publish", "--together", "--dry-run", "--platform", "windows", failure="Нужны обе платформы")

inventory = json.loads(vp("publish", "--dry-run", "--json"))
assert inventory["manifest_url"] == prod["origin"] + "/fyva/manifest.json"
assert {c["directory"] for c in inventory["local"] if not c["reason"]} == {mac["release_dir"], win["release_dir"]}
assert len([c for c in json.loads(vp("publish", "--platform", "windows", "--json"))["local"]
            if not c["reason"]]) == 1
vp("publish", failure="требует терминал")

# Another fix advances the common version even before the full release is tagged.
git("commit", "--allow-empty", "-qm", "fix: incremental build")
next_mac = plan("macos")
assert next_mac["version"] == plan()["version"] == "0.2.4"
assert next_mac["previous_build"] == dict(version=mac["version"], source_commit=mac["source_commit"])
assert "production profile test" not in next_mac["changelog"]
assert "incremental build" in next_mac["changelog"]
env.update(FYVA_SIGNING_KEY=test_key, FYVA_KEY_PASSPHRASE=password)
tools.mkdir()
shutil.copy(here / "tools.py", tools / "vpk")
(tools / "vpk").chmod(0o755)
script = repo / "run.sh"
script.write_text("#!/bin/sh\nexit 98\n")
git("add", "run.sh")
scratch_file = repo / "untracked.txt"
scratch_file.write_text("work in progress")
# A distributable release still requires a clean checkout.
vp("build", "--platform", "all", "--windows-stage", stage, failure="Закоммитьте")
vp("build", "--from-head", "--platform", "all", "--windows-stage", stage, failure="только для локальных")
next_win = plan("windows")
assert next_win["version"] == next_mac["version"]
vp("build", "--platform", "macos")
assert plan("windows") == next_win
vp("publish", "--together", "--dry-run", failure="Проверьте сборку")
vp("verify", repo / next_mac["release_dir"])
vp("build")
vp("verify", repo / next_win["release_dir"])
assert plan("macos") == next_mac and "v0.2.4" not in git("tag").splitlines()
assert "exit 98" in script.read_text() and "exit 98" in git("show", ":run.sh")
assert scratch_file.read_text() == "work in progress"
del env["FYVA_SIGNING_KEY"], env["FYVA_KEY_PASSPHRASE"]
shutil.rmtree(tools)
vp("build", "--platform", "windows")
vp("build", "--from-head", "--platform", "macos")
vp("build", "--platform", "all")
# Windows can also start a release on its own. The missing Mac build
# reuses its number and change range even after a Mac-only release.
env.update(FYVA_SIGNING_KEY=test_key, FYVA_KEY_PASSPHRASE=password)
tools.mkdir()
shutil.copy(here / "tools.py", tools / "vpk")
(tools / "vpk").chmod(0o755)
git("restore", "--source=HEAD", "--staged", "--worktree", "run.sh")
git("commit", "--allow-empty", "-qm", "feat: mac first")
vp("build", "--platform", "macos")
git("commit", "--allow-empty", "-qm", "fix: windows first")
vp("build", "--platform", "windows")
for platform in ("macos", "windows", "all"):
    assert plan(platform)["version"] == "0.3.1"
vp("build", "--platform", "all")
pair = json.loads(vp("publish", "--together", "--dry-run", "--json"))
assert pair["version"] == "0.3.1" and "windows first" in pair["release"]["notes"]
assert "mac first" not in pair["release"]["notes"]
