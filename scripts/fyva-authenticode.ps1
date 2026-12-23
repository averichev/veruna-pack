# Run on a trusted Windows x64 host with SignTool. Never run an installer here.
param([Parameter(Mandatory)][string]$Directory,
      [Parameter(Mandatory)][ValidatePattern('^\d{1,5}\.\d{1,5}\.\d{1,5}$')][string]$Version,
      [Parameter(Mandatory)][string]$Stage,
      [switch]$Production,
      [string]$Plan,
      [ValidatePattern('^[0-9a-fA-F]{40}$')][string]$Thumbprint,
      [string]$Reports)
$ErrorActionPreference = 'Stop'
if ($env:RELEASES_TOKEN -or $env:FYVA_SIGNING_KEY -or $env:FYVA_KEY_PASSPHRASE) {
    throw 'Do not transfer publishing or update-signing secrets'
}
function Get-FyvaFileDigest([string]$Path) {
    $item = Get-Item -LiteralPath $Path
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Expected a regular file'
    }
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}
$stageInfo = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $Stage 'stage.json') | ConvertFrom-Json
$setup = Join-Path $Directory 'Fyva-win-x64-Setup.exe'
$package = Join-Path $Directory "Fyva-$Version-win-x64-full.nupkg"
if ($Production) {
    if (!$Plan -or !$Thumbprint -or !$Reports) { throw 'Required: -Plan -Thumbprint -Reports' }
    $data = Get-Content -Raw -Encoding UTF8 -LiteralPath $Plan | ConvertFrom-Json
    $manifest = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $Directory 'release.json') | ConvertFrom-Json
    foreach ($record in $stageInfo, $manifest, $data) {
        if ($record.test_only -or $record.delivery -cne 'production' -or
            $record.source_commit -cne $data.source_commit -or $record.version -cne $Version -or
            $record.config_sha256 -cne $data.config_sha256) { throw 'Wrong production plan or stage' }
    }
    if ($manifest.origin -cne 'https://app.releases.veruna.systems' -or $data.origin -cne $manifest.origin -or
        $data.config_sha256 -cnotmatch '^[0-9a-f]{64}$' -or $stageInfo.file_name -cne 'fyva.exe' -or
        $stageInfo.target -cne 'windows-x86_64') { throw 'Wrong origin, profile or target' }
    $sums = Join-Path $Directory 'SHA256SUMS'
    $digest = Get-FyvaFileDigest $sums
    $lines = Get-Content -LiteralPath $sums -Encoding UTF8
    foreach ($path in $package, $setup, (Join-Path $Directory 'release.json')) {
        $hash = Get-FyvaFileDigest $path
        if ($lines -cnotcontains ($hash + '  ' + [IO.Path]::GetFileName($path))) { throw 'Wrong SHA256SUMS' }
    }
    $dest = (Get-Item -LiteralPath $Reports).FullName.TrimEnd('\')
    $root = (Get-Item -LiteralPath $Directory).FullName.TrimEnd('\')
    if (($dest + '\').StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Store reports outside the release'
    }
} elseif ($stageInfo.delivery -ceq 'production') { throw 'Use -Production' }

Add-Type -AssemblyName System.IO.Compression.FileSystem
$work = Join-Path $env:TEMP ('fyva-trust-' + [Guid]::NewGuid())
$null = New-Item -ItemType Directory -Path $work
$hashes = [ordered]@{}
try {
    $archive = [IO.Compression.ZipFile]::OpenRead($package)
    try {
        foreach ($name in 'fyva.exe','Squirrel.exe','Fyva_ExecutionStub.exe') {
            $entry = $archive.GetEntry("lib/app/$name")
            if (!$entry -or $entry.Length -gt 256MB) { throw "Invalid entry $name" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $work $name))
        }
    } finally { $archive.Dispose() }
    $file = Get-Item -LiteralPath (Join-Path $work 'fyva.exe')
    if ($stageInfo.version -cne $Version -or $stageInfo.size_bytes -ne $file.Length -or
        $stageInfo.sha256 -cne (Get-FyvaFileDigest $file.FullName)) { throw 'EXE differs from stage.json' }
    foreach ($path in $file.FullName, (Join-Path $work 'Squirrel.exe'), (Join-Path $work 'Fyva_ExecutionStub.exe'), $setup) {
        $hash = Get-FyvaFileDigest $path
        & signtool.exe verify /pa /all /v /tw $path
        if ($LASTEXITCODE) { throw 'Invalid Authenticode signature or timestamp' }
        $sig = Get-AuthenticodeSignature -LiteralPath $path
        if ($sig.Status -ne 'Valid' -or !$sig.TimeStamperCertificate -or
            ($Thumbprint -and $sig.SignerCertificate.Thumbprint -ne $Thumbprint) -or
            $hash -cne (Get-FyvaFileDigest $path)) { throw 'Publisher, timestamp or bytes changed' }
        $hashes[[IO.Path]::GetFileName($path)] = $hash
    }
    if ($Production) {
        $record = [ordered]@{
            digest=$digest; commit=$data.source_commit; version=$Version; config_sha256=$data.config_sha256
            delivery='production'; thumbprint=$Thumbprint; files=$hashes; timestamped=$true; signtool=$true
        }
        $path = Join-Path $dest "$digest.windows.json"
        $bytes = [Text.UTF8Encoding]::new($false).GetBytes(($record | ConvertTo-Json -Depth 4))
        $stream = [IO.File]::Open($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
        try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
        Write-Output $path
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
