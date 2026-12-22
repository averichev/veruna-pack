# Verify the files returned by the builder before installation in a clean Windows x64 VM.
param([Parameter(Mandatory)][string]$Directory,
      [Parameter(Mandatory)][ValidateSet('0.2.0','0.2.1')][string]$Version,
      [Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference = 'Stop'
if ($env:RELEASES_TOKEN) { throw 'Use an environment without RELEASES_TOKEN' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$work = Join-Path $env:TEMP ('fyva-trust-' + [Guid]::NewGuid())
$null = New-Item -ItemType Directory -Path $work
$failed = @()
try {
    $package = Join-Path $Directory "Fyva-$Version-win-x64-full.nupkg"
    $archive = [IO.Compression.ZipFile]::OpenRead($package)
    try {
        foreach ($name in 'fyva.exe','Squirrel.exe') {
            $entry = $archive.GetEntry("lib/app/$name")
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $work $name))
        }
    } finally { $archive.Dispose() }
    $stageInfo = Get-Content -Raw -LiteralPath (Join-Path $Stage 'stage.json') | ConvertFrom-Json
    $file = Get-Item -LiteralPath (Join-Path $work 'fyva.exe')
    if ($stageInfo.version -cne $Version -or $stageInfo.size_bytes -ne $file.Length -or
        $stageInfo.sha256 -ne (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash) {
        throw 'Signed application differs from stage.json'
    }
    foreach ($path in $file.FullName, (Join-Path $work 'Squirrel.exe'), (Join-Path $Directory 'Fyva-win-x64-Setup.exe')) {
        & signtool.exe verify /pa /all /v $path
        if ($LASTEXITCODE) { $failed += [IO.Path]::GetFileName($path) }
    }
    if ($failed) { throw "Authenticode failed: $failed" }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
