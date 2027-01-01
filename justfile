set shell := ["powershell.exe", "-NoProfile", "-Command"]

# Full local CI gate (fail-closed, zero LOC in release binary)
ci: loc-guard wide-guard clippy clippy-perf deny test-suite release-gate

loc-guard:
    $over = Get-ChildItem -Path rust-pet/src -Recurse -Filter '*.rs' | ForEach-Object { $n = (Get-Content $_.FullName).Count; if ($n -gt 800) { "$($_.FullName): $n" } }; if ($over) { $over; exit 1 }; Write-Host 'OVER_800 = 0 OK'

wide-guard:
    $wide = Get-ChildItem -Path rust-pet/src -Recurse -Directory | ForEach-Object { $c = (Get-ChildItem $_.FullName -File -Filter '*.rs').Count; if ($c -gt 15) { "$($_.FullName): $c" } }; if ($wide) { $wide; exit 1 }; Write-Host 'WIDE_15 = 0 OK'

clippy:
    Push-Location rust-pet; try { cargo clippy --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } } finally { Pop-Location }

clippy-perf:
    Push-Location rust-pet; try { cargo clippy --all-targets --features perf_probe -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } } finally { Pop-Location }

deny:
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) { Push-Location rust-pet; try { cargo deny check; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } } finally { Pop-Location } } else { Write-Host '[SKIP] cargo-deny not installed (install: cargo install --locked cargo-deny)' }

test-suite:
    Push-Location rust-pet; try { if (Get-Command cargo-nextest -ErrorAction SilentlyContinue) { cargo nextest run --no-fail-fast; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; cargo test --doc; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } } else { cargo test --quiet; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } } } finally { Pop-Location }

release-gate:
    .\scripts\release-gate.ps1 -NoDeploy

smoke:
    .\scripts\smoke_mcp.ps1

chaos:
    .\scripts\chaos_soak_mcp.ps1
