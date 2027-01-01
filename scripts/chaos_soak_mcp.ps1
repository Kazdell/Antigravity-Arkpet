# Phase A-Chaos (v0.8.17+): Local Toxiproxy + oha soak + Windows RAM/Handle sampler.
# Pre-flight H1: checks default route (Ethernet vs Wi-Fi) & WARP/Tailscale before running.
# Security: token read from $env:RUST_PET_MCP_TOKEN and cleared in finally.
param(
    [int]$DurationSecs = 900,
    [int]$Concurrency = 16,
    [int]$ProxyPort = 37919,
    [int]$UpstreamPort = 37918,
    [string]$OutCsv = 'D:\DesktopPet\chaos-soak-metrics.csv',
    [switch]$KeepEnvToken
)
$ErrorActionPreference = 'Stop'

try {
    Write-Host '=== [1/4] H1 Network Pre-flight ==='
    Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction SilentlyContinue | Select-Object InterfaceAlias, NextHop, RouteMetric, InterfaceMetric | Format-Table -AutoSize
    $missing = @()
    foreach ($bin in @('toxiproxy-server','toxiproxy-cli','oha')) {
        if (-not (Get-Command $bin -ErrorAction SilentlyContinue)) { $missing += $bin }
    }
    if ($missing.Count -gt 0) {
        Write-Warning "Missing CLI binaries: $($missing -join ', ')."
        Write-Host 'Install hints:'
        Write-Host '  scoop install toxiproxy oha   # or winget/cargo install oha'
        Write-Host '  Sysinternals handle64.exe (optional): scoop install sysinternals'
        exit 2
    }
    $token = $env:RUST_PET_MCP_TOKEN
    if ([string]::IsNullOrWhiteSpace($token)) {
        throw 'Set $env:RUST_PET_MCP_TOKEN before running chaos_soak_mcp.ps1.'
    }
    Write-Host "=== [2/4] Configuring Toxiproxy 127.0.0.1:$ProxyPort -> 127.0.0.1:$UpstreamPort ==="
    & toxiproxy-cli delete rust_pet_mcp 2>$null | Out-Null
    & toxiproxy-cli create -l "127.0.0.1:$ProxyPort" -u "127.0.0.1:$UpstreamPort" rust_pet_mcp 2>$null | Out-Null
    & toxiproxy-cli toxic add -t latency -a latency=1500 -a jitter=500 -n lat_jitter rust_pet_mcp | Out-Null
    & toxiproxy-cli toxic add -t reset_peer -a timeout=150 -n reset_150 -x 0.05 rust_pet_mcp | Out-Null
    & toxiproxy-cli toxic add -t slicer -a average_size=64 -a size_variation=32 -a delay=50000 -n trickle rust_pet_mcp | Out-Null

    Write-Host "=== [3/4] Starting RAM/Handle sampler -> $OutCsv ==="
    'timestamp,pid,ws_mb,private_mb,handles' | Set-Content -Path $OutCsv -Encoding UTF8
    $sampler = Start-Job -ScriptBlock {
        param($csv, $secs)
        $end = (Get-Date).AddSeconds($secs + 10)
        while ((Get-Date) -lt $end) {
            $p = Get-Process -Name 'rust-pet' -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($p) {
                $ts = (Get-Date).ToString('o')
                $ws = [math]::Round($p.WorkingSet64 / 1MB, 2)
                $pm = [math]::Round($p.PrivateMemorySize64 / 1MB, 2)
                "$ts,$($p.Id),$ws,$pm,$($p.HandleCount)" | Add-Content -Path $csv -Encoding UTF8
            }
            Start-Sleep -Seconds 5
        }
    } -ArgumentList $OutCsv, $DurationSecs

    Write-Host "=== [4/4] Running oha soak ($($DurationSecs)s, c=$Concurrency, Host=127.0.0.1:$UpstreamPort) ==="
    $target = 'http://127.0.0.1:' + $ProxyPort + '/health'
    & oha -z "$($DurationSecs)s" -c $Concurrency --latency-correction -H "Host: 127.0.0.1:$UpstreamPort" -H "Authorization: Bearer $token" $target
    $ohaCode = $LASTEXITCODE
    Stop-Job $sampler -ErrorAction SilentlyContinue | Out-Null
    Remove-Job $sampler -ErrorAction SilentlyContinue | Out-Null
    if (Get-Command handle64 -ErrorAction SilentlyContinue) {
        & handle64 -accepteula -p rust-pet -s | Out-Host
    }
    if ($ohaCode -ne 0) { exit $ohaCode }
} finally {
    if (-not $KeepEnvToken) {
        Remove-Item Env:RUST_PET_MCP_TOKEN -ErrorAction SilentlyContinue
    }
}
