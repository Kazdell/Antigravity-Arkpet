---
trigger: glob
glob: "**/*.{rs,c,h}"
---

# BACKEND & SYSTEMS HARD GATES (Antigravity ArkPet — Rust + Win32 + Spine C FFI)

> **Precedence**: Narrow Win32/Spine/Cargo rules below + on-demand skills (`create`, `debug`, `test`, `memory-safety-patterns`, `document`) keep `always_on` context lean.

1. **Clean Control Flow & Zero-Cost Discipline**: Ban inline deep paths inside functions (import at top). Use guard clauses upfront, flat happy paths, and avoid `String`/`.clone()` when `&str`/`&[u8]` suffices. NEVER delete wildcard/fallback enum guards (`_ =>`).
2. **Win32 & Spine 3.8 C FFI Safety**:
   - Pair every Win32 GDI/Icon/DIB/HWND resource with deterministic cleanup (`Drop` or explicit release on `WM_DESTROY`); never leak `HDC`/`HBITMAP`/`HICON` inside render loops.
   - Guard raw pointer/slice boundaries across `spine38_native.c` FFI (`usize`/bounds checked before cast; never cast unchecked signed `int` sizes like `stb_image`).
   - Use `std::ptr::without_provenance::<u16>(id)` for integer `MAKEINTRESOURCEW` IDs (never `std::ptr::dangling::<u16>()`).
3. **Boundary Security & Concurrency**: Validate ONCE at IPC (`bridges/ipc.rs`), MCP (`bridges/mcp_server/`), and Workspace path (`core/assistant/workspaces.rs`) boundaries with constant-time token compare and bounded line/body reads. Never hold mutex locks across blocking I/O or UI repaint loops.
4. **Stack Idioms (`/customize-stack`)**:
   - Fast lint/check (1x at `D:\DesktopPet\rust-pet`): `cargo clippy --all-targets -- -D warnings`
   - Scoped tests: `cargo test <filter> -- --test-threads=4`
   - Release binary (non-elevated): `cargo build --release --target-dir ".\target\user"` (check `rust-pet.exe` not running first).
