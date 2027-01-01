<#
.SYNOPSIS
    Automated Release Gate for DesktopPet (rust-pet).
.DESCRIPTION
    1. Checks frozen-zone paths (rust-pet/native/third_party/, native/third_party/, rig-data/, scripts/deploy-release.ps1)
       via `git diff --name-only "$BaseRef...HEAD"` when -BaseRef is provided, or `git status --porcelain` otherwise.
    2. Scans rust-pet/src/**/*.rs, prints Top 5 longest files, and fails if any file > 800 LOC.
    3. Runs cargo clippy --all-targets -- -D warnings (with RUSTC_WRAPPER cleared).
    4. Runs cargo test -- --quiet.
    5. Runs deslop-please --lang rust (fails if missing unless -AllowMissingDeslop is set).
    6. In full mode (without -NoDeploy), calls scripts/deploy-release.ps1 -NoRestart,
       stages rust-pet.exe + assets without traversing junctions/ReparsePoints,
       excludes caches/runtime/logs, builds portable ZIP, and generates SHA256SUMS.txt.
#>
[CmdletBinding()]
param(
    [switch]$NoDeploy,
    [switch]$AllowMissingDeslop,
    [string]$BaseRef = ''
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$RustDir = Join-Path $RepoRoot 'rust-pet'
$SrcDir = Join-Path $RustDir 'src'

Write-Host '=== [1/6] Checking frozen-zone guard ===' -ForegroundColor Cyan
$FrozenPrefixes = @(
    'rust-pet/native/third_party/',
    'native/third_party/',
    'rig-data/'
)
$FrozenExact = @(
    'scripts/deploy-release.ps1'
)

$ChangedPaths = @()
Push-Location $RepoRoot
try {
    if (-not [string]::IsNullOrWhiteSpace($BaseRef)) {
        $diffOut = & git diff --name-only "$BaseRef...HEAD" 2>&1
        if ($LASTEXITCODE -ne 0) {
            Write-Error ("Frozen-zone guard FAILED: git diff against '$BaseRef...HEAD' failed:" + [Environment]::NewLine + ($diffOut -join [Environment]::NewLine))
            exit 1
        }
        $ChangedPaths = @($diffOut | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    else {
        $statusOut = & git status --porcelain 2>&1
        if ($LASTEXITCODE -ne 0) {
            Write-Error ("Frozen-zone guard FAILED: git status --porcelain failed:" + [Environment]::NewLine + ($statusOut -join [Environment]::NewLine))
            exit 1
        }
        foreach ($line in $statusOut) {
            if ([string]::IsNullOrWhiteSpace($line) -or $line.Length -lt 4) { continue }
            $rawPath = $line.Substring(3).Trim()
            if ($rawPath -match '^.+ -> (.+)$') {
                $rawPath = $Matches[1].Trim()
            }
            $rawPath = $rawPath.Trim('"')
            if (-not [string]::IsNullOrWhiteSpace($rawPath)) {
                $ChangedPaths += $rawPath
            }
        }
    }
}
finally {
    Pop-Location
}

$FrozenViolations = @()
foreach ($p in $ChangedPaths) {
    $norm = ($p -replace '\\', '/').TrimStart('./')
    $hit = $false
    foreach ($exact in $FrozenExact) {
        if ($norm.Equals($exact, [System.StringComparison]::OrdinalIgnoreCase)) {
            $hit = $true
            break
        }
    }
    if (-not $hit) {
        foreach ($pref in $FrozenPrefixes) {
            if ($norm.StartsWith($pref, [System.StringComparison]::OrdinalIgnoreCase)) {
                $hit = $true
                break
            }
        }
    }
    if ($hit) {
        $FrozenViolations += $norm
    }
}

if ($FrozenViolations.Count -gt 0) {
    $badFrozen = ($FrozenViolations | Sort-Object -Unique | ForEach-Object { "  $_" }) -join [Environment]::NewLine
    Write-Error ("Frozen-zone guard FAILED: changes detected in frozen paths:" + [Environment]::NewLine + $badFrozen)
    exit 1
}
Write-Host 'Frozen-zone guard PASSED (0 frozen paths modified).' -ForegroundColor Green

Write-Host '=== [2/6] Checking Rust source LOC (hard cap: 800 LOC) ===' -ForegroundColor Cyan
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

Write-Host '=== [3/6] Running cargo clippy --all-targets -- -D warnings ===' -ForegroundColor Cyan
$env:RUSTC_WRAPPER = ''
Push-Location $RustDir
try {
    cargo clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) {
        Write-Error "cargo clippy failed with exit code $LASTEXITCODE"
        exit $LASTEXITCODE
    }

    cargo clippy --all-targets --features perf_probe -- -D warnings
    if ($LASTEXITCODE -ne 0) {
        Write-Error "cargo clippy (perf_probe) failed with exit code $LASTEXITCODE"
        exit $LASTEXITCODE
    }

    Write-Host '=== [4/6] Running cargo test -- --quiet ===' -ForegroundColor Cyan
    cargo test -- --quiet
    if ($LASTEXITCODE -ne 0) {
        Write-Error "cargo test failed with exit code $LASTEXITCODE"
        exit $LASTEXITCODE
    }

    Write-Host '=== [5/6] Running deslop-please --lang rust ===' -ForegroundColor Cyan
    $DeslopCmd = Get-Command deslop-please -ErrorAction SilentlyContinue
    if ($DeslopCmd) {
        deslop-please --lang rust
        if ($LASTEXITCODE -ne 0) {
            Write-Error "deslop-please --lang rust failed with exit code $LASTEXITCODE"
            exit $LASTEXITCODE
        }
    }
    elseif ($AllowMissingDeslop) {
        Write-Warning 'deslop-please not found in PATH; skipping because -AllowMissingDeslop was specified.'
    }
    else {
        Write-Error 'deslop-please not found in PATH (pass -AllowMissingDeslop to skip in CI).'
        exit 1
    }
}
finally {
    Pop-Location
}

if ($NoDeploy) {
    Write-Host '=== [6/6] -NoDeploy set: dry-run release gate PASSED 100% ===' -ForegroundColor Green
    exit 0
}

Write-Host '=== [6/6] Building portable release ZIP & SHA256SUMS.txt ===' -ForegroundColor Cyan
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

# Check standard release target first; fail-fast if missing
$ExeCandidates = @(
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

$LeakedArtifacts = Get-ChildItem -Path $StageDir -Recurse -Force | Where-Object {
    ($_.PSIsContainer -and $_.Name -ieq '.wrangler') -or
    (-not $_.PSIsContainer -and ($_.Name -like '*.map' -or $_.Name -like '*.sqlite*'))
}
if ($LeakedArtifacts) {
    $badArtifacts = ($LeakedArtifacts | ForEach-Object { "  $($_.FullName.Substring($StageDir.Length + 1))" }) -join [Environment]::NewLine
    Write-Error ("Staging guard FAILED: forbidden artifacts detected in dist stage:" + [Environment]::NewLine + $badArtifacts)
    exit 1
}

Compress-Archive -Path (Join-Path $StageDir '*') -DestinationPath $ZipPath -Force
Remove-Item -Path $StageDir -Recurse -Force

$Hash = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$ZipName = Split-Path -Path $ZipPath -Leaf
"$Hash  $ZipName" | Set-Content -Path $SumPath -Encoding UTF8

Write-Host "Release package ready: $ZipPath" -ForegroundColor Green
Write-Host "SHA256SUMS written to: $SumPath" -ForegroundColor Green
