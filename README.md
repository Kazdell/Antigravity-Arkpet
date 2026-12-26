# Antigravity ArkPet

> **Language / Ngôn ngữ:** [English](#english) · [Tiếng Việt](#tiếng-việt)

---

<a id="english"></a>

## English

Windows desktop pet and Antigravity IDE companion featuring Arknights characters rendered with native **Spine 3.8**.

### Features

- **Native Spine 3.8 Rendering**: Smooth 60 FPS skeletal animation (`idle`, `move`, `work`, `interact`, `sleep`, plus `grab` / `fall` poses).
- **Desktop Physics & Companions**: Multi-monitor roaming, window-top perching, fullscreen auto-hide, and up to 5 companion pets with Persona & Squad Chemistry interactions.
- **PRTS Tactical UI**: Pure-Rust UI across Studio, Tray Menu, Quick Chat, Approval Card, Hover Dock, and Desktop HUD with crisp flat styling and per-monitor DPI scaling.
- **711 Operators & Bosses**: Catalog with Persona archetypes and Squad Chemistry interactions between companions.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, command approval card, built-in MCP Server (Streamable HTTP, Code Mode, OAuth, self-healing Tailscale/Cloudflare tunnels, safe workspace permissions), and `PRTS-Dive` desktop control *(Still in Development)*.
- **Hot-swap deploy**: `scripts\deploy-release.ps1` restarts the app with a fresh release build automatically.

### Installation (`v0.8.9` Release)

> Release `v0.8.9` will be published on the repository **Releases** page.

1. Download the `v0.8.9` Windows `.zip` archive from **Releases**.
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
- **Giao diện PRTS Tactical**: UI thuần Rust cho Studio, Tray Menu, Quick Chat, Approval Card, Hover Dock và Desktop HUD với phong cách phẳng sắc gọn và tự co giãn theo DPI từng màn hình.
- **711 Operator & Boss**: Kho nhân vật kèm tính cách (Persona) và tương tác Squad Chemistry giữa các pet.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, thẻ duyệt lệnh, MCP Server tích hợp (Streamable HTTP, Code Mode, OAuth, tunnel Tailscale/Cloudflare tự phục hồi, phân quyền workspace an toàn) và điều khiển desktop `PRTS-Dive` *(Đang phát triển)*.
- **Deploy nóng**: `scripts\deploy-release.ps1` tự động build bản release mới và khởi động lại ứng dụng.

### Hướng dẫn cài đặt (Bản Release `v0.8.9`)

> Bản cài đặt đóng gói sẵn `v0.8.9` sẽ được đăng tại mục **Releases** của repository.

1. Tải file `.zip` bản `v0.8.9` cho Windows tại mục **Releases**.
2. Giải nén vào một thư mục bất kỳ (giữ nguyên `rust-pet.exe` cùng cấu trúc thư mục `app\` và `rig-data\`).
3. Chạy `rust-pet.exe` để sử dụng.
4. Nhấn chuột phải vào pet hoặc nhấn biểu tượng ở khay hệ thống (System Tray) để mở **Studio** (đổi nhân vật, thêm pet phụ, chỉnh kích thước/vật lý hoặc nhập thêm model Spine 3.8).

---

## References / Tham khảo

- [isHarryh/Ark-Pets](https://github.com/isHarryh/Ark-Pets) — Original ArkPets project that inspired this desktop pet.
- [isHarryh/Ark-Models](https://github.com/isHarryh/Ark-Models) — Arknights Spine 3.8 model catalog and assets.
