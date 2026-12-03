# Triangle — Project Rules

## Paths & Environment (Strict)
- **Project Root:** `E:\AI pro\Triangle`
- **Toolchains, SDKs & Downloads:** `E:\AI pro\Projects_requirements`
  - Always check `E:\AI pro\Projects_requirements` first for existing toolchains, SDKs, or dependencies before downloading anything.
  - If any tool, SDK, crate cache, or binary must be downloaded, place it **strictly inside `E:\AI pro\Projects_requirements`**. Never install or download dependencies outside this folder (e.g., avoid polluting `C:\Users\...`).
  - Configure environment variables (such as `CARGO_HOME`, `RUSTUP_HOME`, `ANDROID_HOME`, `GRADLE_USER_HOME`) to resolve inside `E:\AI pro\Projects_requirements` when running commands.

## Architecture
- **Project Name:** Triangle (LAN-only decentralized P2P media swarming & streaming mesh).
- **Monorepo Layout:**
  - `triangle-core/`: Shared Rust library (`librqbit` v9.1 for BitTorrent swarming/LSD, `tokio` async runtime, local HTTP Range bridge, mDNS LAN peer discovery).
  - `triangle-desktop/`: Portable Windows `.exe` (single self-contained folder, no installer, no Windows Registry writes).
  - `triangle-android/`: Native Kotlin Android `.apk` (Media3 / ExoPlayer frontend + JNI/UniFFI bindings to `triangle-core`).
- **Future Target (Do Not Implement Yet):** Lightweight leech-only Android TV client (1GB RAM cap). Keep `triangle-core` memory-configurable so this stays trivial later.

## Hard Invariants
- **LAN-Only:** Never connect to public DHT, public trackers, or external internet endpoints. Discovery is strictly local (mDNS + Local Service Discovery).
- **RAM-Only Playback:** Receivers must never write streamed media files to persistent disk storage. Use a bounded in-memory ring buffer.
- **Symmetric Nodes:** Every desktop and mobile node can toggle sharing (seeding) on/off independently while streaming from other peers.
- **Portable Windows Build:** All desktop configs and runtime libraries must resolve relative to the executable directory.

## Android Deployment
- **Always Install Over Wi-Fi ADB:** After building `triangle-android` (e.g., via `.\scripts\build-android.ps1`), check connected devices with `E:\AI pro\Projects_requirements\android-sdk\platform-tools\adb.exe devices -l` and automatically install `E:\AI pro\Triangle\dist\Triangle-android\triangle-android.apk` (`adb -s <wifi-target> install -r ...`) onto the user's phone (`I2302`, e.g., `10.66.38.158:5555`) when connected over Wi-Fi.