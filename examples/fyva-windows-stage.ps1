# Test only. Run at the root of the clean Windows x64 checkout from fyva.bundle.
param(
    [Parameter(Mandatory)][string]$Plan,
    [Parameter(Mandatory)][string]$Output,
    [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$SignThumbprint
)
$ErrorActionPreference = 'Stop'
if ($env:RELEASES_TOKEN) { throw 'Use an environment without RELEASES_TOKEN' }
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
if ($env:OS -ne 'Windows_NT' -or $arch -ne 'AMD64') {
    throw 'Windows x64 with MSVC is required'
}
$data = Get-Content -LiteralPath $Plan -Raw -Encoding UTF8 | ConvertFrom-Json
$version = $data.version
if ($data.test_only -ne $true -or $data.source_commit -cnotmatch '\A(?:[0-9a-f]{40}|[0-9a-f]{64})\z' -or
    $data.platforms -cnotcontains 'windows-x86_64' -or $version -isnot [string] -or
    $version -cnotmatch '\A(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}\z' -or
    $data.files -cnotcontains "Fyva-$version-win-x64-full.nupkg") {
    throw 'Expected a Fyva test plan with a Windows x64 release'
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
    & signtool.exe sign /fd SHA256 /sha1 $SignThumbprint $exe.FullName
    if ($LASTEXITCODE) { throw 'Signing failed' }
    & signtool.exe verify /pa /all $exe.FullName
    if ($LASTEXITCODE) { throw 'Authenticode verification failed' }
    $exe.Refresh()
}
if ($data.delivery -ceq 'staging') {
    & python tests/updates/native_startup.py $exe.FullName $version
    if ($LASTEXITCODE) { throw 'Version or Velopack event failed' }
}
$stage = [ordered]@{
    source_commit = $data.source_commit
    version = $version
    target = 'windows-x86_64'
    file_name = $exe.Name
    size_bytes = $exe.Length
    sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe.FullName).Hash.ToLowerInvariant()
}
[IO.File]::WriteAllText((Join-Path $dest 'stage.json'), ($stage | ConvertTo-Json), [Text.UTF8Encoding]::new($false))
Write-Output $dest
