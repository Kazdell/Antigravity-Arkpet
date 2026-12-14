# Antigravity ArkPet

Windows desktop pet and Antigravity IDE companion featuring Arknights characters rendered with native **Spine 3.8**.

## Features

- **Native Spine 3.8 Rendering**: Smooth 60 FPS skeletal animation (`idle`, `move`, `work`, `interact`, `sleep`, plus `grab`/`fall` poses).
- **Desktop Physics & Companions**: Multi-monitor roaming, window-top perching, fullscreen auto-hide, and up to 3 companion pets.
- **IDE & AI Integration**: Live Quota / Context / Cache HUD, Quick Chat, command approval card, and a built-in MCP Server (Streamable HTTP, OAuth 2.1 PKCE, Tailscale/Cloudflare tunnel).

## Project Structure

```text
├── rust-pet\            # Core desktop pet application (Rust + native Spine 3.8)
├── app\                 # Antigravity IDE bridge & localization
└── rig-data\            # Spine 3.8 models, poses, and local runtime state
```

## Build & Run

```powershell
Set-Location "D:\DesktopPet\rust-pet"
cargo test
cargo build --release
.\target\release\rust-pet.exe
```

## References

- [isHarryh/Ark-Pets](https://github.com/isHarryh/Ark-Pets) — Original ArkPets project that inspired this desktop pet.
- [isHarryh/Ark-Models](https://github.com/isHarryh/Ark-Models) — Arknights Spine 3.8 model catalog and assets.
