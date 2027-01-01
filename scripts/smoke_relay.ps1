<#
.SYNOPSIS
    Smoke & Soak test for ArkPet Relay (Phase R3.4).
.EXAMPLE
    .\scripts\smoke_relay.ps1 -RelayBaseUrl "https://arkpet-relay.example.workers.dev" -DeviceId "<id>" -BearerToken "<tok>" -Requests 50
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$RelayBaseUrl,
    [Parameter(Mandatory = $true)][string]$DeviceId,
    [Parameter(Mandatory = $true)][string]$BearerToken,
    [int]$Requests = 50,
    [int]$IdleCheckSecs = 0
)

$ErrorActionPreference = 'Stop'
$base = $RelayBaseUrl.TrimEnd('/')
$mcpUrl = "$base/u/$DeviceId/mcp"
$prmUrl = "$base/.well-known/oauth-protected-resource/u/$DeviceId/mcp"
$hdrs = @{
    Authorization  = "Bearer $BearerToken"
    "Content-Type" = "application/json"
    Accept         = "application/json, text/event-stream"
}
$body = '{"jsonrpc":"2.0","id":1,"method":"ping"}'

Write-Host "=== ArkPet Relay Smoke: $mcpUrl ===" -ForegroundColor Cyan
$prm = Invoke-WebRequest -Uri $prmUrl -Method GET -TimeoutSec 10
Write-Host ("RFC 9728 PRM: HTTP {0}" -f $prm.StatusCode)

$latencies = [System.Collections.Generic.List[double]]::new()
$ok = 0
$closed = 0
for ($i = 1; $i -le $Requests; $i++) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        $r = Invoke-WebRequest -Uri $mcpUrl -Method POST -Headers $hdrs -Body $body -TimeoutSec 15
        $sw.Stop()
        if ($r.StatusCode -eq 200) { $ok++ }
        $latencies.Add($sw.Elapsed.TotalMilliseconds)
    } catch {
        $sw.Stop()
        $msg = $_.Exception.Message
        if ($msg -match 'closed|reset|aborted|forcibly') { $closed++ }
        Write-Warning "req #$i failed: $msg"
    }
}

if ($IdleCheckSecs -gt 0) {
    Write-Host "Waiting ${IdleCheckSecs}s to verify WebSocket hibernation wake-up..." -ForegroundColor Yellow
    Start-Sleep -Seconds $IdleCheckSecs
    $rWake = Invoke-WebRequest -Uri $mcpUrl -Method POST -Headers $hdrs -Body $body -TimeoutSec 15
    Write-Host ("Post-idle wake: HTTP {0}" -f $rWake.StatusCode)
}

$sorted = $latencies | Sort-Object
$pct = { param($p) if ($sorted.Count -eq 0) { 0 } else { [math]::Round($sorted[[math]::Min($sorted.Count - 1, [int][math]::Floor($p * $sorted.Count))], 1) } }
Write-Host ("success_rate={0}/{1} ({2:N1}%) connection_closed={3} p50={4}ms p95={5}ms p99={6}ms" -f $ok, $Requests, (100.0 * $ok / [math]::Max(1, $Requests)), $closed, (& $pct 0.50), (& $pct 0.95), (& $pct 0.99)) -ForegroundColor Green
