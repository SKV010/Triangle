use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::ListenerExt;
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream};
use serde::{Deserialize, Serialize};
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::io::ReaderStream;

use crate::error::TriangleError;
use crate::telemetry::{LogEvent, LogLevel, LogSubsystem, TelemetryStore};

/// Header used by Triangle nodes to hint their local BitTorrent listen port alongside `/catalog`.
pub const HEADER_BT_PORT: &str = "x-triangle-bt-port";
/// Header set by PC HQ nodes advertising `/api/telemetry/logs` ingestion readiness.
pub const HEADER_HQ_ROLE: &str = "x-triangle-hq";

/// Maximum number of cached `240x135` JPEG thumbnails kept in RAM per node.
pub const THUMB_CACHE_MAX_ENTRIES: usize = 64;

/// Timeout for fetching a peer's `/thumb/{infohash}` JPEG over LAN HTTP.
const THUMB_FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Optional callback invoked on cache miss to supply JPEG thumbnail bytes for an `infohash`.
pub type ThumbnailProvider = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

#[derive(Default)]
struct ThumbnailStore {
    entries: HashMap<String, Vec<u8>>,
    order: VecDeque<String>,
    provider: Option<ThumbnailProvider>,
}

/// Cross-client video container extensions supported by both `libmpv` (PC) and Media3 (Android) (lowercase).
pub const SUPPORTED_VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "ts", "ogv", "ogg", "3gp", "3g2",
];

/// Image file extensions explicitly excluded from Triangle catalog and stream sharing.
pub const BLOCKED_IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "heic", "heif", "svg", "ico",
    "avif",
];

/// Returns `true` if `ext` (with or without leading `.`) matches a supported VLC/FFmpeg video container.
pub fn is_supported_video_extension(ext: &str) -> bool {
    let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    SUPPORTED_VIDEO_EXTENSIONS.contains(&clean.as_str())
}

/// Returns `true` if `ext` (with or without leading `.`) is an image file extension.
pub fn is_blocked_image_extension(ext: &str) -> bool {
    let clean = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    BLOCKED_IMAGE_EXTENSIONS.contains(&clean.as_str())
}

/// Returns `true` if `path` has a supported video container extension (case-insensitive).
pub fn is_supported_video_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_supported_video_extension)
}

/// Returns `true` if `mime` explicitly identifies an image payload (`image/*`).
pub fn is_image_mime_type(mime: &str) -> bool {
    mime.trim().to_ascii_lowercase().starts_with("image/")
}

/// Returns `true` if `mime` identifies a supported cross-OS video container MIME type.
pub fn is_supported_video_mime(mime: &str) -> bool {
    let lower = mime.trim().to_ascii_lowercase();
    let media_essence = lower.split(';').next().unwrap_or("").trim();
    matches!(
        media_essence,
        "video/mp4"
            | "application/mp4"
            | "video/x-matroska"
            | "application/x-matroska"
            | "video/webm"
            | "video/quicktime"
            | "video/mp2t"
            | "video/ogg"
            | "application/ogg"
            | "video/3gpp"
            | "video/3gpp2"
    )
}

/// Infers an appropriate HTTP MIME type for a video filename or extension.
pub fn infer_video_mime_from_name(name: &str) -> &'static str {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ts" => "video/mp2t",
        "ogv" | "ogg" => "video/ogg",
        "3gp" => "video/3gpp",
        "3g2" => "video/3gpp2",
        _ => "application/octet-stream",
    }
}

/// Infers an appropriate HTTP MIME type for a local video path.
pub fn infer_video_mime_type(path: &std::path::Path) -> &'static str {
    path.file_name()
        .and_then(|n| n.to_str())
        .map_or("application/octet-stream", infer_video_mime_from_name)
}

fn filename_extension(name: &str) -> Option<&str> {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
}

/// Validates that a local share request refers to a supported video source (and never an image).
pub fn validate_video_share_input(
    path: &std::path::Path,
    title: Option<&str>,
    mime_type: Option<&str>,
) -> Result<(), TriangleError> {
    if let Some(mime) = mime_type.map(str::trim).filter(|m| !m.is_empty())
        && is_image_mime_type(mime)
    {
        return Err(TriangleError::InvalidConfig {
            reason: format!("image sharing is disabled ({mime})"),
        });
    }

    let path_ext = path.extension().and_then(|e| e.to_str());
    let title_ext = title.and_then(filename_extension);

    if let Some(ext) = [path_ext, title_ext]
        .into_iter()
        .flatten()
        .find(|e| is_blocked_image_extension(e))
    {
        return Err(TriangleError::InvalidConfig {
            reason: format!("image files (.{ext}) are not supported"),
        });
    }

    let has_any_ext = path_ext.is_some() || title_ext.is_some();
    let has_video_ext =
        path_ext.is_some_and(is_supported_video_extension) || title_ext.is_some_and(is_supported_video_extension);
    let has_video_mime = mime_type.is_some_and(is_supported_video_mime);

    if has_video_ext || (!has_any_ext && has_video_mime) {
        Ok(())
    } else {
        let label = title
            .filter(|t| !t.trim().is_empty())
            .or_else(|| path.file_name().and_then(|n| n.to_str()))
            .unwrap_or("unknown");
        Err(TriangleError::InvalidConfig {
            reason: format!("unsupported video container format: {label}"),
        })
    }
}

/// Validates a catalog or stream [`MediaItem`] as a supported video item (rejecting images and unknown types).
pub fn is_valid_video_catalog_item(item: &MediaItem) -> bool {
    if item.infohash.trim().is_empty() || item.media_type != MediaType::Video {
        return false;
    }
    let title_ext = filename_extension(&item.title);
    if title_ext.is_some_and(is_blocked_image_extension) {
        return false;
    }
    if let Some(ext) = title_ext {
        return is_supported_video_extension(ext);
    }
    is_supported_video_mime(&item.mime_type)
}

/// Media classification for shared catalog items (video-only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaType {
    Video,
}

/// FFI-friendly media catalog entry exposed via `GET /catalog`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaItem {
    pub infohash: String,
    pub title: String,
    pub media_type: MediaType,
    pub size_bytes: u64,
    pub mime_type: String,
    #[serde(default)]
    pub duration_secs: Option<u64>,
}

/// Local file source metadata for zero-hash direct HTTP Range serving on `GET /raw/{id}`.
#[derive(Debug, Clone)]
pub struct RawMediaSource {
    pub source_path: PathBuf,
    pub total_length: u64,
    pub mime_type: String,
}

/// Shared catalog state backing the local node's `GET /catalog`, `GET /thumb/{infohash}`,
/// `GET /raw/{id}`, and optional HQ telemetry ingestion (`POST /api/telemetry/logs`).
#[derive(Clone)]
pub struct CatalogState {
    items: Arc<RwLock<HashMap<String, MediaItem>>>,
    raw_sources: Arc<RwLock<HashMap<String, RawMediaSource>>>,
    thumbs: Arc<RwLock<ThumbnailStore>>,
    sharing_enabled: Arc<AtomicBool>,
    bt_listen_port: u16,
    telemetry_store: Arc<RwLock<Option<Arc<TelemetryStore>>>>,
    local_raw_telemetry: Arc<RwLock<Option<Arc<TelemetryStore>>>>,
}

impl CatalogState {
    pub fn new(sharing_enabled: bool, bt_listen_port: u16) -> Self {
        Self {
            items: Arc::new(RwLock::new(HashMap::new())),
            raw_sources: Arc::new(RwLock::new(HashMap::new())),
            thumbs: Arc::new(RwLock::new(ThumbnailStore::default())),
            sharing_enabled: Arc::new(AtomicBool::new(sharing_enabled)),
            bt_listen_port,
            telemetry_store: Arc::new(RwLock::new(None)),
            local_raw_telemetry: Arc::new(RwLock::new(None)),
        }
    }

    pub fn set_telemetry_store(&self, store: Option<Arc<TelemetryStore>>) {
        if let Ok(mut guard) = self.telemetry_store.write() {
            *guard = store;
        }
    }

    pub fn telemetry_store(&self) -> Option<Arc<TelemetryStore>> {
        self.telemetry_store
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Attaches a client-side ring buffer to record local `/raw/{id}` HTTP server telemetry
    /// without advertising HQ ingestion (`/api/telemetry/logs`) on this node.
    pub fn set_local_raw_telemetry(&self, store: Option<Arc<TelemetryStore>>) {
        if let Ok(mut guard) = self.local_raw_telemetry.write() {
            *guard = store;
        }
    }

    pub fn local_raw_telemetry(&self) -> Option<Arc<TelemetryStore>> {
        self.local_raw_telemetry
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub fn thumbnail_cache_bytes(&self) -> u64 {
        self.thumbs
            .read()
            .map(|guard| {
                guard
                    .entries
                    .values()
                    .map(|v| u64::try_from(v.len()).unwrap_or(0))
                    .sum()
            })
            .unwrap_or(0)
    }

    pub fn set_sharing_enabled(&self, enabled: bool) {
        self.sharing_enabled.store(enabled, Ordering::Release);
    }

    pub fn is_sharing_enabled(&self) -> bool {
        self.sharing_enabled.load(Ordering::Acquire)
    }

    pub fn upsert_item(&self, item: MediaItem) {
        if !is_valid_video_catalog_item(&item) {
            return;
        }
        if let Ok(mut guard) = self.items.write() {
            guard.insert(item.infohash.to_ascii_lowercase(), item);
        }
    }

    pub fn remove_item(&self, infohash: &str) -> bool {
        self.items
            .write()
            .map(|mut guard| guard.remove(&infohash.to_ascii_lowercase()).is_some())
            .unwrap_or(false)
    }

    pub fn upsert_raw_source(&self, media_id: &str, source: RawMediaSource) {
        let key = media_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.raw_sources.write() {
            guard.insert(key, source);
        }
    }

    pub fn get_raw_source(&self, media_id: &str) -> Option<RawMediaSource> {
        let key = media_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        self.raw_sources
            .read()
            .ok()
            .and_then(|guard| guard.get(&key).cloned())
    }

    pub fn remove_raw_source(&self, media_id: &str) -> bool {
        let key = media_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        self.raw_sources
            .write()
            .map(|mut guard| guard.remove(&key).is_some())
            .unwrap_or(false)
    }

    pub fn set_media_duration(&self, infohash: &str, duration_secs: u64) {
        if duration_secs == 0 {
            return;
        }
        let key = infohash.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.items.write()
            && let Some(item) = guard.get_mut(&key)
        {
            item.duration_secs = Some(duration_secs);
        }
    }

    pub fn get_media_duration(&self, infohash: &str) -> Option<u64> {
        let key = infohash.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        self.items
            .read()
            .ok()
            .and_then(|guard| guard.get(&key).and_then(|item| item.duration_secs))
            .filter(|&d| d > 0)
    }

    pub fn list_items(&self) -> Vec<MediaItem> {
        let mut list: Vec<MediaItem> = self
            .items
            .read()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.infohash.cmp(&b.infohash)));
        list
    }

    pub fn set_thumbnail(&self, infohash: &str, jpeg_bytes: Vec<u8>) {
        let key = infohash.trim().to_ascii_lowercase();
        if key.is_empty() || jpeg_bytes.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.thumbs.write() {
            guard.entries.insert(key.clone(), jpeg_bytes);
            guard.order.retain(|k| k != &key);
            guard.order.push_back(key);
            while guard.entries.len() > THUMB_CACHE_MAX_ENTRIES {
                if let Some(oldest) = guard.order.pop_front() {
                    guard.entries.remove(&oldest);
                } else {
                    break;
                }
            }
        }
    }

    pub fn get_thumbnail(&self, infohash: &str) -> Option<Vec<u8>> {
        let key = infohash.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        self.thumbs
            .read()
            .ok()
            .and_then(|guard| guard.entries.get(&key).cloned())
    }

    pub fn remove_thumbnail(&self, infohash: &str) -> bool {
        let key = infohash.trim().to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        if let Ok(mut guard) = self.thumbs.write() {
            guard.order.retain(|k| k != &key);
            guard.entries.remove(&key).is_some()
        } else {
            false
        }
    }

    pub fn set_thumbnail_provider(&self, provider: Option<ThumbnailProvider>) {
        if let Ok(mut guard) = self.thumbs.write() {
            guard.provider = provider;
        }
    }

    fn thumbnail_provider(&self) -> Option<ThumbnailProvider> {
        self.thumbs
            .read()
            .ok()
            .and_then(|guard| guard.provider.clone())
    }
}

const RAW_STREAM_CHUNK_SIZE: usize = 512 * 1024;
const RAW_STREAM_CHANNEL_CAPACITY: usize = 8;
const CATALOG_TCP_SEND_BUF_BYTES: usize = 4 * 1024 * 1024;

fn harden_accepted_catalog_socket(stream: &mut TcpStream) {
    let _ = stream.set_nodelay(true);
    let sock_ref = SockRef::from(&*stream);
    let _ = sock_ref.set_send_buffer_size(CATALOG_TCP_SEND_BUF_BYTES);
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(15))
        .with_interval(Duration::from_secs(5));
    let _ = sock_ref.set_tcp_keepalive(&keepalive);
}

fn metadata_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .tcp_nodelay(true)
            .pool_max_idle_per_host(8)
            .no_proxy()
            .build()
            .unwrap_or_else(|_| reqwest::Client::builder().no_proxy().build().unwrap_or_default())
    })
}

/// Lightweight Axum HTTP server exposing `GET /catalog`, `GET /thumb/{infohash}`, and `GET /raw/{id}`.
pub struct CatalogServer {
    port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl CatalogServer {
    /// Binds to `0.0.0.0:<requested_port>` (use `0` for an ephemeral port) and starts serving `GET /catalog`.
    pub async fn start(requested_port: u16, state: CatalogState) -> Result<Self, TriangleError> {
        let addr = SocketAddr::from(([0, 0, 0, 0], requested_port));
        let socket = TcpSocket::new_v4().map_err(|err| TriangleError::Catalog {
            reason: format!("failed to create catalog TCP socket: {err}"),
        })?;
        #[cfg(unix)]
        let _ = socket.set_reuseaddr(true);
        let _ = socket.set_send_buffer_size(CATALOG_TCP_SEND_BUF_BYTES as u32);
        socket.bind(addr).map_err(|err| TriangleError::Catalog {
            reason: format!("failed to bind catalog server on {addr}: {err}"),
        })?;
        let listener = socket.listen(1024).map_err(|err| TriangleError::Catalog {
            reason: format!("failed to listen catalog server on {addr}: {err}"),
        })?;

        let port = listener
            .local_addr()
            .map_err(|err| TriangleError::Catalog {
                reason: format!("failed to read catalog local_addr: {err}"),
            })?
            .port();

        let router = Router::new()
            .route("/catalog", get(get_catalog_handler))
            .route("/thumb/{infohash}", get(get_thumb_handler))
            .route("/raw/{id}", get(get_raw_handler).head(head_raw_handler))
            .route(
                "/api/telemetry/logs",
                post(post_telemetry_logs_handler).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
            )
            .with_state(state);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let task = tokio::spawn(async move {
            let hardened_listener = listener.tap_io(harden_accepted_catalog_socket);
            let server = axum::serve(
                hardened_listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            let _ = server.await;
        });

        Ok(Self {
            port,
            shutdown_tx: Some(shutdown_tx),
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if tokio::time::timeout(std::time::Duration::from_millis(50), &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
        }
    }
}

impl Drop for CatalogServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct TelemetryIngestResponse {
    accepted: usize,
}

async fn post_telemetry_logs_handler(
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    State(state): State<CatalogState>,
    Json(events): Json<Vec<LogEvent>>,
) -> Response {
    let Some(store) = state.telemetry_store() else {
        return (StatusCode::NOT_FOUND, "HQ telemetry ingestion disabled").into_response();
    };
    let client_ip = peer_addr.ip().to_string();
    let accepted = store.push_remote_batch(events, &client_ip);
    (StatusCode::OK, Json(TelemetryIngestResponse { accepted })).into_response()
}

async fn get_catalog_handler(
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    State(state): State<CatalogState>,
) -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    if state.telemetry_store().is_some() {
        headers.insert(HEADER_HQ_ROLE, HeaderValue::from_static("1"));
    }
    let client_ip = peer_addr.ip();
    if state.is_sharing_enabled() {
        if let Ok(val) = HeaderValue::from_str(&state.bt_listen_port.to_string()) {
            headers.insert(HEADER_BT_PORT, val);
        }
        let items = state.list_items();
        tracing::trace!(
            subsystem = "http",
            %client_ip,
            method = "GET",
            path = "/catalog",
            status = 200,
            items = items.len(),
            "served /catalog"
        );
        (StatusCode::OK, headers, Json(items))
    } else {
        tracing::trace!(
            subsystem = "http",
            %client_ip,
            method = "GET",
            path = "/catalog",
            status = 200,
            items = 0,
            sharing_enabled = false,
            "served empty /catalog while sharing disabled"
        );
        (StatusCode::OK, headers, Json(Vec::<MediaItem>::new()))
    }
}

fn build_thumb_response(bytes: Vec<u8>, duration_secs: Option<u64>) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    if let Some(dur) = duration_secs.filter(|&d| d > 0)
        && let Ok(val) = HeaderValue::from_str(&dur.to_string())
    {
        headers.insert(header::HeaderName::from_static("x-duration-secs"), val);
    }
    (StatusCode::OK, headers, bytes).into_response()
}

async fn get_thumb_handler(
    AxumPath(infohash): AxumPath<String>,
    State(state): State<CatalogState>,
) -> impl IntoResponse {
    if !state.is_sharing_enabled() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = infohash.trim().to_ascii_lowercase();
    if key.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let started = Instant::now();

    if let Some(bytes) = state.get_thumbnail(&key) {
        let duration_secs = state.get_media_duration(&key);
        let byte_len = bytes.len();
        tracing::debug!(
            subsystem = "catalog",
            infohash = %key,
            source = "cache_hit",
            bytes = byte_len,
            latency_ms = started.elapsed().as_millis() as u64,
            duration_secs = ?duration_secs,
            "served /thumb"
        );
        return build_thumb_response(bytes, duration_secs);
    }

    if let Some(provider) = state.thumbnail_provider() {
        let lookup_key = key.clone();
        if let Ok(Some(bytes)) =
            tokio::task::spawn_blocking(move || provider(&lookup_key)).await
            && !bytes.is_empty()
        {
            state.set_thumbnail(&key, bytes.clone());
            let duration_secs = state.get_media_duration(&key);
            let byte_len = bytes.len();
            tracing::debug!(
                subsystem = "catalog",
                infohash = %key,
                source = "extracted",
                bytes = byte_len,
                latency_ms = started.elapsed().as_millis() as u64,
                duration_secs = ?duration_secs,
                "served /thumb"
            );
            return build_thumb_response(bytes, duration_secs);
        }
    }

    tracing::warn!(
        subsystem = "catalog",
        infohash = %key,
        latency_ms = started.elapsed().as_millis() as u64,
        "failed to serve /thumb"
    );
    StatusCode::NOT_FOUND.into_response()
}

fn raw_content_type(mime: &str) -> HeaderValue {
    let trimmed = mime.trim();
    if trimmed.is_empty() {
        HeaderValue::from_static("application/octet-stream")
    } else {
        HeaderValue::from_str(trimmed)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
    }
}

fn read_chunk_at(file: &std::fs::File, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut filled = 0usize;
    while filled < len {
        let res = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                file.read_at(&mut buf[filled..], offset.saturating_add(filled as u64))
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileExt;
                file.seek_read(&mut buf[filled..], offset.saturating_add(filled as u64))
            }
        };
        match res {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

fn is_proc_fd_path(path: &Path) -> bool {
    #[cfg(unix)]
    {
        if let Some(s) = path.to_str()
            && let Some(fd_str) = s.strip_prefix("/proc/self/fd/")
        {
            return fd_str.parse::<i32>().is_ok();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    false
}

struct RawStreamGuard {
    id: String,
    client_ip: String,
    range_label: String,
    status: u16,
    content_length: u64,
    started_at: Instant,
    bytes_sent: u64,
    completed: bool,
    local_telemetry: Option<Arc<TelemetryStore>>,
}

impl RawStreamGuard {
    fn mark_completed(&mut self) {
        self.completed = true;
    }
}

impl Drop for RawStreamGuard {
    fn drop(&mut self) {
        let elapsed = self.started_at.elapsed();
        let elapsed_ms = elapsed.as_millis();
        let secs = elapsed.as_secs_f64();
        let mb_per_sec = if secs > 0.0 {
            (self.bytes_sent as f64 / (1024.0 * 1024.0)) / secs
        } else {
            0.0
        };
        let throughput_str = format!("{mb_per_sec:.2}");
        tracing::info!(
            subsystem = "http",
            method = "GET",
            infohash = %self.id,
            client_ip = %self.client_ip,
            range = %self.range_label,
            status = self.status,
            bytes = self.bytes_sent,
            range_len = self.content_length,
            latency_ms = elapsed_ms,
            throughput_mb_s = %throughput_str,
            completed = self.completed,
            aborted = !self.completed,
            "catalog /raw stream finished"
        );
        if let Some(ref store) = self.local_telemetry {
            let mut details = BTreeMap::new();
            details.insert("method".to_owned(), "GET".to_owned());
            details.insert("infohash".to_owned(), self.id.clone());
            details.insert("client_ip".to_owned(), self.client_ip.clone());
            details.insert("range".to_owned(), self.range_label.clone());
            details.insert("status".to_owned(), self.status.to_string());
            details.insert("bytes".to_owned(), self.bytes_sent.to_string());
            details.insert("range_len".to_owned(), self.content_length.to_string());
            details.insert("latency_ms".to_owned(), elapsed_ms.to_string());
            details.insert("throughput_mb_s".to_owned(), throughput_str);
            details.insert("completed".to_owned(), self.completed.to_string());
            details.insert("aborted".to_owned(), (!self.completed).to_string());
            store.push_local(
                LogLevel::Info,
                LogSubsystem::Http,
                "catalog /raw stream finished".to_owned(),
                details,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn log_raw_stream_started(
    local_telemetry: Option<&TelemetryStore>,
    id: &str,
    client_ip: &str,
    range_label: &str,
    status: u16,
    content_len: u64,
    start: u64,
    end: u64,
    total_size: u64,
    path_mode: &str,
) {
    tracing::info!(
        subsystem = "http",
        method = "GET",
        infohash = %id,
        client_ip = %client_ip,
        range = %range_label,
        status,
        bytes = content_len,
        range_len = content_len,
        start,
        end,
        total_size,
        path_mode,
        "catalog /raw stream started"
    );
    if let Some(store) = local_telemetry {
        let mut details = BTreeMap::new();
        details.insert("method".to_owned(), "GET".to_owned());
        details.insert("infohash".to_owned(), id.to_owned());
        details.insert("client_ip".to_owned(), client_ip.to_owned());
        details.insert("range".to_owned(), range_label.to_owned());
        details.insert("status".to_owned(), status.to_string());
        details.insert("bytes".to_owned(), content_len.to_string());
        details.insert("range_len".to_owned(), content_len.to_string());
        details.insert("start".to_owned(), start.to_string());
        details.insert("end".to_owned(), end.to_string());
        details.insert("total_size".to_owned(), total_size.to_string());
        details.insert("path_mode".to_owned(), path_mode.to_owned());
        store.push_local(
            LogLevel::Info,
            LogSubsystem::Http,
            "catalog /raw stream started".to_owned(),
            details,
        );
    }
}

fn instrument_raw_body_stream<S>(inner: S, guard: RawStreamGuard) -> Body
where
    S: Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
{
    let pinned = Box::pin(inner);
    let byte_stream = stream::unfold((pinned, guard), |(mut inner, mut guard)| async move {
        loop {
            match inner.next().await {
                Some(Ok(bytes)) => {
                    if bytes.is_empty() {
                        continue;
                    }
                    guard.bytes_sent = guard.bytes_sent.saturating_add(bytes.len() as u64);
                    if guard.bytes_sent >= guard.content_length {
                        guard.mark_completed();
                    }
                    return Some((Ok::<Bytes, std::io::Error>(bytes), (inner, guard)));
                }
                Some(Err(err)) => {
                    tracing::warn!(
                        subsystem = "http",
                        method = "GET",
                        infohash = %guard.id,
                        client_ip = %guard.client_ip,
                        range = %guard.range_label,
                        bytes = guard.bytes_sent,
                        error = %err,
                        "catalog /raw stream read error"
                    );
                    guard.mark_completed();
                    return Some((Err(err), (inner, guard)));
                }
                None => {
                    guard.mark_completed();
                    return None;
                }
            }
        }
    });
    Body::from_stream(byte_stream)
}

fn insert_raw_common_headers(headers: &mut HeaderMap, is_hq: bool) {
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    if is_hq {
        headers.insert(HEADER_HQ_ROLE, HeaderValue::from_static("1"));
    }
}

async fn head_raw_handler(
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    AxumPath(id): AxumPath<String>,
    State(state): State<CatalogState>,
    req_headers: HeaderMap,
) -> Response {
    let started_at = Instant::now();
    let client_ip = peer_addr.ip();
    if !state.is_sharing_enabled() {
        return (StatusCode::SERVICE_UNAVAILABLE, "sharing is disabled").into_response();
    }
    let Some(source) = state.get_raw_source(&id) else {
        tracing::debug!(subsystem = "http", %client_ip, method = "HEAD", infohash = %id, status = 404, "catalog /raw media not found");
        return (StatusCode::NOT_FOUND, "media not found").into_response();
    };

    let is_hq = state.telemetry_store().is_some();
    let total_size = source.total_length;
    let range_header = req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let range_label = range_header.unwrap_or("none");

    let (status, start, end) = match crate::bridge::parse_http_range(range_header, total_size) {
        Ok(Some((s, e))) => (StatusCode::PARTIAL_CONTENT, s, e),
        Ok(None) => {
            let mut headers = HeaderMap::new();
            insert_raw_common_headers(&mut headers, is_hq);
            if let Ok(len_val) = HeaderValue::from_str(&total_size.to_string()) {
                headers.insert(header::CONTENT_LENGTH, len_val);
            }
            headers.insert(header::CONTENT_TYPE, raw_content_type(&source.mime_type));
            tracing::info!(
                subsystem = "http",
                method = "HEAD",
                infohash = %id,
                %client_ip,
                range = %range_label,
                status = StatusCode::OK.as_u16(),
                bytes = total_size,
                latency_ms = started_at.elapsed().as_millis(),
                "catalog /raw HEAD response"
            );
            return (StatusCode::OK, headers, Body::empty()).into_response();
        }
        Err(_) => {
            tracing::warn!(
                subsystem = "http",
                method = "HEAD",
                infohash = %id,
                %client_ip,
                range = %range_label,
                status = 416,
                total_size,
                "catalog /raw unsatisfiable Range"
            );
            let mut headers = HeaderMap::new();
            insert_raw_common_headers(&mut headers, is_hq);
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
                headers.insert(header::CONTENT_RANGE, cr);
            }
            return (StatusCode::RANGE_NOT_SATISFIABLE, headers, Body::empty()).into_response();
        }
    };

    let content_len = end - start + 1;
    let mut headers = HeaderMap::new();
    insert_raw_common_headers(&mut headers, is_hq);
    if let Ok(len_val) = HeaderValue::from_str(&content_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, len_val);
    }
    headers.insert(header::CONTENT_TYPE, raw_content_type(&source.mime_type));
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total_size}"))
    {
        headers.insert(header::CONTENT_RANGE, cr);
    }
    tracing::info!(
        subsystem = "http",
        method = "HEAD",
        infohash = %id,
        %client_ip,
        range = %range_label,
        status = status.as_u16(),
        bytes = content_len,
        latency_ms = started_at.elapsed().as_millis(),
        "catalog /raw HEAD response"
    );
    (status, headers, Body::empty()).into_response()
}

async fn get_raw_handler(
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    AxumPath(id): AxumPath<String>,
    State(state): State<CatalogState>,
    req_headers: HeaderMap,
) -> Response {
    let started_at = Instant::now();
    let client_ip = peer_addr.ip().to_string();
    if !state.is_sharing_enabled() {
        return (StatusCode::SERVICE_UNAVAILABLE, "sharing is disabled").into_response();
    }
    let Some(source) = state.get_raw_source(&id) else {
        tracing::debug!(subsystem = "http", client_ip = %client_ip, method = "GET", infohash = %id, status = 404, "catalog /raw media not found");
        return (StatusCode::NOT_FOUND, "media not found").into_response();
    };

    let is_hq = state.telemetry_store().is_some();
    let total_size = source.total_length;
    let range_header = req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let range_label = range_header.unwrap_or("none").to_string();

    let (status, start, end) = match crate::bridge::parse_http_range(range_header, total_size) {
        Ok(Some((s, e))) => (StatusCode::PARTIAL_CONTENT, s, e),
        Ok(None) => {
            if total_size == 0 {
                let mut headers = HeaderMap::new();
                insert_raw_common_headers(&mut headers, is_hq);
                headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
                headers.insert(header::CONTENT_TYPE, raw_content_type(&source.mime_type));
                tracing::info!(
                    subsystem = "http",
                    method = "GET",
                    infohash = %id,
                    client_ip = %client_ip,
                    range = %range_label,
                    status = StatusCode::OK.as_u16(),
                    bytes = 0u64,
                    range_len = 0u64,
                    latency_ms = started_at.elapsed().as_millis(),
                    throughput_mb_s = "0.00",
                    completed = true,
                    aborted = false,
                    "catalog /raw stream finished"
                );
                return (StatusCode::OK, headers, Body::empty()).into_response();
            }
            (StatusCode::OK, 0, total_size - 1)
        }
        Err(_) => {
            tracing::warn!(
                subsystem = "http",
                method = "GET",
                infohash = %id,
                client_ip = %client_ip,
                range = %range_label,
                status = 416,
                total_size,
                "catalog /raw unsatisfiable Range"
            );
            let mut headers = HeaderMap::new();
            insert_raw_common_headers(&mut headers, is_hq);
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
                headers.insert(header::CONTENT_RANGE, cr);
            }
            return (StatusCode::RANGE_NOT_SATISFIABLE, headers, Body::empty()).into_response();
        }
    };

    let content_len = end - start + 1;
    let mut headers = HeaderMap::new();
    insert_raw_common_headers(&mut headers, is_hq);
    if let Ok(len_val) = HeaderValue::from_str(&content_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, len_val);
    }
    headers.insert(header::CONTENT_TYPE, raw_content_type(&source.mime_type));
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total_size}"))
    {
        headers.insert(header::CONTENT_RANGE, cr);
    }

    let local_telemetry = state.local_raw_telemetry();
    let guard = RawStreamGuard {
        id: id.clone(),
        client_ip: client_ip.clone(),
        range_label: range_label.clone(),
        status: status.as_u16(),
        content_length: content_len,
        started_at,
        bytes_sent: 0,
        completed: false,
        local_telemetry: local_telemetry.clone(),
    };

    if is_proc_fd_path(&source.source_path) {
        // Android SAF `/proc/self/fd/<fd>` dup()s share one kernel open-file offset,
        // so concurrent HTTP Range requests must use positioned `pread` (`read_at`).
        let std_file = match crate::swarm::open_source_file(&source.source_path) {
            Ok(f) => Arc::new(f),
            Err(err) => {
                tracing::warn!(
                    subsystem = "http",
                    method = "GET",
                    infohash = %id,
                    client_ip = %client_ip,
                    path = %source.source_path.display(),
                    error = %err,
                    "catalog /raw failed to open SAF source fd"
                );
                let code = if err.kind() == std::io::ErrorKind::NotFound {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                return (code, format!("failed to open source file: {err}")).into_response();
            }
        };

        log_raw_stream_started(
            local_telemetry.as_deref(),
            &id,
            &client_ip,
            &range_label,
            status.as_u16(),
            content_len,
            start,
            end,
            total_size,
            "pread",
        );

        let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(RAW_STREAM_CHANNEL_CAPACITY);
        let reader_file = Arc::clone(&std_file);
        let reader_id = id.clone();
        tokio::task::spawn_blocking(move || {
            let mut offset = start;
            let mut remaining = content_len;
            while remaining > 0 {
                if tx.is_closed() {
                    break;
                }
                let to_read = remaining.min(RAW_STREAM_CHUNK_SIZE as u64) as usize;
                match read_chunk_at(&reader_file, offset, to_read) {
                    Ok(buf) if buf.is_empty() => {
                        let _ = tx.blocking_send(Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "unexpected EOF while streaming raw media file",
                        )));
                        break;
                    }
                    Ok(buf) => {
                        let n = buf.len() as u64;
                        offset = offset.saturating_add(n);
                        remaining = remaining.saturating_sub(n);
                        if tx.blocking_send(Ok(Bytes::from(buf))).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            subsystem = "http",
                            infohash = %reader_id,
                            offset,
                            error = %err,
                            "raw media read error"
                        );
                        let _ = tx.blocking_send(Err(err));
                        break;
                    }
                }
            }
        });

        let rx_stream = stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|chunk_res| (chunk_res, rx))
        });
        return (status, headers, instrument_raw_body_stream(rx_stream, guard)).into_response();
    }

    let mut file = match tokio::fs::File::open(&source.source_path).await {
        Ok(f) => f,
        Err(err) => {
            tracing::warn!(
                subsystem = "http",
                method = "GET",
                infohash = %id,
                client_ip = %client_ip,
                path = %source.source_path.display(),
                error = %err,
                "catalog /raw failed to open source file"
            );
            let code = if err.kind() == std::io::ErrorKind::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return (code, format!("failed to open source file: {err}")).into_response();
        }
    };

    if start > 0
        && let Err(err) = file.seek(SeekFrom::Start(start)).await
    {
        tracing::warn!(
            subsystem = "http",
            method = "GET",
            infohash = %id,
            client_ip = %client_ip,
            start,
            error = %err,
            "catalog /raw failed to seek source file"
        );
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to seek source file: {err}"),
        )
            .into_response();
    }

    log_raw_stream_started(
        local_telemetry.as_deref(),
        &id,
        &client_ip,
        &range_label,
        status.as_u16(),
        content_len,
        start,
        end,
        total_size,
        "tokio-fs-pipelined",
    );

    // Decouple filesystem reads from TCP socket polling with a bounded 8 x 512 KiB (4 MiB)
    // read-ahead channel that aborts immediately when the HTTP response body is dropped.
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(RAW_STREAM_CHANNEL_CAPACITY);
    let limited = AsyncReadExt::take(file, content_len);
    let mut reader_stream = ReaderStream::with_capacity(limited, RAW_STREAM_CHUNK_SIZE);
    tokio::spawn(async move {
        loop {
            let chunk_opt = tokio::select! {
                biased;
                _ = tx.closed() => break,
                item = reader_stream.next() => item,
            };
            let Some(chunk_res) = chunk_opt else {
                break;
            };
            match chunk_res {
                Ok(bytes) if bytes.is_empty() => continue,
                Ok(bytes) => {
                    if tx.send(Ok(bytes)).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err)).await;
                    break;
                }
            }
        }
    });

    let rx_stream = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk_res| (chunk_res, rx))
    });
    (
        status,
        headers,
        instrument_raw_body_stream(rx_stream, guard),
    )
        .into_response()
}

/// Fetches `GET http://<host>:<port>/thumb/{infohash}` from a LAN peer (`8s` timeout).
///
/// Returns `Ok(None)` when the peer responds with `404 Not Found`.
pub async fn fetch_peer_thumbnail(
    host: &str,
    port: u16,
    infohash: &str,
) -> Result<Option<Vec<u8>>, TriangleError> {
    let key = infohash.trim().to_ascii_lowercase();
    if host.trim().is_empty() || port == 0 || key.is_empty() {
        return Err(TriangleError::InvalidConfig {
            reason: "peer host, port, and infohash must be non-empty".to_owned(),
        });
    }

    let formatted_host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let url = format!("http://{formatted_host}:{port}/thumb/{key}");
    let resp = metadata_http_client()
        .get(url)
        .timeout(THUMB_FETCH_TIMEOUT)
        .send()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                TriangleError::Timeout
            } else {
                TriangleError::Catalog {
                    reason: format!("thumbnail HTTP request failed: {err}"),
                }
            }
        })?;

    if resp.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(TriangleError::Catalog {
            reason: format!("peer thumbnail returned HTTP {}", resp.status()),
        });
    }

    let body_bytes = resp
        .bytes()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                TriangleError::Timeout
            } else {
                TriangleError::Catalog {
                    reason: format!("failed to read thumbnail response body: {err}"),
                }
            }
        })?
        .to_vec();

    if body_bytes.is_empty() {
        return Ok(None);
    }
    Ok(Some(body_bytes))
}

pub(crate) struct PeerCatalogFetch {
    pub(crate) items: Vec<MediaItem>,
    pub(crate) bt_port: Option<u16>,
    pub(crate) is_hq: bool,
    pub(crate) latency_ms: u64,
}

/// Fetches `GET http://<host>:<port>/catalog` from a LAN peer and parses validated video [`MediaItem`] entries.
pub async fn fetch_peer_catalog(
    host: &str,
    port: u16,
) -> Result<(Vec<MediaItem>, Option<u16>), TriangleError> {
    fetch_peer_catalog_with_timeout(host, port, Duration::from_secs(5)).await
}

/// Fetches `GET http://<host>:<port>/catalog` from a LAN peer using an explicit HTTP timeout.
pub async fn fetch_peer_catalog_with_timeout(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<(Vec<MediaItem>, Option<u16>), TriangleError> {
    let detailed = fetch_peer_catalog_detailed(host, port, timeout).await?;
    Ok((detailed.items, detailed.bt_port))
}

pub(crate) async fn fetch_peer_catalog_detailed(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<PeerCatalogFetch, TriangleError> {
    if host.trim().is_empty() || port == 0 {
        return Err(TriangleError::InvalidConfig {
            reason: "peer host and port must be non-empty".to_owned(),
        });
    }

    let formatted_host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let url = format!("http://{formatted_host}:{port}/catalog");
    let started_at = Instant::now();
    let resp = metadata_http_client()
        .get(url)
        .timeout(timeout)
        .send()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                TriangleError::Timeout
            } else {
                TriangleError::Catalog {
                    reason: format!("catalog HTTP request failed: {err}"),
                }
            }
        })?;

    if !resp.status().is_success() {
        return Err(TriangleError::Catalog {
            reason: format!("peer catalog returned HTTP {}", resp.status()),
        });
    }

    let bt_port = resp
        .headers()
        .get(HEADER_BT_PORT)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u16>().ok());
    let is_hq = resp
        .headers()
        .get(HEADER_HQ_ROLE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == "1");

    let body_bytes = resp
        .bytes()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                TriangleError::Timeout
            } else {
                TriangleError::Catalog {
                    reason: format!("failed to read catalog response body: {err}"),
                }
            }
        })?;

    let raw_items: Vec<serde_json::Value> =
        serde_json::from_slice(&body_bytes).map_err(|err| TriangleError::Catalog {
            reason: format!("invalid catalog JSON: {err}"),
        })?;

    let items = raw_items
        .into_iter()
        .filter_map(|val| serde_json::from_value::<MediaItem>(val).ok())
        .filter(is_valid_video_catalog_item)
        .collect();

    Ok(PeerCatalogFetch {
        items,
        bt_port,
        is_hq,
        latency_ms: u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn catalog_serves_json_array_and_respects_sharing_toggle() {
        let state = CatalogState::new(true, 51413);
        let item = MediaItem {
            infohash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            title: "Sample Clip".to_owned(),
            media_type: MediaType::Video,
            size_bytes: 1024,
            mime_type: "video/mp4".to_owned(),
            duration_secs: None,
        };
        state.upsert_item(item.clone());

        let mut server = CatalogServer::start(0, state.clone())
            .await
            .expect("start catalog server");
        let port = server.port();

        let (items, bt_port) = fetch_peer_catalog("127.0.0.1", port)
            .await
            .expect("fetch catalog");
        assert_eq!(items, vec![item]);
        assert_eq!(bt_port, Some(51413));

        state.set_sharing_enabled(false);
        let (items_off, bt_port_off) = fetch_peer_catalog("127.0.0.1", port)
            .await
            .expect("fetch catalog when sharing disabled");
        assert!(items_off.is_empty());
        assert_eq!(bt_port_off, None);

        server.shutdown().await;
    }

    #[tokio::test]
    async fn thumb_endpoint_serves_cached_jpeg_uses_provider_and_caps_at_64() {
        let state = CatalogState::new(true, 51413);
        let provider_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_clone = Arc::clone(&provider_calls);
        state.set_thumbnail_provider(Some(Arc::new(move |ih| {
            calls_clone.fetch_add(1, Ordering::SeqCst);
            if ih == "providedhash" {
                Some(vec![0xFF, 0xD8, 0xFF, 0xD9])
            } else {
                None
            }
        })));

        let mut server = CatalogServer::start(0, state.clone())
            .await
            .expect("start catalog server");
        let port = server.port();

        // Missing thumbnail returns None (404)
        let missing = fetch_peer_thumbnail("127.0.0.1", port, "missinghash")
            .await
            .expect("fetch missing thumb");
        assert_eq!(missing, None);

        // Provider supplies bytes on first request and caches them for subsequent requests
        let provided = fetch_peer_thumbnail("127.0.0.1", port, "ProvidedHash")
            .await
            .expect("fetch provided thumb");
        assert_eq!(provided, Some(vec![0xFF, 0xD8, 0xFF, 0xD9]));
        let provided_cached = fetch_peer_thumbnail("127.0.0.1", port, "providedhash")
            .await
            .expect("fetch cached provided thumb");
        assert_eq!(provided_cached, Some(vec![0xFF, 0xD8, 0xFF, 0xD9]));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2); // 1 for missinghash, 1 for providedhash

        // Explicit cache insertion + 64-entry cap eviction
        for i in 0..70_u32 {
            state.set_thumbnail(&format!("hash_{i:02}"), vec![0xFF, 0xD8, i as u8, 0xD9]);
        }
        assert_eq!(state.get_thumbnail("hash_00"), None);
        assert_eq!(
            state.get_thumbnail("hash_69"),
            Some(vec![0xFF, 0xD8, 69, 0xD9])
        );

        // Respects sharing toggle
        state.set_sharing_enabled(false);
        let disabled = fetch_peer_thumbnail("127.0.0.1", port, "hash_69")
            .await
            .expect("fetch thumb when sharing disabled");
        assert_eq!(disabled, None);

        server.shutdown().await;
    }

    #[test]
    fn video_validation_supports_cross_client_containers_and_rejects_dead_and_image_formats() {
        for ext in [
            "mp4", "m4v", "mkv", "webm", "mov", "ts", "ogv", "ogg", "3gp", "3g2",
        ] {
            let upper = format!("sample.{}", ext.to_ascii_uppercase());
            assert!(is_supported_video_extension(ext), "missing {ext}");
            assert!(
                validate_video_share_input(std::path::Path::new(&upper), None, None).is_ok(),
                "share validation failed for {upper}"
            );
        }

        for dead_ext in [
            "avi", "roq", "bik", "nsv", "svi", "amv", "drc", "y4m", "nut", "gifv", "iso", "f4v",
            "rm", "rmvb", "divx", "xvid", "wtv", "mxf", "wmv", "asf", "mpe", "mpv", "m2v",
            "m2ts", "mts", "mpg", "mpeg", "vob", "flv",
        ] {
            let file = format!("legacy.{dead_ext}");
            assert!(!is_supported_video_extension(dead_ext), "dead {dead_ext} still enabled");
            assert!(
                validate_video_share_input(std::path::Path::new(&file), None, None).is_err(),
                "dead extension {file} should be rejected"
            );
        }

        for img_ext in [
            "jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "heic", "heif", "svg",
            "ico", "avif",
        ] {
            let file = format!("photo.{img_ext}");
            assert!(!is_supported_video_extension(img_ext));
            assert!(
                validate_video_share_input(std::path::Path::new(&file), None, None).is_err(),
                "image extension {file} should be rejected"
            );
        }

        assert!(
            validate_video_share_input(
                std::path::Path::new("/proc/self/fd/42"),
                Some("clip_no_ext"),
                Some("video/x-matroska"),
            )
            .is_ok()
        );
        assert!(
            validate_video_share_input(
                std::path::Path::new("/proc/self/fd/42"),
                Some("photo.png"),
                Some("image/png"),
            )
            .is_err()
        );

        assert!(!is_supported_video_mime("video/x-msvideo"));
        assert!(!is_supported_video_mime("video/avi"));
        assert!(!is_supported_video_mime("video/x-flv"));
        assert!(is_supported_video_mime("video/mp4"));
        assert!(is_supported_video_mime("application/mp4"));
        assert!(is_supported_video_mime("video/x-matroska"));
        assert!(is_supported_video_mime("application/x-matroska"));
        assert!(is_supported_video_mime("video/webm"));
        assert!(is_supported_video_mime("video/quicktime"));
        assert!(is_supported_video_mime("video/mp2t"));
        assert!(is_supported_video_mime("video/ogg"));
        assert!(is_supported_video_mime("application/ogg"));
        assert!(is_supported_video_mime("video/3gpp"));
        assert!(is_supported_video_mime("video/3gpp2"));
        assert!(
            validate_video_share_input(
                std::path::Path::new("movie.avi"),
                None,
                Some("video/x-msvideo"),
            )
            .is_err()
        );

        let image_item = MediaItem {
            infohash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            title: "photo.jpg".to_owned(),
            media_type: MediaType::Video,
            size_bytes: 123,
            mime_type: "image/jpeg".to_owned(),
            duration_secs: None,
        };
        assert!(!is_valid_video_catalog_item(&image_item));

        let dead_iso_item = MediaItem {
            infohash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            title: "bluray.ISO".to_owned(),
            media_type: MediaType::Video,
            size_bytes: 4096,
            mime_type: "application/x-iso9660-image".to_owned(),
            duration_secs: None,
        };
        assert!(!is_valid_video_catalog_item(&dead_iso_item));

        let mkv_item = MediaItem {
            infohash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            title: "movie.MKV".to_owned(),
            media_type: MediaType::Video,
            size_bytes: 4096,
            mime_type: "application/x-matroska".to_owned(),
            duration_secs: None,
        };
        assert!(is_valid_video_catalog_item(&mkv_item));
    }

    #[tokio::test]
    async fn hq_telemetry_ingestion_endpoint_accepts_remote_batches() {
        use crate::telemetry::{LogEvent, LogLevel, LogPlatform, LogSubsystem, TelemetryStore};
        use std::collections::BTreeMap;

        let store = TelemetryStore::new("pc-hq-1", "PC HQ", LogPlatform::Pc);
        let state = CatalogState::new(true, 51413);
        state.set_telemetry_store(Some(Arc::new(store.clone())));

        let mut server = CatalogServer::start(0, state).await.expect("start HQ catalog");
        let port = server.port();

        let detailed = fetch_peer_catalog_detailed("127.0.0.1", port, Duration::from_secs(3))
            .await
            .expect("fetch detailed catalog");
        assert!(detailed.is_hq, "HQ header x-triangle-hq should be advertised");

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("http://127.0.0.1:{port}/api/telemetry/logs"))
            .json(&vec![LogEvent {
                id: 0,
                timestamp_ms: 1_700_000_000_123,
                hq_received_ms: 0,
                node_id: "phone-1".to_owned(),
                node_name: "I2302".to_owned(),
                platform: LogPlatform::Android,
                level: LogLevel::Info,
                subsystem: LogSubsystem::Player,
                message: "DISCONTINUITY_REASON_SEEK".to_owned(),
                details: BTreeMap::from([("seek_ms".to_owned(), "82".to_owned())]),
            }])
            .send()
            .await
            .expect("post telemetry logs");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let ack: TelemetryIngestResponse = resp.json().await.expect("parse ack");
        assert_eq!(ack.accepted, 1);

        let snap = store.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].node_name, "I2302");
        assert_eq!(snap[0].details.get("client_ip").map(String::as_str), Some("127.0.0.1"));

        server.shutdown().await;
    }
}
