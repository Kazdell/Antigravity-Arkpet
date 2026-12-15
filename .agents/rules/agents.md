---
trigger: always_on
---

# DesktopPet Project Rules (Delta over Global AGENTS.md)

- **Code & Scan Scope**: Active source is `D:\DesktopPet\rust-pet\src` (`app/`, `bridges/`, `core/`, `ui/`) — note `core/` is active Rust code, NOT a frozen UI folder. NEVER recurse `D:\DesktopPet\rust-pet\target`, `D:\DesktopPet\rig-data\ark-models\cache` (`1,200+` dirs), or `node_modules`. Use `Get-ChildItem "<src>" -Filter "*.<ext>" -Recurse | Select-String "..."`; cap CLI output `<= 8.8 KB` and mid-session checks `<= 45s`.
- **Single-Exe Build Lock**: Check `Get-Process rust-pet -ErrorAction SilentlyContinue` before `cargo build --release --target-dir ".\target\user"` (never kill running app unprompted; never build into Admin-locked `target\release`).
- **Local Skills**: Use `gemini-bridge` (for Antigravity <-> Gemini Web MCP) and `create` (Win32 `StudioWindow` / `WM_SETICON` / `find_catalog_entry` invariants); inherit all other skills & rules from Global `~/.gemini/config/`.
