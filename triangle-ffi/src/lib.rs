use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Once};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{JNI_FALSE, jboolean, jbyteArray, jlong, jstring};
use serde::{Deserialize, Serialize};
use triangle_core::{
    DEFAULT_RAM_BUFFER_BYTES, LogPlatform, MediaItem, MediaType, NodeConfig, PeerInfo, SwarmStats,
    TelemetryStore, TriangleNode,
};

static INIT_TRACING: Once = Once::new();

struct NodeHandle {
    runtime: tokio::runtime::Runtime,
    node: Arc<TriangleNode>,
    local_telemetry: Arc<TelemetryStore>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StartConfigDto {
    node_id: String,
    device_name: String,
    max_ram_buffer_bytes: u64,
    bt_listen_port: u16,
    catalog_port: u16,
    bridge_port: u16,
    sharing_enabled: bool,
}

impl Default for StartConfigDto {
    fn default() -> Self {
        Self {
            node_id: String::new(),
            device_name: "Android Node".to_owned(),
            max_ram_buffer_bytes: DEFAULT_RAM_BUFFER_BYTES,
            bt_listen_port: 0,
            catalog_port: 0,
            bridge_port: 0,
            sharing_enabled: true,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct NodeInfoDto {
    node_id: String,
    device_name: String,
    catalog_port: u16,
    bridge_port: u16,
    bt_listen_port: u16,
    sharing_enabled: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PeerInfoDto {
    node_id: String,
    device_name: String,
    host: String,
    catalog_port: u16,
    bt_port: Option<u16>,
    last_seen_epoch_ms: u64,
}

impl From<PeerInfo> for PeerInfoDto {
    fn from(p: PeerInfo) -> Self {
        Self {
            node_id: p.node_id,
            device_name: p.device_name,
            host: p.host,
            catalog_port: p.catalog_port,
            bt_port: p.bt_port,
            last_seen_epoch_ms: p.last_seen_epoch_ms,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SwarmStatsDto {
    infohash: String,
    downloaded_bytes: u64,
    uploaded_bytes: u64,
    ram_cached_bytes: u64,
    ram_capacity_bytes: u64,
    peer_count: u32,
    is_seeding: bool,
}

impl From<SwarmStats> for SwarmStatsDto {
    fn from(s: SwarmStats) -> Self {
        Self {
            infohash: s.infohash,
            downloaded_bytes: s.downloaded_bytes,
            uploaded_bytes: s.uploaded_bytes,
            ram_cached_bytes: s.ram_cached_bytes,
            ram_capacity_bytes: s.ram_capacity_bytes,
            peer_count: s.peer_count,
            is_seeding: s.is_seeding,
        }
    }
}

fn init_tracing() {
    INIT_TRACING.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .with_ansi(false)
            .try_init();
    });
}

fn throw_runtime_exception(env: &mut JNIEnv<'_>, message: &str) {
    let _ = env.throw_new("java/lang/RuntimeException", message);
}

fn read_required_string(env: &mut JNIEnv<'_>, input: &JString<'_>, name: &str) -> Result<String, String> {
    if input.is_null() {
        return Err(format!("{name} must not be null"));
    }
    env.get_string(input)
        .map(Into::into)
        .map_err(|e| format!("failed to read {name}: {e}"))
}

fn read_optional_string(env: &mut JNIEnv<'_>, input: &JString<'_>, name: &str) -> Result<Option<String>, String> {
    if input.is_null() {
        return Ok(None);
    }
    let s: String = env
        .get_string(input)
        .map(Into::into)
        .map_err(|e| format!("failed to read {name}: {e}"))?;
    if s.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(s))
    }
}

fn new_jstring(env: &mut JNIEnv<'_>, value: &str) -> jstring {
    match env.new_string(value) {
        Ok(s) => s.into_raw(),
        Err(e) => {
            throw_runtime_exception(env, &format!("failed to allocate Java string: {e}"));
            std::ptr::null_mut()
        }
    }
}

fn borrow_handle<'a>(handle: jlong) -> Result<&'a NodeHandle, String> {
    if handle == 0 {
        return Err("TriangleNode handle is null (0)".to_owned());
    }
    // SAFETY: `handle` was created by `Box::into_raw(Box::new(NodeHandle { .. }))` in `nativeStart`
    // and remains valid until `nativeShutdown` consumes it.
    Ok(unsafe { &*(handle as *const NodeHandle) })
}

fn run_jni_string<F>(env: &mut JNIEnv<'_>, f: F) -> jstring
where
    F: FnOnce(&mut JNIEnv<'_>) -> Result<String, String>,
{
    match catch_unwind(AssertUnwindSafe(|| f(env))) {
        Ok(Ok(s)) => new_jstring(env, &s),
        Ok(Err(err)) => {
            throw_runtime_exception(env, &err);
            std::ptr::null_mut()
        }
        Err(_) => {
            throw_runtime_exception(env, "panic inside triangle-ffi");
            std::ptr::null_mut()
        }
    }
}

fn run_jni_unit<F>(env: &mut JNIEnv<'_>, f: F)
where
    F: FnOnce(&mut JNIEnv<'_>) -> Result<(), String>,
{
    match catch_unwind(AssertUnwindSafe(|| f(env))) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => throw_runtime_exception(env, &err),
        Err(_) => throw_runtime_exception(env, "panic inside triangle-ffi"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeStart<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config_json: JString<'local>,
) -> jlong {
    init_tracing();
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<jlong, String> {
        let raw_json = read_optional_string(&mut env, &config_json, "configJson")?;
        let dto: StartConfigDto = match raw_json {
            Some(ref j) => serde_json::from_str(j).map_err(|e| format!("invalid configJson: {e}"))?,
            None => StartConfigDto::default(),
        };

        let config = NodeConfig {
            node_id: dto.node_id,
            device_name: dto.device_name,
            max_ram_buffer_bytes: dto.max_ram_buffer_bytes,
            bt_listen_port: dto.bt_listen_port,
            catalog_port: dto.catalog_port,
            bridge_port: dto.bridge_port,
            sharing_enabled: dto.sharing_enabled,
        };

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("failed to build Tokio runtime: {e}"))?;

        let node = runtime
            .block_on(TriangleNode::start(config))
            .map_err(|e| e.to_string())?;
        let local_telemetry = Arc::new(TelemetryStore::new(
            node.node_id(),
            node.device_name(),
            LogPlatform::Android,
        ));
        node.set_local_raw_telemetry(Some(Arc::clone(&local_telemetry)));

        let handle = Box::new(NodeHandle {
            runtime,
            node: Arc::new(node),
            local_telemetry,
        });
        Ok(Box::into_raw(handle) as jlong)
    }));

    match result {
        Ok(Ok(ptr)) => ptr,
        Ok(Err(err)) => {
            throw_runtime_exception(&mut env, &err);
            0
        }
        Err(_) => {
            throw_runtime_exception(&mut env, "panic inside nativeStart");
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeShutdown<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    if handle == 0 {
        return;
    }
    run_jni_unit(&mut env, |_| {
        // SAFETY: `handle` was allocated via `Box::into_raw` in `nativeStart` and is consumed once here.
        let boxed = unsafe { Box::from_raw(handle as *mut NodeHandle) };
        boxed
            .runtime
            .block_on(boxed.node.shutdown())
            .map_err(|e| e.to_string())?;
        drop(boxed);
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeNodeInfo<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    run_jni_string(&mut env, |_| {
        let h = borrow_handle(handle)?;
        let (catalog_port, bridge_port) = h.runtime.block_on(async {
            (h.node.catalog_port().await, h.node.bridge_port().await)
        });
        let dto = NodeInfoDto {
            node_id: h.node.node_id(),
            device_name: h.node.device_name(),
            catalog_port,
            bridge_port,
            bt_listen_port: h.node.bt_listen_port(),
            sharing_enabled: h.node.is_sharing_enabled(),
        };
        serde_json::to_string(&dto).map_err(|e| format!("failed to serialize node info: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeSetSharingEnabled<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    enabled: jboolean,
) {
    run_jni_unit(&mut env, |_| {
        let h = borrow_handle(handle)?;
        h.runtime
            .block_on(h.node.set_sharing_enabled(enabled != JNI_FALSE))
            .map_err(|e| e.to_string())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeShareLocalFile<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    file_path: JString<'local>,
    title: JString<'local>,
    media_type: JString<'local>,
    mime_type: JString<'local>,
) -> jstring {
    run_jni_string(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let file_path = read_required_string(env, &file_path, "filePath")?;
        let title = read_optional_string(env, &title, "title")?;
        let media_type_str = read_required_string(env, &media_type, "mediaType")?;
        let mime_type = read_optional_string(env, &mime_type, "mimeType")?;

        let parsed_type = match media_type_str.trim().to_ascii_lowercase().as_str() {
            "video" => MediaType::Video,
            other => return Err(format!("unsupported mediaType: {other}")),
        };

        let item = h
            .runtime
            .block_on(h.node.share_local_file(file_path, title, parsed_type, mime_type))
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&item).map_err(|e| format!("failed to serialize MediaItem: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeSetThumbnail<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    infohash: JString<'local>,
    jpeg_bytes: JByteArray<'local>,
) {
    run_jni_unit(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let infohash = read_required_string(env, &infohash, "infohash")?;
        if jpeg_bytes.is_null() {
            return Err("jpegBytes must not be null".to_owned());
        }
        let bytes = env
            .convert_byte_array(&jpeg_bytes)
            .map_err(|e| format!("failed to read jpegBytes: {e}"))?;
        h.node.set_thumbnail(infohash, bytes);
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeSetMediaDuration<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    infohash: JString<'local>,
    duration_secs: jlong,
) {
    run_jni_unit(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let infohash = read_required_string(env, &infohash, "infohash")?;
        if duration_secs > 0 {
            h.node.set_media_duration(infohash, duration_secs as u64);
        }
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeUnshareMedia<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    infohash: JString<'local>,
) {
    run_jni_unit(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let infohash = read_required_string(env, &infohash, "infohash")?;
        h.runtime
            .block_on(h.node.unshare_media(infohash))
            .map_err(|e| e.to_string())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeLocalCatalog<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    run_jni_string(&mut env, |_| {
        let h = borrow_handle(handle)?;
        let items = h.node.local_catalog();
        serde_json::to_string(&items).map_err(|e| format!("failed to serialize local catalog: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeDiscoveredPeers<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    run_jni_string(&mut env, |_| {
        let h = borrow_handle(handle)?;
        let peers: Vec<PeerInfoDto> = h
            .node
            .discovered_peers()
            .into_iter()
            .map(PeerInfoDto::from)
            .collect();
        serde_json::to_string(&peers).map_err(|e| format!("failed to serialize peers: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeFetchPeerCatalog<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    node_id: JString<'local>,
) -> jstring {
    run_jni_string(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let node_id = read_required_string(env, &node_id, "nodeId")?;
        let items = h
            .runtime
            .block_on(h.node.fetch_peer_catalog(node_id))
            .map_err(|e| e.to_string())?;
        serde_json::to_string(&items).map_err(|e| format!("failed to serialize peer catalog: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeFetchPeerThumbnail<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    node_id: JString<'local>,
    infohash: JString<'local>,
) -> jbyteArray {
    let res = catch_unwind(AssertUnwindSafe(|| -> Result<Option<Vec<u8>>, String> {
        let h = borrow_handle(handle)?;
        let node_id = read_required_string(&mut env, &node_id, "nodeId")?;
        let infohash = read_required_string(&mut env, &infohash, "infohash")?;
        h.runtime
            .block_on(h.node.fetch_peer_thumbnail(node_id, infohash))
            .map_err(|e| e.to_string())
    }));

    match res {
        Ok(Ok(Some(bytes))) => match env.byte_array_from_slice(&bytes) {
            Ok(arr) => arr.into_raw(),
            Err(e) => {
                throw_runtime_exception(&mut env, &format!("failed to allocate byte array: {e}"));
                std::ptr::null_mut()
            }
        },
        Ok(Ok(None)) => std::ptr::null_mut(),
        Ok(Err(err)) => {
            throw_runtime_exception(&mut env, &err);
            std::ptr::null_mut()
        }
        Err(_) => {
            throw_runtime_exception(&mut env, "panic inside nativeFetchPeerThumbnail");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativePrepareStream<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    media_item_json: JString<'local>,
    peer_node_id: JString<'local>,
) -> jstring {
    run_jni_string(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let item_json = read_required_string(env, &media_item_json, "mediaItemJson")?;
        let item: MediaItem =
            serde_json::from_str(&item_json).map_err(|e| format!("invalid mediaItemJson: {e}"))?;
        let peer_id = read_optional_string(env, &peer_node_id, "peerNodeId")?;
        h.runtime
            .block_on(h.node.prepare_stream(item, peer_id))
            .map_err(|e| e.to_string())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeStopStream<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    infohash: JString<'local>,
) {
    run_jni_unit(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let infohash = read_required_string(env, &infohash, "infohash")?;
        h.runtime
            .block_on(h.node.stop_stream(infohash))
            .map_err(|e| e.to_string())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeRefreshDiscovery<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    run_jni_unit(&mut env, |_| {
        let h = borrow_handle(handle)?;
        h.node.refresh_discovery();
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeSwarmStats<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    infohash: JString<'local>,
) -> jstring {
    run_jni_string(&mut env, |env| {
        let h = borrow_handle(handle)?;
        let infohash = read_required_string(env, &infohash, "infohash")?;
        let stats = h.node.swarm_stats(infohash).map_err(|e| e.to_string())?;
        let dto = SwarmStatsDto::from(stats);
        serde_json::to_string(&dto).map_err(|e| format!("failed to serialize swarm stats: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeHqTelemetryUrls<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    run_jni_string(&mut env, |_| {
        let h = borrow_handle(handle)?;
        let urls = h.node.hq_endpoints();
        serde_json::to_string(&urls).map_err(|e| format!("failed to serialize HQ URLs: {e}"))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_triangle_app_ffi_TriangleNative_nativeDrainTelemetryEvents<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    run_jni_string(&mut env, |_| {
        let h = borrow_handle(handle)?;
        let events = h.local_telemetry.drain_all();
        serde_json::to_string(&events)
            .map_err(|e| format!("failed to serialize telemetry events: {e}"))
    })
}
