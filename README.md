# Antigravity ArkPet

> **Language / Ngôn ngữ:** [English](#english) · [Tiếng Việt](#tiếng-việt)

---

<a id="english"></a>

## English

Windows desktop pet and Antigravity IDE companion featuring Arknights characters rendered with native **Spine 3.8**.

### Features

- **Native Spine 3.8 Rendering**: Smooth 60 FPS skeletal animation (`idle`, `move`, `work`, `interact`, `sleep`, plus `grab` / `fall` poses).
- **Desktop Physics & Companions**: Multi-monitor roaming, window-top perching, fullscreen auto-hide, and up to 5 companion pets with Persona & Squad Chemistry interactions.
- **PRTS Tactical UI v1.1**: 100% pure-Rust UI (`tiny_skia` + Win32 GDI) across Studio, Tray Menu, Quick Chat, Approval Card, Hover Dock and Desktop HUD, with crisp 1px borders, restrained Cyan accents and per-monitor DPI scaling.
- **711 Operators & Bosses**: Catalog with Persona archetypes and `SocialDirector`-driven Squad Chemistry between companions.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, command approval card, and a hardened built-in MCP Server (Streamable HTTP, OAuth 2.1 PKCE, Tailscale/Cloudflare tunnel, atomic file writes, protected paths) plus `PRTS-Dive` desktop control with a live interact HUD *(Still in Development)*.
- **Hot-swap deploy**: `scripts\deploy-release.ps1` quits the running pet, builds `--release` into `rust-pet\target\release`, optionally dumps Studio tabs (`-DumpTabsDir`) and relaunches.

### Installation (`v0.8.8` Release)

> Release `v0.8.8` will be published on the repository **Releases** page.

1. Download the `v0.8.8` Windows `.zip` archive from **Releases**.
2. Extract it to any folder (keep `rust-pet.exe` in the same folder tree as `app\` and `rig-data\`).
3. Double-click `rust-pet.exe` to start.
4. Right-click the pet or click the system tray icon to open **Studio** (switch characters, add companions, adjust scale/physics, or import custom Spine 3.8 models).

---

<a id="tiếng-việt"></a>

## Tiếng Việt

Thú cưng desktop trên Windows và trợ lý đồng hành cho Antigravity IDE với nhân vật Arknights dựng bằng **Spine 3.8** gốc.

### Tính năng

- **Render Spine 3.8 gốc**: Chuyển động xương mượt 60 FPS (`idle`, `move`, `work`, `interact`, `sleep`, cùng tư thế `grab` / `fall`).
- **Vật lý Desktop & Companion**: Di chuyển đa màn hình, đậu trên thanh tiêu đề cửa sổ, tự ẩn khi toàn màn hình, hỗ trợ tối đa 5 pet phụ kèm tương tác tính cách (Persona & Squad Chemistry).
- **Giao diện PRTS Tactical v1.1**: UI thuần Rust (`tiny_skia` + Win32 GDI) cho Studio, Tray Menu, Quick Chat, Approval Card, Hover Dock và HUD; viền 1px sắc nét, tiết chế màu Cyan, co giãn theo DPI từng màn hình.
- **711 Operator & Boss**: Kho nhân vật kèm Persona và Squad Chemistry do `SocialDirector` điều phối giữa các pet.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, command approval card và MCP Server tích hợp đã gia cố (Streamable HTTP, OAuth 2.1 PKCE, tunnel Tailscale/Cloudflare, ghi file nguyên tử, chặn đường dẫn nhạy cảm) cùng điều khiển desktop `PRTS-Dive` *(Đang phát triển)*.
- **Deploy nóng**: `scripts\deploy-release.ps1` đóng pet đang chạy, build `--release` vào `rust-pet\target\release`, tùy chọn xuất ảnh các tab (`-DumpTabsDir`) rồi bật lại.

### Hướng dẫn cài đặt (Bản Release `v0.8.8`)

> Bản cài đặt đóng gói sẵn `v0.8.8` sẽ được đăng tại mục **Releases** của repository.

1. Tải file `.zip` bản `v0.8.8` cho Windows tại mục **Releases**.
2. Giải nén vào một thư mục bất kỳ (giữ nguyên `rust-pet.exe` cùng cấu trúc thư mục `app\` và `rig-data\`).
3. Chạy `rust-pet.exe` để sử dụng.
4. Nhấn chuột phải vào pet hoặc nhấn biểu tượng ở khay hệ thống (System Tray) để mở **Studio** (đổi nhân vật, thêm pet phụ, chỉnh kích thước/vật lý hoặc nhập thêm model Spine 3.8).

---

## References / Tham khảo

- [isHarryh/Ark-Pets](https://github.com/isHarryh/Ark-Pets) — Original ArkPets project that inspired this desktop pet.
- [isHarryh/Ark-Models](https://github.com/isHarryh/Ark-Models) — Arknights Spine 3.8 model catalog and assets.
