[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("list", "reply", "post", "close")]
    [string]$Action,
    [string]$To = "",
    [string]$Status = "",
    [string]$Id = "",
    [string]$Title = "",
    [string]$Body = "",
    [string]$Reply = "",
    [string[]]$PackFiles = @(),
    [string]$VerifyCmd = "",
    [int]$Limit = 20
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

function Resolve-AssistantConfig {
    $candidates = @(
        "D:\DesktopPet\rig-data\runtime\assistant.json",
        (Join-Path $env:USERPROFILE ".gemini\antigravity-pet-monitor\assistant.json")
    )
    foreach ($p in $candidates) {
        if (Test-Path -LiteralPath $p) {
            $raw = Get-Content -LiteralPath $p -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($raw.mcp -and $raw.mcp.token) {
                $port = if ($raw.mcp.port) { [int]$raw.mcp.port } else { 37918 }
                return @{ Path = $p; Port = $port; Token = [string]$raw.mcp.token }
            }
        }
    }
    throw "Khong tim thay assistant.json hoac MCP token hop le."
}

function Invoke-McpTool {
    param(
        [int]$Port,
        [string]$Token,
        [string]$ToolName,
        [hashtable]$Arguments
    )
    $uri = "http://127.0.0.1:$Port/mcp"
    $headers = @{
        "Authorization" = "Bearer $Token"
        "Content-Type"  = "application/json; charset=utf-8"
        "Accept"        = "application/json"
    }
    $payload = @{
        jsonrpc = "2.0"
        id      = 1
        method  = "tools/call"
        params  = @{
            name      = $ToolName
            arguments = $Arguments
        }
    } | ConvertTo-Json -Depth 10 -Compress
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($payload)
    $resp = Invoke-RestMethod -Uri $uri -Method Post -Headers $headers -Body $bytes -TimeoutSec 10
    if ($resp.error) {
        throw "MCP error $($resp.error.code): $($resp.error.message)"
    }
    $text = $resp.result.content | Where-Object { $_.type -eq "text" } | Select-Object -First 1 -ExpandProperty text
    if ($text) {
        return ($text | ConvertFrom-Json)
    }
    return $resp.result
}

$cfg = Resolve-AssistantConfig
$result = switch ($Action) {
    "list" {
        $args = @{ limit = $Limit }
        if ($To) { $args.to = $To }
        if ($Status) { $args.status = $Status }
        Invoke-McpTool -Port $cfg.Port -Token $cfg.Token -ToolName "bridge_list_tasks" -Arguments $args
    }
    "reply" {
        if (-not $Id -or -not $Reply) { throw "-Id va -Reply la bat buoc cho Action=reply" }
        Invoke-McpTool -Port $cfg.Port -Token $cfg.Token -ToolName "bridge_reply_task" -Arguments @{
            id    = $Id
            reply = $Reply
        }
    }
    "post" {
        if (-not $To -or -not $Title -or -not $Body) { throw "-To, -Title, -Body la bat buoc cho Action=post" }
        $fullBody = $Body
        if ($PackFiles -and $PackFiles.Count -gt 0) {
            $chunks = New-Object System.Collections.Generic.List[string]
            foreach ($pf in $PackFiles) {
                $leaf = Split-Path -Path $pf -Leaf
                if ($leaf -match '^\.env' -or $leaf -in @('assistant.json', 'ipc.json', 'pet-chat.json')) { continue }
                if (Test-Path -LiteralPath $pf -PathType Leaf) {
                    $raw = Get-Content -LiteralPath $pf -Raw -Encoding UTF8
                    if ($raw.Length -gt 8000) { $raw = $raw.Substring(0, 8000) + "`n... [truncated]" }
                    $chunks.Add("### FILE: $pf`n``````text`n$raw`n``````")
                }
            }
            if ($chunks.Count -gt 0) {
                $fullBody += "`n`n[PRE-PACKED CONTEXT]`n" + ($chunks -join "`n`n")
            }
        }
        if ($VerifyCmd) {
            $fullBody += "`n`n[VERIFY COMMAND]`n$VerifyCmd"
        }
        Invoke-McpTool -Port $cfg.Port -Token $cfg.Token -ToolName "bridge_post_task" -Arguments @{
            to    = $To
            title = $Title
            body  = $fullBody
        }
    }
    "close" {
        if (-not $Id) { throw "-Id la bat buoc cho Action=close" }
        Invoke-McpTool -Port $cfg.Port -Token $cfg.Token -ToolName "bridge_close_task" -Arguments @{
            id = $Id
        }
    }
}

$result | ConvertTo-Json -Depth 8
