# Antigravity ArkPet

> **Language / Ngôn ngữ:** [English](#english) · [Tiếng Việt](#tiếng-việt)

---

<a id="english"></a>

## English

Windows desktop pet and Antigravity IDE companion featuring Arknights characters rendered with native **Spine 3.8**.

### Features

- **Native Spine 3.8 Rendering**: Smooth 60 FPS skeletal animation (`idle`, `move`, `work`, `interact`, `sleep`, plus `grab` / `fall` poses).
- **Desktop Physics & Companions**: Multi-monitor roaming, window-top perching, fullscreen auto-hide, and up to 3 companion pets.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, command approval card, and a built-in MCP Server (Streamable HTTP, OAuth 2.1 PKCE, Tailscale/Cloudflare tunnel) *(Still in Development)*.

### Project Structure

```text
├── rust-pet\            # Core desktop pet application (Rust + native Spine 3.8)
├── app\                 # Localization & Antigravity IDE bridge scripts (Still in Development)
└── rig-data\            # Spine 3.8 model catalog, poses, cache & local runtime state
```

### Installation & Setup

#### Option A — Prebuilt Release `v0.4` *(Coming Soon)*

> Release `v0.4` will be published on the repository **Releases** page.

1. Download the `v0.4` Windows `.zip` archive from **Releases** and extract it to any folder (keep `rust-pet.exe` in the same folder tree as `app\` and `rig-data\`).
2. Run `rust-pet.exe`.
3. Left-click the tray icon or open **Studio** from the pet menu to switch characters, add companions, or import custom Spine 3.8 bundles.

#### Option B — Build from Source (Windows 10 / 11)

**Prerequisites**
- [Rust toolchain](https://rustup.rs/) (`stable-x86_64-pc-windows-msvc`)
- Visual Studio Build Tools with **Desktop development with C++** (needed to compile bundled `spine-c`)
- *(Optional, for experimental IDE hooks only)* [Node.js](https://nodejs.org/)

**Steps**

```powershell
git clone https://github.com/Kazdell/Antigravity-Arkpet.git
Set-Location ".\Antigravity-Arkpet\rust-pet"

# Run unit tests and build release binary
cargo test
cargo build --release
```

**Adding Spine 3.8 Models**

The Git repository includes catalog metadata (`rig-data\ark-models\models_data.json`), while model binaries in `rig-data\ark-models\cache\` are gitignored to keep the repo lightweight:
- Place downloaded Spine 3.8 model folders (`.skel`, `.atlas`, `.png` from [isHarryh/Ark-Models](https://github.com/isHarryh/Ark-Models)) into `rig-data\ark-models\cache\<model_key>\`, **or**
- Launch `rust-pet.exe` and import your own Spine 3.8 character bundle inside **Studio**.

**Launch & CLI Flags**

```powershell
# Normal launch (binary auto-detects rig-data\ and app\ up to 5 parent folders)
.\target\release\rust-pet.exe

# Optional flags
.\target\release\rust-pet.exe --model 002_amiya   # Start with a specific cached model key
.\target\release\rust-pet.exe --allow-multi       # Allow multiple instances
.\target\release\rust-pet.exe --quit              # Gracefully close running instance
```

### Guide for AI Coding Assistants (Auto-Install Checklist)

If you give this repository to an AI assistant (Antigravity, Claude Code, Cursor, etc.) and ask it to install the app for you, the agent can follow this exact checklist:

1. **Verify environment**: Check Windows OS, `cargo --version`, `rustc --version`, and MSVC C++ build tools (`cl.exe` or VS Build Tools). If missing, install `rustup` MSVC target or stop and tell the user which prerequisite is missing.
2. **Clone & build**:
   ```powershell
   git clone https://github.com/Kazdell/Antigravity-Arkpet.git
   Set-Location "<repo>\rust-pet"
   cargo test
   cargo build --release
   ```
3. **Verify directory layout**: Confirm `<repo>\rust-pet\target\release\rust-pet.exe` (or copy `rust-pet.exe` to `<repo>\rust-pet.exe`), `<repo>\app\i18n\`, and `<repo>\rig-data\spine\custom_poses.json` all exist under the same root.
4. **Verify Spine 3.8 models**: Check whether `<repo>\rig-data\ark-models\cache\` already has at least one `<model_key>` folder containing `.skel`, `.atlas`, and `.png`. If empty, either fetch a starter Spine 3.8 model (e.g. `2013_cerber` or `002_amiya`) from `isHarryh/Ark-Models` into `<repo>\rig-data\ark-models\cache\<model_key>\` (if authorized/requested by the user) or guide the user to import a Spine 3.8 bundle in Studio.
5. **Run & verify**: Launch `rust-pet.exe` detached (`Start-Process`), verify the process starts without panic (`rig-data\runtime\rust-pet-panic.log` does not appear), and inform the user how to open **Studio** from the system tray icon.
6. **Optional *(Still in Development)***: Do **not** wire `app\hooks.json` or the built-in MCP Server / tunnel unless the user explicitly asks to test IDE integration.

---

<a id="tiếng-việt"></a>

## Tiếng Việt

Thú cưng desktop trên Windows và trợ lý đồng hành cho Antigravity IDE với nhân vật Arknights dựng bằng **Spine 3.8** gốc.

### Tính năng

- **Render Spine 3.8 gốc**: Chuyển động xương mượt 60 FPS (`idle`, `move`, `work`, `interact`, `sleep`, cùng tư thế `grab` / `fall`).
- **Vật lý Desktop & Companion**: Di chuyển đa màn hình, đậu trên thanh tiêu đề cửa sổ, tự ẩn khi toàn màn hình, hỗ trợ tối đa 3 pet phụ.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, command approval card, and a built-in MCP Server (Streamable HTTP, OAuth 2.1 PKCE, Tailscale/Cloudflare tunnel) *(Still in Development / Đang phát triển)*.

### Cấu trúc dự án

```text
├── rust-pet\            # Ứng dụng desktop pet chính (Rust + Spine 3.8 gốc)
├── app\                 # Bản địa hóa & script cầu nối Antigravity IDE (Đang phát triển)
└── rig-data\            # Catalog model Spine 3.8, poses, cache & dữ liệu chạy cục bộ
```

### Hướng dẫn cài đặt

#### Cách 1 — Dùng bản Release `v0.4` *(Sắp phát hành)*

> Bản cài đặt đóng gói sẵn `v0.4` sẽ được đăng tại mục **Releases** của repository.

1. Tải file `.zip` bản `v0.4` cho Windows tại **Releases** và giải nén vào một thư mục bất kỳ (giữ nguyên `rust-pet.exe` cùng cấp với thư mục `app\` và `rig-data\`).
2. Chạy file `rust-pet.exe`.
3. Nhấn biểu tượng ở khay hệ thống (System Tray) hoặc mở **Studio** từ menu của pet để đổi nhân vật, thêm pet phụ hoặc nhập gói Spine 3.8 tùy chỉnh.

#### Cách 2 — Tự build từ mã nguồn (Windows 10 / 11)

**Yêu cầu trước**
- [Rust toolchain](https://rustup.rs/) (`stable-x86_64-pc-windows-msvc`)
- Visual Studio Build Tools kèm gói **Desktop development with C++** (để biên dịch thư viện `spine-c`)
- *(Tùy chọn, chỉ cần nếu thử nghiệm IDE hooks)* [Node.js](https://nodejs.org/)

**Các bước build**

```powershell
git clone https://github.com/Kazdell/Antigravity-Arkpet.git
Set-Location ".\Antigravity-Arkpet\rust-pet"

# Chạy unit test và build bản release
cargo test
cargo build --release
```

**Thêm model Spine 3.8**

Repo Git đã có sẵn dữ liệu danh mục (`rig-data\ark-models\models_data.json`), còn file model nặng trong `rig-data\ark-models\cache\` được bỏ qua để giữ repo nhẹ:
- Đặt các thư mục model Spine 3.8 (`.skel`, `.atlas`, `.png` từ [isHarryh/Ark-Models](https://github.com/isHarryh/Ark-Models)) vào `rig-data\ark-models\cache\<model_key>\`, **hoặc**
- Mở `rust-pet.exe` rồi nhập trực tiếp bộ Spine 3.8 của bạn trong **Studio**.

**Chạy ứng dụng & tham số dòng lệnh**

```powershell
# Chạy bình thường (file exe tự tìm rig-data\ và app\ ngược lên tối đa 5 cấp thư mục)
.\target\release\rust-pet.exe

# Tham số tùy chọn
.\target\release\rust-pet.exe --model 002_amiya   # Mở sẵn với model key cụ thể trong cache
.\target\release\rust-pet.exe --allow-multi       # Cho phép chạy nhiều cửa sổ cùng lúc
.\target\release\rust-pet.exe --quit              # Đóng instance đang chạy
```

### Hướng dẫn dành cho AI Agent (Khi người dùng nhờ AI cài hộ)

Nếu bạn đưa repository này cho một AI Agent (Antigravity, Claude Code, Cursor, v.v.) và nhờ cài đặt giúp, AI Agent có thể thực hiện đúng quy trình sau:

1. **Kiểm tra môi trường**: Xác nhận đang ở trên Windows, kiểm tra `cargo --version`, `rustc --version` và trình biên dịch MSVC (`cl.exe` / VS Build Tools). Nếu thiếu, cài `rustup` hoặc báo rõ thành phần còn thiếu cho người dùng.
2. **Clone & build**:
   ```powershell
   git clone https://github.com/Kazdell/Antigravity-Arkpet.git
   Set-Location "<repo>\rust-pet"
   cargo test
   cargo build --release
   ```
3. **Kiểm tra cấu trúc thư mục**: Đảm bảo `<repo>\rust-pet\target\release\rust-pet.exe` (hoặc copy `rust-pet.exe` ra `<repo>\rust-pet.exe`), `<repo>\app\i18n\` và `<repo>\rig-data\spine\custom_poses.json` nằm đúng trong cùng thư mục gốc.
4. **Kiểm tra model Spine 3.8**: Kiểm tra `<repo>\rig-data\ark-models\cache\` đã có ít nhất 1 thư mục `<model_key>` chứa đủ `.skel`, `.atlas`, `.png` hay chưa. Nếu trống, tải một model Spine 3.8 mẫu (ví dụ `2013_cerber` hoặc `002_amiya`) từ `isHarryh/Ark-Models` vào `<repo>\rig-data\ark-models\cache\<model_key>\` (khi được người dùng đồng ý) hoặc hướng dẫn người dùng import trong Studio.
5. **Chạy thử & kiểm tra lỗi**: Khởi chạy `rust-pet.exe` (`Start-Process`), kiểm tra tiến trình chạy ổn định và không phát sinh `rig-data\runtime\rust-pet-panic.log`, sau đó hướng dẫn người dùng mở **Studio** từ System Tray.
6. **Phần đang phát triển *(Still in Development)***: **Không** tự ý cấu hình `app\hooks.json` hay MCP Server / tunnel trừ khi người dùng yêu cầu rõ muốn thử nghiệm tích hợp IDE.

---

## References / Tham khảo

- [isHarryh/Ark-Pets](https://github.com/isHarryh/Ark-Pets) — Original ArkPets project that inspired this desktop pet.
- [isHarryh/Ark-Models](https://github.com/isHarryh/Ark-Models) — Arknights Spine 3.8 model catalog and assets.
