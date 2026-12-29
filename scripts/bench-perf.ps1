<#
.SYNOPSIS
    Automated scenario-based performance benchmark for Antigravity Desktop Pet (rust-pet + MCP server).
.DESCRIPTION
    Runs 4 repeatable read-only scenarios against the running rust-pet.exe process:
      1. Idle Baseline (10s): CPU%, WorkingSet MB, Private MB, Threads, Handles.
      2. Health Latency: 20 sequential probes on Local HTTP vs Public Tailscale Funnel HTTPS (p50/p95/Max).
      3. Normal Multi-Chat: 6 concurrent sessions x 5 authenticated POST /mcp calls (30 reqs).
      4. Max Swarm Burst: 20 concurrent sessions/subagents x 3 authenticated POST /mcp calls (60 reqs)
         plus peak CPU/RAM/Threads and +5s post-burst recovery check.
    Reads mcp.port, mcp.token, and mcp.lastTailscaleDns in-memory from assistant.json (never prints secrets).
.EXAMPLE
    .\scripts\bench-perf.ps1
    .\scripts\bench-perf.ps1 -SkipPublic
#>
[CmdletBinding()]
param(
    [switch]$SkipPublic,
    [switch]$Soak,
    [int]$SoakMinutes = 10,
    [int]$SoakIntervalSec = 10,
    [switch]$BurstGuard,
    [int]$NormalChats = 6,
    [int]$NormalCallsPerChat = 5,
    [int]$SwarmAgents = 20,
    [int]$SwarmCallsPerAgent = 3
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

function Get-PetProcess {
    Get-Process -Name 'rust-pet' -ErrorAction SilentlyContinue | Select-Object -First 1
}

function Sample-PetProcess([int]$IntervalSec = 2) {
    $p = Get-PetProcess
    if (-not $p) { return $null }
    $t0 = $p.TotalProcessorTime.TotalMilliseconds
    $w0 = Get-Date
    Start-Sleep -Seconds $IntervalSec
    $p.Refresh()
    $elapsedMs = ((Get-Date) - $w0).TotalMilliseconds
    if ($elapsedMs -le 0) { $elapsedMs = 1 }
    $cpu = [math]::Round((($p.TotalProcessorTime.TotalMilliseconds - $t0) / $elapsedMs / [Environment]::ProcessorCount) * 100.0, 2)
    [pscustomobject]@{
        Time    = (Get-Date -Format 'HH:mm:ss')
        CPU_Pct = $cpu
        RAM_MB  = [math]::Round($p.WorkingSet64 / 1MB, 1)
        Priv_MB = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
        Threads = $p.Threads.Count
        Handles = $p.HandleCount
    }
}

function Load-McpConfig {
    $candidates = @(
        (Join-Path $RepoRoot 'rig-data\runtime\assistant.json'),
        (Join-Path $env:LOCALAPPDATA 'AntigravityPet\assistant.json')
    )
    $port = 37918
    $token = ''
    $dns = ''
    foreach ($cand in $candidates) {
        if (Test-Path $cand) {
            try {
                $json = Get-Content -Path $cand -Raw -Encoding UTF8 | ConvertFrom-Json
                if ($json.mcp) {
                    if ($json.mcp.port) { $port = [int]$json.mcp.port }
                    if ($json.mcp.token) { $token = [string]$json.mcp.token }
                    if ($json.mcp.lastTailscaleDns) { $dns = [string]$json.mcp.lastTailscaleDns }
                    break
                }
            } catch {
                # Ignore malformed candidate and try next
            }
        }
    }
    [pscustomobject]@{
        Port        = $port
        Token       = $token
        LocalBase   = "http://127.0.0.1:$port"
        PublicBase  = if ([string]::IsNullOrWhiteSpace($dns)) { '' } else { "https://$dns" }
    }
}

function Get-Percentile([double[]]$Sorted, [double]$Pct) {
    if (-not $Sorted -or $Sorted.Count -eq 0) { return -1 }
    $idx = [math]::Min($Sorted.Count - 1, [math]::Floor($Sorted.Count * $Pct))
    [math]::Round($Sorted[$idx], 1)
}

function Invoke-ParallelMcpLoad {
    param(
        [string]$Label,
        [string]$McpUrl,
        [string]$HealthUrl,
        [string]$Token,
        [int]$Workers,
        [int]$CallsPerWorker
    )

    $pool = [RunspaceFactory]::CreateRunspacePool(1, [math]::Min($Workers, 32))
    $pool.Open()
    $handles = New-Object System.Collections.ArrayList

    $workerScript = {
        param($McpUrl, $HealthUrl, $Token, $WorkerId, $CallsPerWorker)
        $out = New-Object System.Collections.ArrayList
        $sessionId = "bench_sess_${WorkerId}_$([guid]::NewGuid().ToString('N').Substring(0,8))"
        $postJson = {
            param($Url, $BodyStr, $Tok, $Sid)
            $bytes = [System.Text.Encoding]::UTF8.GetBytes($BodyStr)
            $req = [System.Net.HttpWebRequest]::Create($Url)
            $req.Method = 'POST'
            $req.Timeout = 15000
            $req.ContentType = 'application/json; charset=utf-8'
            $req.Accept = 'application/json, text/event-stream'
            if (-not [string]::IsNullOrWhiteSpace($Sid)) { $req.Headers.Add('Mcp-Session-Id', $Sid) }
            if (-not [string]::IsNullOrWhiteSpace($Tok)) { $req.Headers.Add('Authorization', "Bearer $Tok") }
            $req.ContentLength = $bytes.Length
            $stream = $req.GetRequestStream()
            $stream.Write($bytes, 0, $bytes.Length)
            $stream.Close()
            $resp = $req.GetResponse()
            $code = [int]$resp.StatusCode
            $newSid = $resp.Headers['Mcp-Session-Id']
            $resp.Close()
            return @{ Status = $code; Sid = $newSid; Err = '' }
        }

        # Real MCP initialize handshake to obtain server-issued Mcp-Session-Id
        $initBody = '{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"bench-perf","version":"1.0"}}}'
        try {
            $initRes = & $postJson $McpUrl $initBody $Token ''
            if ($initRes.Sid) { $sessionId = [string]$initRes.Sid }
        } catch {
            # Fall back to generated sessionId if initialize fails; individual calls will report exact HTTP status
        }

        for ($i = 0; $i -lt $CallsPerWorker; $i++) {
            $kind = if (($WorkerId + $i) % 5 -eq 0) {
                'health'
            } elseif (($WorkerId + $i) % 2 -eq 0) {
                'mcp_execute'
            } else {
                'mcp_search'
            }

            $sw = [System.Diagnostics.Stopwatch]::StartNew()
            $status = 0
            $errMsg = ''
            try {
                if ($kind -eq 'health') {
                    $req = [System.Net.HttpWebRequest]::Create($HealthUrl)
                    $req.Method = 'GET'
                    $req.Timeout = 10000
                    $resp = $req.GetResponse()
                    $status = [int]$resp.StatusCode
                    $resp.Close()
                } else {
                    if ($kind -eq 'mcp_search') {
                        $payload = @{
                            jsonrpc = '2.0'
                            id      = ($WorkerId * 100 + $i + 1)
                            method  = 'tools/call'
                            params  = @{
                                name      = 'mcp_search'
                                arguments = @{ query = 'ws.read'; limit = 3 }
                            }
                        } | ConvertTo-Json -Depth 6 -Compress
                    } else {
                        $js = 'const info = api.ws.projectInfo(); return { ok: true, hasWs: !!info.hasActiveWorkspace };'
                        $payload = @{
                            jsonrpc = '2.0'
                            id      = ($WorkerId * 100 + $i + 1)
                            method  = 'tools/call'
                            params  = @{
                                name      = 'mcp_execute'
                                arguments = @{ code = $js; timeout_secs = 10 }
                            }
                        } | ConvertTo-Json -Depth 6 -Compress
                    }
                    $resCall = & $postJson $McpUrl $payload $Token $sessionId
                    $status = $resCall.Status
                }
            } catch [System.Net.WebException] {
                if ($_.Exception.Response) {
                    $status = [int]$_.Exception.Response.StatusCode
                    try {
                        $sr = New-Object System.IO.StreamReader($_.Exception.Response.GetResponseStream())
                        $bodyTxt = $sr.ReadToEnd()
                        $sr.Close()
                        $errMsg = "HTTP $status " + $bodyTxt.Substring(0, [math]::Min(120, $bodyTxt.Length))
                    } catch {
                        $errMsg = "HTTP $status"
                    }
                    $_.Exception.Response.Close()
                } else {
                    $status = -1
                    $errMsg = $_.Exception.Message
                }
            } catch {
                $status = -1
                $errMsg = $_.Exception.Message
            }
            $sw.Stop()
            [void]$out.Add([pscustomobject]@{
                Kind   = $kind
                Status = $status
                Ms     = [double]$sw.ElapsedMilliseconds
                Err    = $errMsg
            })
        }
        return $out
    }

    $wallSw = [System.Diagnostics.Stopwatch]::StartNew()
    for ($w = 1; $w -le $Workers; $w++) {
        $ps = [PowerShell]::Create()
        $ps.RunspacePool = $pool
        [void]$ps.AddScript($workerScript).AddArgument($McpUrl).AddArgument($HealthUrl).AddArgument($Token).AddArgument($w).AddArgument($CallsPerWorker)
        [void]$handles.Add([pscustomobject]@{ PS = $ps; Async = $ps.BeginInvoke() })
    }

    $procSamples = New-Object System.Collections.ArrayList
    while (($handles | Where-Object { -not $_.Async.IsCompleted }).Count -gt 0) {
        $s = Sample-PetProcess -IntervalSec 1
        if ($s) { [void]$procSamples.Add($s) }
    }
    $wallSw.Stop()

    $results = New-Object System.Collections.ArrayList
    foreach ($h in $handles) {
        try {
            $res = $h.PS.EndInvoke($h.Async)
            foreach ($item in $res) { [void]$results.Add($item) }
        } finally {
            $h.PS.Dispose()
        }
    }
    $pool.Close()
    $pool.Dispose()

    $total = $results.Count
    $ok200 = @($results | Where-Object { $_.Status -eq 200 })
    $c429  = (@($results | Where-Object { $_.Status -eq 429 })).Count
    $c503  = (@($results | Where-Object { $_.Status -eq 503 })).Count
    $c401  = (@($results | Where-Object { $_.Status -eq 401 })).Count
    $cErr  = $total - $ok200.Count - $c429 - $c503 - $c401
    $statusDist = ($results | Group-Object Status | Sort-Object Name | ForEach-Object { "$($_.Name):$($_.Count)" }) -join ', '
    $firstErr = ($results | Where-Object { $_.Err } | Select-Object -First 1).Err
    if ($firstErr) { Write-Warning "[$Label] Status=[$statusDist] Sample: $firstErr" }
    $latSorted = [double[]]@($ok200 | ForEach-Object { $_.Ms } | Sort-Object)
    $rps = if ($wallSw.Elapsed.TotalSeconds -gt 0) { [math]::Round($total / $wallSw.Elapsed.TotalSeconds, 1) } else { 0 }

    $peakCpu = if ($procSamples.Count) { ($procSamples | Measure-Object CPU_Pct -Maximum).Maximum } else { -1 }
    $peakRam = if ($procSamples.Count) { ($procSamples | Measure-Object RAM_MB -Maximum).Maximum } else { -1 }
    $peakThr = if ($procSamples.Count) { ($procSamples | Measure-Object Threads -Maximum).Maximum } else { -1 }

    [pscustomobject]@{
        Scenario  = $Label
        OK        = "$($ok200.Count)/$total"
        '429/503' = "$c429/$c503"
        Err       = ($c401 + $cErr)
        RPS       = $rps
        P50_ms    = (Get-Percentile $latSorted 0.50)
        P95_ms    = (Get-Percentile $latSorted 0.95)
        Max_ms    = (Get-Percentile $latSorted 1.00)
        PeakCPU   = "$peakCpu%"
        PeakRAM   = "${peakRam}M"
        PeakThr   = $peakThr
    }
}

$pet = Get-PetProcess
if (-not $pet) {
    Write-Error "rust-pet.exe is not running. Launch .\rust-pet\target\release\rust-pet.exe first, then re-run this script."
    exit 1
}

$cfg = Load-McpConfig
Write-Host ("=== DesktopPet Performance Benchmark (PID={0}, Local={1}, TokenLoaded={2}) ===" -f $pet.Id, $cfg.LocalBase, (-not [string]::IsNullOrWhiteSpace($cfg.Token))) -ForegroundColor Cyan



if ($BurstGuard) {
    Write-Host "`n[BurstGuard] Sending 32 concurrent mcp_execute calls via RunspacePool..." -ForegroundColor Yellow
    [System.Net.ServicePointManager]::DefaultConnectionLimit = 64
    $bgPool = [RunspaceFactory]::CreateRunspacePool(1, 32)
    $bgPool.Open()
    $bgHandles = New-Object System.Collections.ArrayList
    $bgScript = {
        param($url, $token, $idx)
        $body = '{"jsonrpc":"2.0","id":' + $idx + ',"method":"tools/call","params":{"name":"mcp_execute","arguments":{"code":"let s=0; for(let i=0;i<50000;i++) s+=i; return {ok:true,s};"}}}'
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($body)
        try {
            $req = [System.Net.HttpWebRequest]::Create($url)
            $req.Method = 'POST'
            $req.Timeout = 20000
            $req.ContentType = 'application/json; charset=utf-8'
            $req.Headers.Add('Authorization', "Bearer $token")
            $req.ContentLength = $bytes.Length
            $rs = $req.GetRequestStream()
            $rs.Write($bytes, 0, $bytes.Length)
            $rs.Close()
            $resp = $req.GetResponse()
            $code = [int]$resp.StatusCode
            $ra = "$($resp.Headers['Retry-After'])"
            $reqId = "$($resp.Headers['X-ArkPet-Req-Id'])"
            $sr = New-Object System.IO.StreamReader($resp.GetResponseStream())
            $content = $sr.ReadToEnd()
            $sr.Close()
            $resp.Close()
            [pscustomobject]@{ Id=$idx; Status=$code; RetryAfter=$ra; ReqId=$reqId; Busy=($content -match 'BUSY_RETRY') }
        } catch [System.Net.WebException] {
            $resp = $_.Exception.Response
            $code = if ($resp) { [int]$resp.StatusCode } else { 0 }
            $ra = if ($resp) { "$($resp.Headers['Retry-After'])" } else { '' }
            if ($resp) { $resp.Close() }
            [pscustomobject]@{ Id=$idx; Status=$code; RetryAfter=$ra; ReqId=''; Busy=($code -eq 503 -or $code -eq 429) }
        } catch {
            [pscustomobject]@{ Id=$idx; Status=0; RetryAfter=''; ReqId=''; Busy=$false }
        }
    }
    for ($i = 1; $i -le 32; $i++) {
        $ps = [PowerShell]::Create()
        $ps.RunspacePool = $bgPool
        [void]$ps.AddScript($bgScript).AddArgument("$($cfg.LocalBase)/mcp").AddArgument($cfg.Token).AddArgument($i)
        [void]$bgHandles.Add([pscustomobject]@{ PS = $ps; Async = $ps.BeginInvoke() })
    }
    $out = foreach ($h in $bgHandles) {
        try { $h.PS.EndInvoke($h.Async) } finally { $h.PS.Dispose() }
    }
    $bgPool.Close()
    $bgPool.Dispose()
    $ok200 = (@($out | Where-Object { $_.Status -eq 200 })).Count
    $busy = (@($out | Where-Object { $_.Busy })).Count
    $other = (@($out | Where-Object { $_.Status -ne 200 -and -not $_.Busy })).Count
    Write-Host ("[BurstGuard] 200={0}, BUSY_RETRY/429/503={1}, Other={2}" -f $ok200, $busy, $other) -ForegroundColor Cyan
    $endSample = Sample-PetProcess -IntervalSec 2
    $endSample | Format-Table -AutoSize
    exit 0
}

if ($Soak) {
    $soakEnd = (Get-Date).AddMinutes([math]::Max(1, $SoakMinutes))
    $soakUrls = @("$($cfg.LocalBase)/health")
    if (-not $SkipPublic -and -not [string]::IsNullOrWhiteSpace($cfg.PublicBase)) {
        $soakUrls += "$($cfg.PublicBase)/health"
    }
    Write-Host ("`n[Soak] Read-only soak for {0}m (every {1}s) across {2} endpoint(s)..." -f $SoakMinutes, $SoakIntervalSec, $soakUrls.Count) -ForegroundColor Yellow
    $results = @()
    while ((Get-Date) -lt $soakEnd) {
        foreach ($u in $soakUrls) {
            $sw = [System.Diagnostics.Stopwatch]::StartNew()
            try {
                $r = Invoke-WebRequest -Uri $u -UseBasicParsing -TimeoutSec 5
                $sw.Stop()
                $j = $r.Content | ConvertFrom-Json -ErrorAction SilentlyContinue
                $reqId = $r.Headers['X-ArkPet-Req-Id']
                $durUs = $r.Headers['X-ArkPet-Dur-Us']
                $results += [pscustomobject]@{
                    Url = $u; Ok = ($r.StatusCode -eq 200); Ms = [double]$sw.ElapsedMilliseconds;
                    ReqId = "$reqId"; DurUs = "$durUs"; EofDrops = if ($null -ne $j.eofDrops) { $j.eofDrops } else { -1 }
                }
            } catch {
                $sw.Stop()
                $results += [pscustomobject]@{ Url = $u; Ok = $false; Ms = -1.0; ReqId = ''; DurUs = ''; EofDrops = -1 }
            }
        }
        Start-Sleep -Seconds ([math]::Max(1, $SoakIntervalSec))
    }
    $soakSummary = foreach ($u in $soakUrls) {
        $sub = @($results | Where-Object { $_.Url -eq $u })
        $okMs = [double[]]@($sub | Where-Object { $_.Ok } | ForEach-Object { $_.Ms } | Sort-Object)
        $fail = (@($sub | Where-Object { -not $_.Ok })).Count
        $lastEof = ($sub | Select-Object -Last 1).EofDrops
        [pscustomobject]@{
            Url = $u; Ok = "$($okMs.Count)/$($sub.Count)"; Fail = $fail;
            P50_ms = (Get-Percentile $okMs 0.50); P95_ms = (Get-Percentile $okMs 0.95); Max_ms = (Get-Percentile $okMs 1.00);
            EofDrops = $lastEof
        }
    }
    $soakSummary | Format-Table -AutoSize
    $endSample = Sample-PetProcess -IntervalSec 2
    $endSample | Format-Table -AutoSize
    exit 0
}

Write-Host "`n[1/4] Idle Baseline (10s)..." -ForegroundColor Yellow
$idleSamples = 1..5 | ForEach-Object { Sample-PetProcess -IntervalSec 2 }
$idleSamples | Format-Table -AutoSize
$idleSummary = $idleSamples | Measure-Object CPU_Pct, RAM_MB, Priv_MB, Threads, Handles -Average -Maximum
$idleSummary | Format-Table Property, @{n='Avg';e={[math]::Round($_.Average,2)}}, @{n='Max';e={[math]::Round($_.Maximum,2)}} -AutoSize

Write-Host "`n[2/4] Health Latency (20 sequential probes)..." -ForegroundColor Yellow
$healthUrls = @("$($cfg.LocalBase)/health")
if (-not $SkipPublic -and -not [string]::IsNullOrWhiteSpace($cfg.PublicBase)) {
    $healthUrls += "$($cfg.PublicBase)/health"
}
$healthRows = foreach ($u in $healthUrls) {
    $ms = 1..20 | ForEach-Object {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        try {
            $r = Invoke-WebRequest -Uri $u -UseBasicParsing -TimeoutSec 5
            $sw.Stop()
            if ($r.StatusCode -eq 200) { [double]$sw.ElapsedMilliseconds } else { -1.0 }
        } catch {
            $sw.Stop(); -1.0
        }
    }
    $ok = [double[]]@($ms | Where-Object { $_ -ge 0 } | Sort-Object)
    $fail = (@($ms | Where-Object { $_ -lt 0 })).Count
    [pscustomobject]@{
        Url    = $u
        Ok     = "$($ok.Count)/20"
        Fail   = $fail
        P50_ms = (Get-Percentile $ok 0.50)
        P95_ms = (Get-Percentile $ok 0.95)
        Max_ms = (Get-Percentile $ok 1.00)
    }
}
$healthRows | Format-Table -AutoSize

Write-Host "`n[3/4] Normal Multi-Chat ($NormalChats chats x $NormalCallsPerChat calls)..." -ForegroundColor Yellow
$normalRow = Invoke-ParallelMcpLoad `
    -Label "Normal (${NormalChats}x${NormalCallsPerChat})" `
    -McpUrl "$($cfg.LocalBase)/mcp" `
    -HealthUrl "$($cfg.LocalBase)/health" `
    -Token $cfg.Token `
    -Workers $NormalChats `
    -CallsPerWorker $NormalCallsPerChat

Write-Host "`n[4/4] Max Swarm Burst ($SwarmAgents agents x $SwarmCallsPerAgent calls)..." -ForegroundColor Yellow
$swarmRow = Invoke-ParallelMcpLoad `
    -Label "Swarm (${SwarmAgents}x${SwarmCallsPerAgent})" `
    -McpUrl "$($cfg.LocalBase)/mcp" `
    -HealthUrl "$($cfg.LocalBase)/health" `
    -Token $cfg.Token `
    -Workers $SwarmAgents `
    -CallsPerWorker $SwarmCallsPerAgent

@($normalRow, $swarmRow) | Format-Table -AutoSize

Write-Host "`n[Recovery] Waiting 5s after Max Swarm Burst..." -ForegroundColor Yellow
Start-Sleep -Seconds 5
$rec = Sample-PetProcess -IntervalSec 2
$rec | Format-Table -AutoSize
