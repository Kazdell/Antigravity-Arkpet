# Phase A-Core (v0.8.17+): Zero-code MCP protocol smoke via @modelcontextprotocol/inspector CLI.
# Security rules:
# - Pass Bearer token strictly via $env:RUST_PET_MCP_TOKEN (cleared in finally, never persisted to mcp.json).
# - Loopback Host/Origin allowlist expects 127.0.0.1:37918; if routing via proxy (37919/7000), rewrite Host/Origin.
param(
    [string]$Endpoint = 'http://127.0.0.1:37918/mcp',
    [string]$InspectorVersion = '0.16.8',
    [switch]$KeepEnvToken
)
$ErrorActionPreference = 'Stop'

try {
    if (-not (Get-Command npx -ErrorAction SilentlyContinue)) {
        throw 'npx not found in PATH. Install Node.js LTS first.'
    }
    $token = $env:RUST_PET_MCP_TOKEN
    if ([string]::IsNullOrWhiteSpace($token)) {
        throw 'Set $env:RUST_PET_MCP_TOKEN before running smoke_mcp.ps1 (never hardcode tokens or store in mcp.json).'
    }
    Write-Host "[smoke_mcp] Target: $Endpoint (inspector@$InspectorVersion)"
    $headerArg = "Authorization: Bearer $token"
    & npx -y "@modelcontextprotocol/inspector@$InspectorVersion" --cli $Endpoint --transport http --header $headerArg --method tools/list --format json
    if ($LASTEXITCODE -ne 0) {
        throw "MCP inspector smoke failed with exit code $LASTEXITCODE"
    }
    Write-Host '[smoke_mcp] PASS'
} finally {
    if (-not $KeepEnvToken) {
        Remove-Item Env:RUST_PET_MCP_TOKEN -ErrorAction SilentlyContinue
    }
}
