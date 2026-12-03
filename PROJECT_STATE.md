# Triangle — Project State Snapshot

**Milestone:** Zero-Hash Instant Mounting, Asset Library, Velocity Momentum Scroll, Instant Shutdown & Android TV (`triangle-core`, `triangle-desktop`, `triangle-ffi`, `triangle-android`, `triangle-tv`)  
**Status:** Complete & Verified  
**Date:** 2026-12-02  

---

## 1. Completed Folder Tree

```text
E:\AI pro\Triangle\
├── GEMINI.md
├── PROJECT_STATE.md
├── .gitignore
├── Cargo.toml                  # Workspace root (resolver = "3", edition = "2024")
├── Assets\
│   ├── Triangle-icon.png       # App branding icon (embedded in Windows .ico/.exe, Android & TV)
│   └── Triangle.png            # Reference dark UI visual
├── scripts\
│   ├── env.ps1                 # Configures RUSTUP_HOME, CARGO_HOME, AWS_LC_SYS_PREBUILT_NASM, PATH
│   ├── package-windows.ps1     # Downloads/caches libmpv-2.dll, builds --release, assembles dist\Triangle-win64\
│   ├── build-android.ps1       # Ensures aarch64-linux-android target, JDK 17, Gradle 8.10.2, builds libtriangle_ffi.so & APK
│   └── build-tv.ps1            # Ensures aarch64 + armv7 targets, cross-compiles & strips both ABIs, builds triangle-tv.apk
├── triangle-core\
│   ├── Cargo.toml
│   └── src\
│       ├── lib.rs              # TriangleNode facade, zero-hash instant mounting, thumbnail RPCs, 150ms bounded shutdown
│       ├── error.rs            # TriangleError enum (thiserror)
│       ├── discovery.rs        # mDNS (_triangle._tcp.local.) + LAN UDP presence beacon (port 45891), 80ms bounded shutdown
│       ├── catalog.rs          # Video-only MediaItem, Axum /catalog, /thumb/{infohash}, GET/HEAD /raw/{id} Range seeder
│       ├── swarm.rs            # LAN-only librqbit Session, RamRingStorage, ReadOnlySourceStorage
│       └── bridge.rs           # 127.0.0.1:<ephemeral> HTTP Range bridge (GET/HEAD /stream/{infohash}, 50ms bounded shutdown)
├── triangle-cli\
│   ├── Cargo.toml
│   └── src\
│       └── main.rs             # CLI test harness (share, discover, self-test)
├── triangle-desktop\
│   ├── Cargo.toml              # eframe/egui (glow), egui_glow, rfd, image, libloading (+ build-dep image for .ico)
│   ├── build.rs                # Generates multi-res .ico from Assets/Triangle-icon.png and embeds Windows PE resource
│   ├── tests\
│   │   └── stress_playback.rs  # Optional local libmpv-2.dll + Stress_test integration suite (ignored by default)
│   └── src\
│       ├── main.rs             # GUI entry point
│       ├── lib.rs              # Window icon (Assets/Triangle-icon.png) and eframe::run_native launcher
│       ├── config.rs           # Portable config.json next to exe (default_resolution, ram cap, video MIME inference)
│       ├── library.rs          # Portable library.json AssetLibrary (atomic save, metadata fingerprinting, folder & opt-out rules)
│       ├── theme.rs            # Borderless #0F0F0F dark palette (#0F0F0F canvas/sidebar/topbar, #181818 cards, #1B7A2B green)
│       ├── app.rs              # Background Tokio runtime thread, resizable sidebar, Settings (General/Library), velocity scroll, MMB/Extra1/2 controls, <150ms exit
│       ├── mpv_ffi.rs          # Dynamic C-API loader for adjacent libmpv-2.dll (libloading)
│       └── video_player.rs     # mpv_render_context OpenGL FBO, live hwdec auto-copy/auto-safe resolution switching, queue & seekbar
├── triangle-ffi\
│   ├── Cargo.toml              # cdylib ("triangle_ffi"), jni 0.21, tokio, serde_json
│   └── src\
│       └── lib.rs              # JNI entry points for com.triangle.app.ffi.TriangleNative
├── dist\                       # Gitignored portable output (dist\Triangle-win64\, dist\Triangle-android\, dist\Triangle-tv\)
├── triangle-android\
│   ├── settings.gradle.kts
│   ├── build.gradle.kts
│   ├── gradle.properties
│   └── app\
│       ├── build.gradle.kts    # compileSdk 35, minSdk 24, targetSdk 35, arm64-v8a, Compose M3, Media3
│       └── src\main\
│           ├── AndroidManifest.xml          # WAKE_LOCK, REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, foregroundServiceType="dataSync"
│           ├── jniLibs\arm64-v8a\
│           │   └── libtriangle_ffi.so
│           ├── res\
│           │   ├── xml\network_security_config.xml
│           │   └── values\{strings.xml, themes.xml}
│           └── java\com\triangle\app\
│               ├── MainActivity.kt          # Foreground service bind, SAF picker, battery optimization exemption prompt
│               ├── ffi\{TriangleNative.kt, TriangleModels.kt}
│               ├── service\TriangleService.kt # START_STICKY, PARTIAL_WAKE_LOCK, WifiLock, MulticastLock, reconnect recovery
│               └── ui\{Theme.kt, TriangleScreen.kt, VideoPlayerSheet.kt}
└── triangle-tv\
    ├── settings.gradle.kts
    ├── build.gradle.kts        # AGP 8.7.2, Kotlin 2.0.21 (zero Jetpack Compose)
    ├── gradle.properties
    └── app\
        ├── build.gradle.kts    # namespace/applicationId "com.triangle.tv", minSdk 24, targetSdk 35, armeabi-v7a + arm64-v8a
        └── src\main\
            ├── AndroidManifest.xml          # Leanback + non-touchscreen features, LEANBACK_LAUNCHER, no FGS/storage perms
            ├── jniLibs\                     # Gitignored stripped arm64-v8a & armeabi-v7a libtriangle_ffi.so
            ├── res\
            │   ├── drawable-nodpi\triangle_logo.png
            │   ├── drawable-xhdpi\tv_banner.png
            │   ├── drawable\                # tv_icon, focusable card/peer/button/chip selectors, pills
            │   ├── layout\                  # activity_main, item_peer, item_media_card, dialog_settings
            │   ├── values\                  # colors, strings, styles (Theme.TriangleTv)
            │   └── xml\network_security_config.xml
            └── java\com\triangle\
                ├── app\ffi\                 # Reuses Java_com_triangle_app_ffi_TriangleNative_* (leech-only subset)
                └── tv\
                    ├── TriangleTvEngine.kt  # Foreground-only TriangleNode lifecycle, MulticastLock/WifiLock, 16-24 MiB cap
                    ├── TvAdapters.kt        # ListAdapter + DiffUtil + stable IDs + 1.03x focus scale animation
                    ├── TvPlayerController.kt# Media3 ExoPlayer (2.5s/8s/12MiB RAM-only) + RGB_565 downsampled ImageView
                    └── MainActivity.kt      # 2-screen Home/Player flow, focus restore, Settings dialog, D-pad dispatchKeyEvent
```

### Toolchain & Cache Location
All Rust toolchains, Cargo caches, and native runtime DLLs reside strictly inside `E:\AI pro\Projects_requirements`:
- `RUSTUP_HOME = E:\AI pro\Projects_requirements\rustup` (`stable-x86_64-pc-windows-gnullvm`, `rustc 1.100.1`, `clippy 0.1.100`, `rustfmt`; targets: `x86_64-pc-windows-gnullvm`, `aarch64-linux-android`, `armv7-linux-androideabi`)
- `CARGO_HOME = E:\AI pro\Projects_requirements\cargo`
- `JAVA_HOME = E:\AI pro\Projects_requirements\jdk` (Eclipse Temurin JDK 17)
- `GRADLE_USER_HOME = E:\AI pro\Projects_requirements\gradle` (Gradle `8.10.2` in `E:\AI pro\Projects_requirements\gradle-dist\gradle-8.10.2`)
- `ANDROID_HOME = E:\AI pro\Projects_requirements\android-sdk` (Platform `android-35`, NDK `28.2.13676358`, CMake `3.31.6`)
- `libmpv-2.dll`: `E:\AI pro\Projects_requirements\libmpv\libmpv-2.dll`

---

## 2. Current Architecture & Recent Milestones

### Core & Networking (`triangle-core`)
- **Zero-Hash Instant Mounting & Direct HTTP Range Seeding (`lib.rs`, `catalog.rs`, `bridge.rs`):**
  - `TriangleNode::share_local_file` computes a fast deterministic 40-hex ID (`compute_instant_media_id` from file size, modified timestamp, canonical path/fd, and title) and registers a `RawMediaSource` on `/raw/{id}` (`GET`/`HEAD` with RFC 9110 `Range` support using positioned `pread`/`seek_read` for concurrent SAF `/proc/self/fd/<fd>` safety), enabling instant catalog visibility without hashing multi-GiB files upfront.
  - Strictly **video-only** catalog validation (`is_supported_video_path`, `is_supported_video_mime`, `validate_video_share_input`) supporting full VLC/FFmpeg container extensions (`.mp4`, `.mkv`, `.webm`, `.avi`, `.mov`, `.ts`, `.m4v`, `.flv`, `.wmv`, etc.) while rejecting images.
  - Local HTTP bridge (`127.0.0.1:<ephemeral>`, `GET`/`HEAD /stream/{infohash}`) supports both direct-raw proxy streaming and `librqbit` BitTorrent swarming (`RamRingStorage` + `ReadOnlySourceStorage`) with `TCP_NODELAY`.
  - Thumbnail endpoint (`GET /thumb/{infohash}`) serves cached JPEG thumbnails capped at 64 entries and supports lazy `ThumbnailProvider` callbacks.
- **Dual LAN Discovery (`discovery.rs`):**
  - Combines mDNS (`_triangle._tcp.local.`) with a periodic LAN-only UDP presence beacon (`TRIANGLE_BEACON_PORT = 45891`, limited + subnet broadcasts), IP tier merging (`merge_peer_info` preserving LAN IPv4 + `bt_port` across `fe80::` / APIPA updates), and stale peer pruning/recovery (`recently_removed_peers` + `restore_peer`).
- **Bounded Non-Blocking Teardown (`lib.rs`, `discovery.rs`, `catalog.rs`, `bridge.rs`):**
  - `DiscoveryService::shutdown` aborts beacon/browse/maintenance tasks and bounds `mdns-sd` teardown to `80ms` (`Condvar::wait_timeout_while`); `CatalogServer::shutdown` and `HttpBridge::shutdown` abort after `50ms`; `TriangleNode::shutdown` runs discovery, catalog, bridge, and swarm teardown concurrently within a `150ms` `tokio::time::timeout`.

### Desktop Client (`triangle-desktop`)
- **Visual Theme & Layout (`theme.rs`, `app.rs`, `build.rs`):**
  - Borderless `#0F0F0F` dark canvas/sidebar/topbar with `#181818` media cards and `#1B7A2B` active green accents; embedded Windows `.ico` PE resource generated from `Assets/Triangle-icon.png` in `build.rs`.
  - Resizable left sidebar (`sidebar_width` persisted in `config.json`), compact `On Stream` list, and cleaned-up Settings modal with `General` and `Library` tabs.
- **Portable Asset Library (`library.rs`):**
  - Persists `library.json` beside the executable via atomic temp-file writes, fast metadata fingerprinting (`size` + `modified_unix`), folder `enabled` and `recursive` toggles, and per-file `excluded` opt-out rules.
- **Input, Scroll Physics & Background Runtime (`app.rs`):**
  - Runs networking/mDNS/catalog polling on an independent `"triangle-backend"` OS thread so minimizing the window never drops LAN connections.
  - Velocity + friction free-spin momentum scrolling on the Home grid (`scroll_offset_y`, `scroll_velocity_y`, `last_wheel_time`, `180ms` same-direction flick ramp up to `2.2x`, instant reverse braking, `-4.8 * dt` exponential decay), browser-style MMB autoscroll, right-click context menus, and Logitech G102 `Extra1`/`Extra2` mouse navigation.
  - `on_exit` persists `config.json`, stops `video_player`, signals `UiCommand::Shutdown`, bounds Tokio runtime teardown via `rt.shutdown_timeout(100ms)`, and waits at most `150ms` for clean exit.
- **Video Player & Live Resolution Switching (`video_player.rs`, `mpv_ffi.rs`):**
  - RAM-only `libmpv` OpenGL FBO renderer (`cache=yes`, `cache-on-disk=no`, `demuxer-max-bytes=16MiB`, `demuxer-readahead-secs=10`).
  - Live resolution switching (`Original`, `360p`, `720p`, `1080p`, `4K 30fps`, `4K 60fps`) clamps to source height without upscaling and dynamically switches `hwdec` (`"auto-safe"` for `Original`, `"auto-copy"` before applying CPU `scale`/`lavfi` filters) and resets cleanly across track transitions.

### Android Phone & TV Clients (`triangle-android`, `triangle-tv`, `triangle-ffi`)
- **Phone App (`triangle-android`):**
  - Video-only Compose M3 + Media3 client (`sharing_enabled` toggle, SAF picker, `VideoPlayerSheet.kt`) backed by `TriangleService` (`START_STICKY`, `PARTIAL_WAKE_LOCK`, `WifiLock`, `MulticastLock`, `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`, and `ConnectivityManager.NetworkCallback` Wi-Fi recovery even after peer count drops to `0` while locked).
  - Wi-Fi ADB deployment supported via `adb.exe` (`E:\AI pro\Projects_requirements\android-sdk\platform-tools\adb.exe`) to `I2302`.
- **Android TV Client (`triangle-tv`):**
  - Lightweight View-based (`RecyclerView` + Media3 `PlayerView`, zero Compose) leech-only client (`sharing_enabled = false`, `16–24 MiB` `RamRingCache` cap, `DefaultLoadControl` `2.5s`/`8s`/`12 MiB` cap) supporting both `armeabi-v7a` and `arm64-v8a` via `.\scripts\build-tv.ps1` and full D-pad remote controls.

---

## 3. Public `TriangleNode` Methods (`triangle-core`)

- `TriangleNode::start(config: NodeConfig) -> Result<Self, TriangleError>`
- `TriangleNode::shutdown(&self) -> Result<(), TriangleError>`
- `TriangleNode::node_id(&self) -> String`
- `TriangleNode::device_name(&self) -> String`
- `TriangleNode::catalog_port(&self) -> u16`
- `TriangleNode::bridge_port(&self) -> u16`
- `TriangleNode::bt_listen_port(&self) -> u16`
- `TriangleNode::is_sharing_enabled(&self) -> bool`
- `TriangleNode::set_sharing_enabled(&self, enabled: bool) -> Result<(), TriangleError>`
- `TriangleNode::share_local_file(&self, file_path: String, title: Option<String>, media_type: MediaType, mime_type: Option<String>) -> Result<MediaItem, TriangleError>`
- `TriangleNode::unshare_media(&self, infohash: String) -> Result<(), TriangleError>`
- `TriangleNode::set_thumbnail(&self, infohash: String, jpeg_bytes: Vec<u8>)`
- `TriangleNode::set_media_duration(&self, infohash: String, duration_secs: u64)`
- `TriangleNode::get_thumbnail(&self, infohash: &str) -> Option<Vec<u8>>`
- `TriangleNode::set_thumbnail_provider(&self, provider: Option<ThumbnailProvider>)`
- `TriangleNode::fetch_peer_thumbnail(&self, node_id: String, infohash: String) -> Result<Vec<u8>, TriangleError>`
- `TriangleNode::local_catalog(&self) -> Vec<MediaItem>`
- `TriangleNode::discovered_peers(&self) -> Vec<PeerInfo>`
- `TriangleNode::refresh_discovery(&self)`
- `TriangleNode::fetch_peer_catalog(&self, node_id: String) -> Result<Vec<MediaItem>, TriangleError>`
- `TriangleNode::fetch_catalog_from_addr(&self, host: String, catalog_port: u16) -> Result<(Vec<MediaItem>, Option<u16>), TriangleError>`
- `TriangleNode::prepare_stream(&self, item: MediaItem, peer_node_id: Option<String>) -> Result<String, TriangleError>`
- `TriangleNode::prepare_stream_with_peers(&self, item: MediaItem, peer_addrs: Vec<SocketAddr>) -> Result<String, TriangleError>`
- `TriangleNode::stop_stream(&self, infohash: String) -> Result<(), TriangleError>`
- `TriangleNode::stop_active_streams(&self) -> Result<(), TriangleError>`
- `TriangleNode::swarm_stats(&self, infohash: String) -> Result<SwarmStats, TriangleError>`
- `TriangleNode::active_receiver_infohashes(&self) -> Vec<String>`
- `TriangleNode::peak_ram_bytes(&self, infohash: &str) -> u64`

---

## 4. Verification Results

Verified with `. .\scripts\env.ps1`:
- `cargo check --workspace` — exited `0` (`triangle-core`, `triangle-cli`, `triangle-desktop`, `triangle-ffi`)
- `cargo clippy --workspace --all-targets -- -D warnings` — exited `0`
- `cargo test --workspace` — `18` passed (`triangle-core`) + `15` passed (`triangle-desktop`), `0` failed (`stress_test_all_videos_end_to_end` ignored)
- `.\scripts\package-windows.ps1` — exited `0`, assembling `E:\AI pro\Triangle\dist\Triangle-win64\triangle-desktop.exe`
- `.\scripts\build-tv.ps1` — exited `0`, assembling dual-ABI `E:\AI pro\Triangle\dist\Triangle-tv\triangle-tv.apk` (`27.83 MB` / `29181320` bytes)
