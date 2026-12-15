---
trigger: model_decision
description: "Run Cargo clippy, unit tests, or Windows release builds for rust-pet."
---

# ON-DEMAND & SCOPED TESTING (rust-pet)

1. **On-Demand & Single-Verifier**: NEVER write/run unrequested full test suites while editing. Batch all related edits, then run 1 final verification in `D:\DesktopPet\rust-pet`.
2. **Standard Verification Commands**:
   - Lint: `cargo clippy --all-targets -- -D warnings`
   - Scoped / Suite tests: `cargo test <filter> -- --test-threads=4`
   - Non-elevated Release build: check `Get-Process rust-pet -ErrorAction SilentlyContinue` first (never overwrite a running exe), then `cargo build --release --target-dir ".\target\user"`.
3. **Realistic Tests & Lock Invariant**: Match real domain contracts (`CatalogVariant`, `workspaces`, `McpServer`); never relax assertions or remove tests to force `exit 0`.
4. **Cache & Log Cap**: Keep mid-session commands `<= 45s` (`> 60s` drops Prompt Cache) and cap output `<= 8.8 KB`.
