# Default to test plans. Production needs an explicit switch and a timestamped signature.
param(
    [Parameter(Mandatory)][string]$Plan,
    [Parameter(Mandatory)][string]$Output,
    [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$SignThumbprint,
    [switch]$Production,
    [string]$TimestampUrl
)
$ErrorActionPreference = 'Stop'
if ($env:RELEASES_TOKEN -or $env:FYVA_SIGNING_KEY -or $env:FYVA_KEY_PASSPHRASE) {
    throw 'Keep publishing and update-signing secrets off the Windows build host'
}
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($env:OS -ne 'Windows_NT' -or $arch -ne 'AMD64') {
    throw 'Windows x64 with MSVC is required'
}
$data = Get-Content -LiteralPath $Plan -Raw -Encoding UTF8 | ConvertFrom-Json
$version = $data.version
if ($Production) {
    if ($data.delivery -cne 'production' -or $data.test_only -or !$SignThumbprint -or
        $TimestampUrl -cnotmatch '^https://[^/@?#\s]+(/[^?#\s]*)?$' -or
        $data.config_sha256 -cnotmatch '^[0-9a-f]{64}$') {
        throw 'Production requires a production plan, pinned certificate and trusted HTTPS timestamp server'
    }
} elseif ($data.test_only -ne $true -or ($data.delivery -and $data.delivery -cne 'staging')) {
    throw 'Wrong delivery mode. Only an explicit -Production can build a production plan'
}
if ($data.source_commit -cnotmatch '\A(?:[0-9a-f]{40}|[0-9a-f]{64})\z' -or
    $data.platforms -cnotcontains 'windows-x86_64' -or $version -isnot [string] -or
    $version -cnotmatch '\A(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}\z' -or
    $data.files -cnotcontains "Fyva-$version-win-x64-full.nupkg") {
    throw 'Expected a Fyva plan with a Windows x64 release'
}
foreach ($number in $version.Split('.')) {
    if ([int]$number -gt 65535) { throw 'Version component exceeds 65535' }
}
function Assert-Source {
    $prefix = git rev-parse --show-prefix
    if ($LASTEXITCODE -ne 0 -or $prefix) { throw 'Run from the root of the Fyva repository' }
    $head = git rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -cne $data.source_commit) { throw 'Unexpected source commit' }
    $changes = git status --porcelain --untracked-files=all
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Expected a clean checkout' }
}
Assert-Source
if ($Production) {
    # Read the same Git blobs as the Mac, including line endings, even for assume-unchanged files.
    @'
from pathlib import Path
import hashlib, json, subprocess, sys, tomllib
def blob(name):
    p = Path(name)
    if p.is_symlink() or p.resolve() != Path.cwd() / p:
        sys.exit("Unexpected source link")
    data = subprocess.check_output(["git", "cat-file", "blob", "HEAD:" + name])
    if data != p.read_bytes():
        sys.exit("Checkout must match Git byte for byte. Set core.autocrlf=false before cloning")
    return data
plan = json.loads(Path(sys.argv[1]).read_bytes())
raw = blob("release.toml")
profile = tomllib.loads(raw.decode())
updates = blob("release/updates.toml")
identity = blob("release/identity.json")
origin = "https://app.releases.veruna.systems"
canonical = json.dumps(json.loads(identity), sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()
digest = hashlib.sha256(raw + canonical + b"\0veruna-pack:production:v1\0" + updates + b"\0" + identity).hexdigest()
n = profile["native"]
if (plan.get("test_only", False) is not False or plan["delivery"] != "production"
    or plan["config_sha256"] != digest or plan["origin"] != origin
    or sorted(plan["platforms"]) != ["macos-universal","windows-x86_64"]
    or tomllib.loads(updates.decode()) != {"origin":origin}
    or profile["profile"] != "native-desktop" or profile["app"] != "." or profile["slug"] != "fyva"
    or profile["signing"]["identity"] != "release/identity.json" or n["delivery"] != "production"
    or n["pack_id"] != "Fyva" or n["macos"]["bundle_id"] != "local.fyva.Fyva"
    or n["macos"]["channel"] != "osx-universal" or n["windows"]["channel"] != "win-x64"
    or n["windows"]["main_exe"] != "fyva.exe"):
    sys.exit("Plan does not match the production profile")
'@ | & python -I - $Plan
    if ($LASTEXITCODE) { throw 'Production profile mismatch' }
}
$root = (Get-Location).ProviderPath.TrimEnd('\')
$dest = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output).TrimEnd('\')
if (($dest + '\').StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase) -or
    (Test-Path -LiteralPath $dest)) {
    throw 'Choose a new directory outside the repository'
}
$parent = Get-Item -LiteralPath ([IO.Path]::GetDirectoryName($dest))
while ($parent) {
    if ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected link in output path' }
    $parent = $parent.Parent
}
$null = New-Item -ItemType Directory -Path $dest
$payload = [IO.Directory]::CreateDirectory((Join-Path $dest 'payload')).FullName
$saved = @{}
foreach ($name in 'VERUNA_RELEASE_VERSION','VERUNA_TARGET','VERUNA_OUTPUT_DIR','CARGO_TARGET_DIR',
                  'FYVA_SIGNING_KEY','FYVA_KEY_PASSPHRASE') {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
}
try {
    $env:FYVA_SIGNING_KEY = $null
    $env:FYVA_KEY_PASSPHRASE = $null
    $env:CARGO_TARGET_DIR = Join-Path $root 'target'
    $env:VERUNA_RELEASE_VERSION = $version
    $env:VERUNA_TARGET = 'windows-x86_64'
    $env:VERUNA_OUTPUT_DIR = $payload
    & .\start-windows.cmd --stage
    if ($LASTEXITCODE -ne 0) { throw "Windows stage failed ($LASTEXITCODE)" }
} finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
}
Assert-Source
$files = @(Get-ChildItem -LiteralPath $payload -Force)
if ($files.Count -ne 1 -or $files[0].Name -cne 'fyva.exe' -or $files[0].PSIsContainer -or
    ($files[0].Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected only payload\fyva.exe'
}
$exe = $files[0]
if ($SignThumbprint) {
    $stamp = @()
    if ($TimestampUrl) { $stamp = @('/tr', $TimestampUrl, '/td', 'SHA256') }
    & signtool.exe sign /fd SHA256 /sha1 $SignThumbprint @stamp $exe.FullName
    if ($LASTEXITCODE) { throw 'Signing failed' }
    & signtool.exe verify /pa /all $exe.FullName
    if ($LASTEXITCODE) { throw 'Authenticode verification failed' }
    $signature = Get-AuthenticodeSignature -LiteralPath $exe.FullName
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $SignThumbprint -or
        ($Production -and !$signature.TimeStamperCertificate)) { throw 'Unexpected signing identity or missing timestamp' }
    $exe.Refresh()
}
if ($Production -or $data.delivery -ceq 'staging') {
    & python tests/updates/native_startup.py $exe.FullName $version
    if ($LASTEXITCODE) { throw 'Version or Velopack event failed' }
}
Assert-Source
$stage = [ordered]@{
    source_commit = $data.source_commit
    version = $version
    target = 'windows-x86_64'
    file_name = $exe.Name
    size_bytes = $exe.Length
    sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe.FullName).Hash.ToLowerInvariant()
}
if ($data.config_sha256) {
    $stage['delivery'] = $data.delivery
    $stage['config_sha256'] = $data.config_sha256
}
[IO.File]::WriteAllText((Join-Path $dest 'stage.json'), ($stage | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
Write-Output $dest
