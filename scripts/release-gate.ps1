<#
.SYNOPSIS
    Automated Release Gate for DesktopPet (rust-pet).
.DESCRIPTION
    1. Scans rust-pet/src/**/*.rs, prints Top 5 longest files, and fails if any file > 800 LOC.
    2. Runs cargo clippy --all-targets -- -D warnings (with RUSTC_WRAPPER cleared).
    3. Runs cargo test -- --quiet.
    4. In full mode (without -NoDeploy), calls scripts/deploy-release.ps1 -NoRestart,
       stages rust-pet.exe + assets without traversing junctions/ReparsePoints,
       excludes caches/runtime/logs, builds portable ZIP, and generates SHA256SUMS.txt.
#>
[CmdletBinding()]
param(
    [switch]$NoDeploy
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$RustDir = Join-Path $RepoRoot 'rust-pet'
$SrcDir = Join-Path $RustDir 'src'

Write-Host '=== [1/4] Checking Rust source LOC (hard cap: 800 LOC) ===' -ForegroundColor Cyan
$RsFiles = Get-ChildItem -Path $SrcDir -Filter '*.rs' -Recurse -File | ForEach-Object {
    $lineCount = (Get-Content -Path $_.FullName).Count
    [PSCustomObject]@{
        RelPath = $_.FullName.Substring($RustDir.Length + 1)
        Lines   = $lineCount
    }
}

$Top5 = $RsFiles | Sort-Object -Property Lines -Descending | Select-Object -First 5
Write-Host 'Top 5 longest .rs files:'
foreach ($item in $Top5) {
    Write-Host ("  {0,4} LOC  {1}" -f $item.Lines, $item.RelPath)
}

$OverLimit = $RsFiles | Where-Object { $_.Lines -gt 800 }
if ($OverLimit) {
    $bad = ($OverLimit | ForEach-Object { "  $($_.Lines) LOC  $($_.RelPath)" }) -join [Environment]::NewLine
    Write-Error ("LOC gate FAILED: files exceeding 800 LOC:" + [Environment]::NewLine + $bad)
    exit 1
}

Write-Host '=== [2/4] Running cargo clippy --all-targets -- -D warnings ===' -ForegroundColor Cyan
$env:RUSTC_WRAPPER = ''
Push-Location $RustDir
try {
    cargo clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) {
        Write-Error "cargo clippy failed with exit code $LASTEXITCODE"
        exit $LASTEXITCODE
    }

    Write-Host '=== [3/4] Running cargo test -- --quiet ===' -ForegroundColor Cyan
    cargo test -- --quiet
    if ($LASTEXITCODE -ne 0) {
        Write-Error "cargo test failed with exit code $LASTEXITCODE"
        exit $LASTEXITCODE
    }
}
finally {
    Pop-Location
}

if ($NoDeploy) {
    Write-Host '=== [4/4] -NoDeploy set: dry-run release gate PASSED 100% ===' -ForegroundColor Green
    exit 0
}

Write-Host '=== [4/4] Building portable release ZIP & SHA256SUMS.txt ===' -ForegroundColor Cyan
$DeployScript = Join-Path $PSScriptRoot 'deploy-release.ps1'
if (-not (Test-Path $DeployScript)) {
    Write-Error "Missing deploy script: $DeployScript"
    exit 1
}
& $DeployScript -NoRestart
if ($LASTEXITCODE -ne 0) {
    Write-Error "deploy-release.ps1 failed with exit code $LASTEXITCODE"
    exit $LASTEXITCODE
}

# P0 #1: Check user release target first, fallback to default release target; fail-fast if missing
$ExeCandidates = @(
    (Join-Path $RustDir 'target\user\release\rust-pet.exe'),
    (Join-Path $RustDir 'target\release\rust-pet.exe')
)
$ExeSrc = $ExeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $ExeSrc) {
    Write-Error ("Release binary missing! Checked: " + ($ExeCandidates -join ", "))
    exit 1
}

$CargoToml = Get-Content -Path (Join-Path $RustDir 'Cargo.toml') -Raw
$VerMatch = [regex]::Match($CargoToml, '(?m)^version\s*=\s*"([^"]+)"')
$Version = if ($VerMatch.Success) { $VerMatch.Groups[1].Value } else { '0.0.0' }

$DistDir = Join-Path $RepoRoot 'dist'
$StageDir = Join-Path $DistDir ("DesktopPet-v$Version-stage")
$ZipPath = Join-Path $DistDir ("DesktopPet-v$Version-win64.zip")
$SumPath = Join-Path $DistDir 'SHA256SUMS.txt'

if (Test-Path $StageDir) { Remove-Item -Path $StageDir -Recurse -Force }
if (Test-Path $ZipPath) { Remove-Item -Path $ZipPath -Force }
New-Item -ItemType Directory -Path $StageDir -Force | Out-Null

# Keep exact rust-pet.exe name (matches docs/RELEASE.md)
Copy-Item -Path $ExeSrc -Destination (Join-Path $StageDir 'rust-pet.exe') -Force

# P0 #2: Safe recursive walker that skips ReparsePoint junctions and excluded cache/runtime dirs
$ExcludeDirs = @('app\assets\spine', 'rig-data\ark-models\cache', 'rig-data\cache', 'rig-data\runtime')
function Copy-SafeTree {
    param([string]$CurrentDir)
    $dirInfo = [System.IO.DirectoryInfo]::new($CurrentDir)
    if (-not $dirInfo.Exists) { return }
    if (($dirInfo.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { return }
    foreach ($entry in $dirInfo.EnumerateFileSystemInfos()) {
        if (($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { continue }
        $rel = $entry.FullName.Substring($RepoRoot.Length + 1)
        $skip = $false
        foreach ($ex in $ExcludeDirs) {
            if ($rel.Equals($ex, [System.StringComparison]::OrdinalIgnoreCase) -or
                $rel.StartsWith($ex + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
                $skip = $true
                break
            }
        }
        if ($skip) { continue }
        if ($entry -is [System.IO.DirectoryInfo]) {
            Copy-SafeTree -CurrentDir $entry.FullName
        } else {
            if ($entry.Extension -ieq '.log') { continue }
            $dest = Join-Path $StageDir $rel
            $destDir = Split-Path -Path $dest -Parent
            if (-not (Test-Path $destDir)) { New-Item -ItemType Directory -Path $destDir -Force | Out-Null }
            Copy-Item -Path $entry.FullName -Destination $dest -Force
        }
    }
}

foreach ($sub in @('app', 'rig-data')) {
    Copy-SafeTree -CurrentDir (Join-Path $RepoRoot $sub)
}

Compress-Archive -Path (Join-Path $StageDir '*') -DestinationPath $ZipPath -Force
Remove-Item -Path $StageDir -Recurse -Force

$Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$ZipName = Split-Path -Path $ZipPath -Leaf
"$Hash  $ZipName" | Set-Content -Path $SumPath -Encoding UTF8

Write-Host "Release package ready: $ZipPath" -ForegroundColor Green
Write-Host "SHA256SUMS written to: $SumPath" -ForegroundColor Green
