---
name: create
description: "Layered feature implementation, Win32 UI invariants & compile verify."
---

# /create — Clean-Room Implementation (Karpathy / YAGNI)

1. **Protocol / State / Data**: Khai báo struct, schema hoặc settings patch đúng kiểu.
2. **Storage / FFI / Boundary**: Validate dữ liệu **1 lần duy nhất tại biên** (IPC/MCP/workspace/FFI bounds).
3. **Core Logic**: Viết idiomatic Rust; tái sử dụng helper sẵn có; tách pure functions cho logic tính toán để dễ test.
4. **Win32 UI & Catalog Rules (`Antigravity ArkPet`)**:
   - App chính (`StudioWindow`) dùng `WS_EX_APPWINDOW` + `WS_POPUP | WS_CLIPCHILDREN | WS_MINIMIZEBOX | WS_SYSMENU` + check `IsIconic(hwnd) != 0` trước `SW_RESTORE`; `WS_EX_TOOLWINDOW` chỉ dành cho popup (`TrayMenu`, `QuickChat`, `ApprovalCard`).
   - Cập nhật `app.ico`/`logo.svg` phải render PNG 256px xem bằng `read_file` trước (giữ silhouette sạch), nhúng resource ID `1` qua `build.rs` + `WM_SETICON`.
   - Tên nhân vật UI/MCP resolve qua `find_catalog_entry` (`safe_key` `#`↔`_`); giữ Tray/Studio gọn theo QOL thực tế.
5. **Swarm & 1x Compile**: Nếu sửa `> 5` files, điều phối qua `/orchestrate` (`swarm`, `workspace: "share"`, `Gemini 4 Hydrogen (Medium)`); kết thúc bằng `cargo clippy --all-targets -- -D warnings` (release build dùng `--target-dir ".\target\user"` sau khi check `rust-pet.exe` không chạy).
