pub mod bridge;
pub mod catalog;
pub mod discovery;
pub mod error;
pub mod swarm;
pub mod telemetry;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use librqbit_sha1_wrapper::{ISha1, Sha1 as TorrentSha1};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

pub use catalog::{
    BLOCKED_IMAGE_EXTENSIONS, MediaItem, MediaType, SUPPORTED_VIDEO_EXTENSIONS, ThumbnailProvider,
    fetch_peer_thumbnail, infer_video_mime_from_name, infer_video_mime_type,
    is_blocked_image_extension, is_supported_video_extension, is_supported_video_path,
    is_valid_video_catalog_item,
};
pub use discovery::PeerInfo;
pub use error::TriangleError;
pub use swarm::{DEFAULT_RAM_BUFFER_BYTES, SwarmStats};
pub use telemetry::{
    LogEvent, LogLevel, LogPlatform, LogSubsystem, TELEMETRY_RING_CAPACITY, TelemetryNodeSummary,
    TelemetryStore,
};

use bridge::{BridgeState, HttpBridge};
use catalog::{
    CatalogServer, CatalogState, RawMediaSource, fetch_peer_catalog,
    fetch_peer_catalog_detailed, validate_video_share_input,
};
use discovery::DiscoveryService;
use swarm::{SwarmConfig, SwarmManager};

/// FFI-friendly configuration for starting a [`TriangleNode`].
#[derive(Debug, Clone)]
pub struct NodeConfig {
    /// UUID v4 string; generated automatically if empty.
    pub node_id: String,
    /// Human-readable device name advertised via mDNS.
    pub device_name: String,
    /// Bounded RAM buffer capacity for streamed media (default 64 MiB).
    pub max_ram_buffer_bytes: u64,
    /// BitTorrent TCP listen port (`0` = ephemeral OS-assigned port).
    pub bt_listen_port: u16,
    /// HTTP catalog server port (`0` = ephemeral OS-assigned port).
    pub catalog_port: u16,
    /// Localhost HTTP Range bridge port (`0` = ephemeral OS-assigned port).
    pub bridge_port: u16,
    /// Whether this node initially shares/seeds local media.
    pub sharing_enabled: bool,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            node_id: uuid::Uuid::new_v4().to_string(),
            device_name: "Triangle Node".to_owned(),
            max_ram_buffer_bytes: DEFAULT_RAM_BUFFER_BYTES,
            bt_listen_port: 0,
            catalog_port: 0,
            bridge_port: 0,
            sharing_enabled: true,
        }
    }
}

/// High-level symmetric LAN node facade (FFI-friendly for future UniFFI / JNI bindings).
pub struct TriangleNode {
    node_id: String,
    device_name: String,
    catalog_state: CatalogState,
    catalog_port: u16,
    catalog_server: Mutex<CatalogServer>,
    discovery: Arc<DiscoveryService>,
    monitor_task: JoinHandle<()>,
    swarm: Arc<SwarmManager>,
    bridge_port: u16,
    bridge_state: Arc<BridgeState>,
    bridge: Mutex<HttpBridge>,
    active_direct_infohash: std::sync::RwLock<Option<String>>,
}

impl Drop for TriangleNode {
    fn drop(&mut self) {
        self.monitor_task.abort();
    }
}

impl TriangleNode {
    /// Starts the LAN-only BitTorrent swarm, localhost HTTP Range bridge, HTTP catalog, and mDNS discovery.
    pub async fn start(config: NodeConfig) -> Result<Self, TriangleError> {
        Self::start_with_telemetry(config, None).await
    }

    /// Starts a [`TriangleNode`] and optionally binds an HQ [`TelemetryStore`] to expose
    /// `POST /api/telemetry/logs` and advertise HQ telemetry readiness over LAN discovery.
    pub async fn start_with_telemetry(
        mut config: NodeConfig,
        hq_telemetry: Option<Arc<TelemetryStore>>,
    ) -> Result<Self, TriangleError> {
        if config.node_id.trim().is_empty() {
            config.node_id = uuid::Uuid::new_v4().to_string();
        }
        if config.device_name.trim().is_empty() {
            config.device_name = "Triangle Node".to_owned();
        }
        if config.max_ram_buffer_bytes == 0 {
            return Err(TriangleError::InvalidConfig {
                reason: "max_ram_buffer_bytes must be greater than zero".to_owned(),
            });
        }

        let is_hq = hq_telemetry.is_some();
        if let Some(ref store) = hq_telemetry {
            store.set_local_identity(&config.node_id, &config.device_name, LogPlatform::Pc);
        }

        let swarm = Arc::new(
            SwarmManager::new(SwarmConfig {
                max_ram_buffer_bytes: config.max_ram_buffer_bytes,
                bt_listen_port: config.bt_listen_port,
                sharing_enabled: config.sharing_enabled,
            })
            .await?,
        );

        let bridge = HttpBridge::start(config.bridge_port, Arc::clone(&swarm)).await?;

        let catalog_state = CatalogState::new(config.sharing_enabled, swarm.bt_listen_port());
        catalog_state.set_telemetry_store(hq_telemetry);
        let catalog_server = CatalogServer::start(config.catalog_port, catalog_state.clone()).await?;

        let bt_port = match swarm.bt_listen_port() {
            0 => None,
            port => Some(port),
        };
        let discovery = Arc::new(DiscoveryService::start_with_bt_port_and_role(
            config.node_id.clone(),
            config.device_name.clone(),
            catalog_server.port(),
            bt_port,
            is_hq,
        )?);

        tracing::info!(
            subsystem = "system",
            node_id = %config.node_id,
            device_name = %config.device_name,
            catalog_port = catalog_server.port(),
            bridge_port = bridge.port(),
            bt_port = swarm.bt_listen_port(),
            max_ram_mb = config.max_ram_buffer_bytes / (1024 * 1024),
            sharing_enabled = config.sharing_enabled,
            is_hq,
            "started TriangleNode"
        );

        let discovery_weak = Arc::downgrade(&discovery);
        let monitor_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(5));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                let Some(disc) = discovery_weak.upgrade() else {
                    break;
                };

                // Verify peers recently removed by mDNS TTL expiry: if they still answer `/catalog`
                // over unicast TCP (e.g. phone screen-locked while AP filtered multicast), restore them.
                let removed = disc.recently_removed_peers();
                if !removed.is_empty() {
                    let disc_probes = removed.into_iter().map(|mut peer| {
                        let d = Arc::clone(&disc);
                        async move {
                            match fetch_peer_catalog_detailed(
                                &peer.host,
                                peer.catalog_port,
                                Duration::from_secs(2),
                            )
                            .await
                            {
                                Ok(detailed) => {
                                    if let Some(p) = detailed.bt_port {
                                        peer.bt_port = Some(p);
                                    }
                                    d.mark_peer_hq(&peer.node_id, detailed.is_hq);
                                    d.restore_peer(peer);
                                    true
                                }
                                Err(_) => {
                                    d.evict_recently_removed(&peer.node_id);
                                    false
                                }
                            }
                        }
                    });
                    let results = futures_util::future::join_all(disc_probes).await;
                    if results.into_iter().any(|restored| restored) {
                        disc.refresh();
                    }
                }

                // Warm missing BitTorrent listen-port hints proactively in the background.
                let missing_bt: Vec<PeerInfo> = disc
                    .peers()
                    .into_iter()
                    .filter(|p| p.bt_port.is_none())
                    .collect();
                if !missing_bt.is_empty() {
                    let warm_futs = missing_bt.into_iter().map(|peer| {
                        let d = Arc::clone(&disc);
                        async move {
                            if let Ok(detailed) = fetch_peer_catalog_detailed(
                                &peer.host,
                                peer.catalog_port,
                                Duration::from_secs(2),
                            )
                            .await
                            {
                                d.mark_peer_hq(&peer.node_id, detailed.is_hq);
                                d.touch_peer(&peer.node_id, detailed.bt_port);
                                tracing::debug!(
                                    subsystem = "peer",
                                    peer_node_id = %peer.node_id,
                                    peer_name = %peer.device_name,
                                    peer_ip = %peer.host,
                                    latency_ms = detailed.latency_ms,
                                    items = detailed.items.len(),
                                    bt_port = ?detailed.bt_port,
                                    is_hq = detailed.is_hq,
                                    "peer catalog warm probe ok"
                                );
                            }
                        }
                    });
                    futures_util::future::join_all(warm_futs).await;
                }
            }
        });

        let bridge_port = bridge.port();
        let bridge_state = bridge.state();
        let catalog_port = catalog_server.port();

        Ok(Self {
            node_id: config.node_id,
            device_name: config.device_name,
            catalog_state,
            catalog_port,
            catalog_server: Mutex::new(catalog_server),
            discovery,
            monitor_task,
            swarm,
            bridge_port,
            bridge_state,
            bridge: Mutex::new(bridge),
            active_direct_infohash: std::sync::RwLock::new(None),
        })
    }

    pub fn node_id(&self) -> String {
        self.node_id.clone()
    }

    pub fn device_name(&self) -> String {
        self.device_name.clone()
    }

    pub async fn catalog_port(&self) -> u16 {
        self.catalog_server.lock().await.port()
    }

    pub async fn bridge_port(&self) -> u16 {
        self.bridge.lock().await.port()
    }

    pub fn bt_listen_port(&self) -> u16 {
        self.swarm.bt_listen_port()
    }

    pub fn is_sharing_enabled(&self) -> bool {
        self.catalog_state.is_sharing_enabled()
    }

    /// Toggles sharing (seeding + catalog visibility) on or off without interrupting active streams.
    pub async fn set_sharing_enabled(&self, enabled: bool) -> Result<(), TriangleError> {
        self.catalog_state.set_sharing_enabled(enabled);
        self.swarm.set_sharing_enabled(enabled).await
    }

    /// Shares a local media file read-only on the LAN with zero-hash instant mounting
    /// (exposing it immediately on `/catalog` and `/raw/{id}` without reading file contents).
    pub async fn share_local_file(
        &self,
        file_path: String,
        title: Option<String>,
        media_type: MediaType,
        mime_type: Option<String>,
    ) -> Result<MediaItem, TriangleError> {
        let path_buf = PathBuf::from(&file_path);
        validate_video_share_input(&path_buf, title.as_deref(), mime_type.as_deref())?;

        let metadata = tokio::fs::metadata(&path_buf).await.map_err(|err| TriangleError::Io {
            reason: format!("cannot stat source file {file_path}: {err}"),
        })?;
        if !metadata.is_file() {
            return Err(TriangleError::InvalidConfig {
                reason: format!("path is not a regular file: {file_path}"),
            });
        }

        let size_bytes = metadata.len();
        let modified_unix = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let default_title = path_buf
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("media")
            .to_owned();
        let final_title = title.filter(|t| !t.trim().is_empty()).unwrap_or(default_title);
        let final_mime = mime_type
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| {
                let by_title = infer_video_mime_from_name(&final_title);
                if by_title != "application/octet-stream" {
                    by_title.to_owned()
                } else {
                    infer_video_mime_type(&path_buf).to_owned()
                }
            });

        let canonical_identity = std::fs::canonicalize(&path_buf)
            .unwrap_or_else(|_| path_buf.clone())
            .to_string_lossy()
            .into_owned();
        let media_id = compute_instant_media_id(
            size_bytes,
            modified_unix,
            &canonical_identity,
            &final_title,
        );

        let item = MediaItem {
            infohash: media_id.clone(),
            title: final_title,
            media_type,
            size_bytes,
            mime_type: final_mime.clone(),
            duration_secs: None,
        };

        self.catalog_state.upsert_raw_source(
            &media_id,
            RawMediaSource {
                source_path: path_buf,
                total_length: size_bytes,
                mime_type: final_mime,
            },
        );
        self.catalog_state.upsert_item(item.clone());
        Ok(item)
    }

    /// Removes a previously shared media item from `/catalog` and `/raw/{id}` and stops seeding it.
    pub async fn unshare_media(&self, infohash: String) -> Result<(), TriangleError> {
        self.catalog_state.remove_item(&infohash);
        self.catalog_state.remove_raw_source(&infohash);
        self.catalog_state.remove_thumbnail(&infohash);
        self.swarm.remove_media(&infohash).await
    }

    /// Stores a `240x135` JPEG thumbnail in the node's 64-entry RAM cache for `GET /thumb/{infohash}`.
    pub fn set_thumbnail(&self, infohash: String, jpeg_bytes: Vec<u8>) {
        self.catalog_state.set_thumbnail(&infohash, jpeg_bytes);
    }

    /// Attaches a video duration (in seconds) to a shared catalog entry.
    pub fn set_media_duration(&self, infohash: String, duration_secs: u64) {
        self.catalog_state.set_media_duration(&infohash, duration_secs);
    }

    /// Reads a cached JPEG thumbnail from the node's RAM cache.
    pub fn get_thumbnail(&self, infohash: &str) -> Option<Vec<u8>> {
        self.catalog_state.get_thumbnail(infohash)
    }

    /// Registers an optional on-demand JPEG thumbnail provider for `GET /thumb/{infohash}` cache misses.
    pub fn set_thumbnail_provider(&self, provider: Option<ThumbnailProvider>) {
        self.catalog_state.set_thumbnail_provider(provider);
    }

    /// Fetches `GET /thumb/{infohash}` JPEG bytes from a discovered LAN peer (`3s` timeout).
    pub async fn fetch_peer_thumbnail(
        &self,
        node_id: String,
        infohash: String,
    ) -> Result<Option<Vec<u8>>, TriangleError> {
        let peer = self
            .discovery
            .get_peer(&node_id)
            .ok_or_else(|| TriangleError::Discovery {
                reason: format!("peer not found: {node_id}"),
            })?;
        fetch_peer_thumbnail(&peer.host, peer.catalog_port, &infohash).await
    }

    /// Returns the items currently registered in this node's local catalog.
    pub fn local_catalog(&self) -> Vec<MediaItem> {
        self.catalog_state.list_items()
    }

    /// Returns a snapshot of LAN peers currently discovered via mDNS.
    pub fn discovered_peers(&self) -> Vec<PeerInfo> {
        self.discovery.peers()
    }

    /// Triggers an immediate mDNS re-announcement and peer re-query.
    pub fn refresh_discovery(&self) {
        self.discovery.refresh();
    }

    /// Queries `GET /catalog` on a discovered peer by `node_id`.
    pub async fn fetch_peer_catalog(&self, node_id: String) -> Result<Vec<MediaItem>, TriangleError> {
        let peer = self
            .discovery
            .get_peer(&node_id)
            .ok_or_else(|| TriangleError::Discovery {
                reason: format!("peer not found: {node_id}"),
            })?;
        let detailed = fetch_peer_catalog_detailed(
            &peer.host,
            peer.catalog_port,
            Duration::from_secs(5),
        )
        .await?;
        self.discovery.mark_peer_hq(&node_id, detailed.is_hq);
        if let Some(port) = detailed.bt_port {
            self.discovery.set_peer_bt_port(&node_id, port);
        }
        Ok(detailed.items)
    }

    /// Queries `GET /catalog` along with RTT latency and HQ metadata.
    pub async fn fetch_peer_catalog_with_rtt(
        &self,
        node_id: String,
    ) -> Result<(Vec<MediaItem>, u64, bool), TriangleError> {
        let peer = self
            .discovery
            .get_peer(&node_id)
            .ok_or_else(|| TriangleError::Discovery {
                reason: format!("peer not found: {node_id}"),
            })?;
        let detailed = fetch_peer_catalog_detailed(
            &peer.host,
            peer.catalog_port,
            Duration::from_secs(5),
        )
        .await?;
        self.discovery.mark_peer_hq(&node_id, detailed.is_hq);
        if let Some(port) = detailed.bt_port {
            self.discovery.set_peer_bt_port(&node_id, port);
        }
        Ok((detailed.items, detailed.latency_ms, detailed.is_hq))
    }

    /// Returns `http://<host>:<catalog_port>` base URLs for discovered PC HQ peers.
    pub fn hq_endpoints(&self) -> Vec<String> {
        self.discovery.hq_endpoints()
    }

    /// Attaches a local telemetry ring buffer for recording `/raw/{id}` HTTP server events
    /// on non-HQ nodes (e.g. Android) without exposing HQ log ingestion.
    pub fn set_local_raw_telemetry(&self, store: Option<Arc<TelemetryStore>>) {
        self.catalog_state.set_local_raw_telemetry(store);
    }

    /// Queries `GET /catalog` on an explicit LAN `host:port` (useful when bypassing mDNS in tests).
    pub async fn fetch_catalog_from_addr(
        &self,
        host: String,
        catalog_port: u16,
    ) -> Result<(Vec<MediaItem>, Option<u16>), TriangleError> {
        fetch_peer_catalog(&host, catalog_port).await
    }

    /// Returns the direct peer `/raw/{id}` HTTP Range URL when a peer `catalog_port` is resolved,
    /// bypassing the localhost proxy hop; falls back to the local bridge for local/P2P swarming.
    pub async fn prepare_stream(
        &self,
        item: MediaItem,
        peer_node_id: Option<String>,
    ) -> Result<String, TriangleError> {
        if !is_valid_video_catalog_item(&item) {
            return Err(TriangleError::InvalidConfig {
                reason: format!("unsupported or non-video media item: {}", item.title),
            });
        }

        let infohash = item.infohash.trim().to_ascii_lowercase();
        if let Some(ref id) = peer_node_id {
            let peer = self.discovery.get_peer(id).or_else(|| {
                self.discovery
                    .recently_removed_peers()
                    .into_iter()
                    .find(|candidate| candidate.node_id == *id)
            });

            let Some(peer) = peer else {
                tracing::warn!(
                    infohash = %infohash,
                    title = %item.title,
                    peer_node_id = %id,
                    "refusing stream preparation: LAN peer endpoint unavailable for direct HTTP Range"
                );
                return Err(TriangleError::Discovery {
                    reason: format!(
                        "peer {id} endpoint unavailable for direct HTTP Range streaming"
                    ),
                });
            };

            if peer.catalog_port > 0 && !peer.host.trim().is_empty() {
                let host = format_host_for_url(&peer.host);
                let direct_url = format!("http://{host}:{}/raw/{infohash}", peer.catalog_port);
                tracing::info!(
                    infohash = %infohash,
                    title = %item.title,
                    size_bytes = item.size_bytes,
                    peer_node_id = %id,
                    peer_name = %peer.device_name,
                    direct_url = %direct_url,
                    "prepared direct peer /raw LAN stream (localhost bridge bypassed)"
                );
                self.bridge_state.stop_all_raw_streams();
                let _ = self.swarm.stop_all_receiver_streams().await;
                if let Ok(mut guard) = self.active_direct_infohash.write() {
                    *guard = Some(infohash);
                }
                return Ok(direct_url);
            }

            if let Some(bt_port) = peer.bt_port {
                let host = format_host_for_url(&peer.host);
                if let Ok(addr) = format!("{host}:{bt_port}").parse::<SocketAddr>() {
                    tracing::info!(
                        infohash = %infohash,
                        title = %item.title,
                        peer_node_id = %id,
                        peer_addr = %addr,
                        "peer catalog_port unavailable; falling back to localhost bridge P2P swarm"
                    );
                    return self.prepare_stream_with_peers(item, vec![addr]).await;
                }
            }

            tracing::warn!(
                infohash = %infohash,
                title = %item.title,
                peer_node_id = %id,
                "refusing stream preparation: LAN peer has no usable catalog_port or bt_port"
            );
            return Err(TriangleError::Discovery {
                reason: format!(
                    "peer {id} endpoint unavailable for direct HTTP Range streaming"
                ),
            });
        }

        if let Ok(mut guard) = self.active_direct_infohash.write() {
            *guard = None;
        }

        if self.catalog_state.get_raw_source(&infohash).is_some() {
            let upstream_url = format!("http://127.0.0.1:{}/raw/{infohash}", self.catalog_port);
            let bridge_url = format!("http://127.0.0.1:{}/stream/{infohash}", self.bridge_port);
            tracing::info!(
                infohash = %infohash,
                title = %item.title,
                size_bytes = item.size_bytes,
                upstream_url = %upstream_url,
                bridge_url = %bridge_url,
                "prepared local direct HTTP Range stream"
            );
            let _ = self.swarm.stop_all_receiver_streams().await;
            self.bridge_state.register_raw_stream(&item, upstream_url);
            return Ok(bridge_url);
        }

        tracing::warn!(
            infohash = %infohash,
            title = %item.title,
            "falling back to librqbit swarm preparation because no peer_node_id or local raw source was given"
        );
        self.prepare_stream_with_peers(item, Vec::new()).await
    }

    /// Starts a RAM-only swarm receiver with explicit LAN `SocketAddr` hints.
    pub async fn prepare_stream_with_peers(
        &self,
        item: MediaItem,
        peer_addrs: Vec<SocketAddr>,
    ) -> Result<String, TriangleError> {
        if !is_valid_video_catalog_item(&item) {
            return Err(TriangleError::InvalidConfig {
                reason: format!("unsupported or non-video media item: {}", item.title),
            });
        }
        let infohash = item.infohash.to_ascii_lowercase();
        if let Ok(mut guard) = self.active_direct_infohash.write() {
            *guard = None;
        }
        self.bridge_state.stop_all_raw_streams();
        self.swarm.start_stream(&item, peer_addrs).await?;
        Ok(format!("http://127.0.0.1:{}/stream/{infohash}", self.bridge_port))
    }

    /// Stops a non-seeding receiver stream cleanly, releasing RAM and peer slots.
    pub async fn stop_stream(&self, infohash: String) -> Result<(), TriangleError> {
        let key = infohash.trim().to_ascii_lowercase();
        if let Ok(mut guard) = self.active_direct_infohash.write()
            && guard.as_deref() == Some(key.as_str())
        {
            *guard = None;
        }
        self.bridge_state.stop_raw_stream(&infohash);
        self.swarm.stop_stream(&infohash).await
    }

    /// Stops all active non-seeding receiver streams without touching locally seeded files.
    pub async fn stop_active_streams(&self) -> Result<(), TriangleError> {
        if let Ok(mut guard) = self.active_direct_infohash.write() {
            *guard = None;
        }
        self.bridge_state.stop_all_raw_streams();
        self.swarm.stop_all_receiver_streams().await
    }

    /// Returns live RAM buffer & peer statistics for a shared or streamed torrent.
    pub fn swarm_stats(&self, infohash: String) -> Result<SwarmStats, TriangleError> {
        self.swarm.stats(&infohash)
    }

    /// Returns infohashes of currently active non-seeding receiver streams.
    pub fn active_receiver_infohashes(&self) -> Vec<String> {
        let mut active = self.bridge_state.active_raw_infohashes();
        if let Ok(guard) = self.active_direct_infohash.read()
            && let Some(ih) = guard.as_ref()
            && !active.contains(ih)
        {
            active.push(ih.clone());
        }
        for ih in self.swarm.active_receiver_infohashes() {
            if !active.contains(&ih) {
                active.push(ih);
            }
        }
        active.sort();
        active
    }

    /// Returns the peak RAM bytes ever held in `RamRingCache` for `infohash`.
    pub fn peak_ram_bytes(&self, infohash: &str) -> u64 {
        self.swarm.peak_ram_bytes(infohash)
    }

    /// Returns aggregate `(resident_bytes, capacity_bytes)` across active RAM ring caches.
    pub fn total_ram_buffer_bytes(&self) -> (u64, u64) {
        self.swarm.total_ram_usage_bytes()
    }

    /// Gracefully shuts down mDNS, HTTP servers, and the BitTorrent session within a 500ms budget.
    pub async fn shutdown(&self) -> Result<(), TriangleError> {
        tracing::info!(
            subsystem = "system",
            node_id = %self.node_id,
            device_name = %self.device_name,
            "shutting down TriangleNode"
        );
        self.monitor_task.abort();
        let discovery = Arc::clone(&self.discovery);
        let catalog_fut = async { self.catalog_server.lock().await.shutdown().await };
        let bridge_fut = async { self.bridge.lock().await.shutdown().await };
        let swarm_fut = self.swarm.shutdown();
        let discovery_fut = async move {
            let _ = tokio::task::spawn_blocking(move || discovery.shutdown()).await;
        };

        if tokio::time::timeout(
            std::time::Duration::from_millis(500),
            async {
                tokio::join!(discovery_fut, catalog_fut, bridge_fut, swarm_fut);
            },
        )
        .await
        .is_err()
        {
            tracing::warn!("TriangleNode::shutdown exceeded 500ms graceful budget; continuing exit");
        }
        Ok(())
    }
}

fn compute_instant_media_id(
    file_size: u64,
    modified_unix: u64,
    canonical_identity: &str,
    title: &str,
) -> String {
    let mut sha1 = TorrentSha1::new();
    sha1.update(b"triangle-raw-v1:");
    sha1.update(&file_size.to_le_bytes());
    sha1.update(&modified_unix.to_le_bytes());
    sha1.update(canonical_identity.as_bytes());
    sha1.update(&[0u8]);
    sha1.update(title.as_bytes());
    let digest = sha1.finish();
    let mut hex = String::with_capacity(40);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn format_host_for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Empty};
    use hyper::header::RANGE;
    use hyper::{Method, Request, StatusCode};
    use hyper_util::client::legacy::Client;
    use hyper_util::rt::TokioExecutor;
    use sha2::{Digest, Sha256};

    async fn http_get_bytes(
        url: &str,
        range_header: Option<&str>,
    ) -> (StatusCode, Option<String>, Vec<u8>) {
        let client = Client::builder(TokioExecutor::new()).build_http::<Empty<bytes::Bytes>>();
        let mut builder = Request::builder().method(Method::GET).uri(url);
        if let Some(r) = range_header {
            builder = builder.header(RANGE, r);
        }
        let req = builder.body(Empty::<bytes::Bytes>::new()).expect("build req");
        let resp = client.request(req).await.expect("send HTTP request");
        let status = resp.status();
        let content_range = resp
            .headers()
            .get(hyper::header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let body = resp
            .into_body()
            .collect()
            .await
            .expect("collect body")
            .to_bytes()
            .to_vec();
        (status, content_range, body)
    }

    #[tokio::test]
    async fn streams_larger_than_ram_cap_and_backward_seeks_across_evicted_pieces() {
        const FILE_SIZE: usize = 8 * 1024 * 1024;
        const RAM_CAP: u64 = 2 * 1024 * 1024;

        // Deterministic 8 MiB payload so every offset has distinct content.
        let mut source_data = vec![0u8; FILE_SIZE];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for chunk in source_data.as_chunks_mut::<8>().0 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            chunk.copy_from_slice(&state.to_le_bytes());
        }
        let expected_sha256: [u8; 32] = Sha256::digest(&source_data).into();

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let source_path = temp_dir.path().join("large_sample.mp4");
        tokio::fs::write(&source_path, &source_data)
            .await
            .expect("write source file");

        let seeder = TriangleNode::start(NodeConfig {
            device_name: "Test Seeder".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start seeder");

        let leecher = TriangleNode::start(NodeConfig {
            device_name: "Test Leecher".to_owned(),
            max_ram_buffer_bytes: RAM_CAP,
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start leecher");

        let item = seeder
            .swarm
            .share_file(
                source_path.to_string_lossy().into_owned(),
                Some("Large Sample".to_owned()),
                MediaType::Video,
                Some("video/mp4".to_owned()),
            )
            .await
            .expect("share local file via swarm");

        let seeder_addr = SocketAddr::from(([127, 0, 0, 1], seeder.bt_listen_port()));
        let stream_url = leecher
            .prepare_stream_with_peers(item.clone(), vec![seeder_addr])
            .await
            .expect("prepare stream");

        // 1. Stream full 8 MiB sequentially (forces multiple RAM evictions).
        let (status, _, full_body) = http_get_bytes(&stream_url, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(full_body.len(), FILE_SIZE);
        let actual_sha256: [u8; 32] = Sha256::digest(&full_body).into();
        assert_eq!(actual_sha256, expected_sha256, "full stream SHA-256 mismatch");

        // 2. Immediately backward-seek via HTTP 206 into evicted ranges.
        let seek_ranges: [(usize, usize); 3] = [
            (2 * 1024 * 1024 + 123, 2 * 1024 * 1024 + 262_143),
            (512 * 1024, 786_431),
            (1024 * 1024 + 4096, 1_572_863),
        ];

        for (start, end) in seek_ranges {
            let range_hdr = format!("bytes={start}-{end}");
            let (range_status, content_range, slice) =
                http_get_bytes(&stream_url, Some(&range_hdr)).await;
            assert_eq!(range_status, StatusCode::PARTIAL_CONTENT);
            assert_eq!(
                content_range.as_deref(),
                Some(format!("bytes {start}-{end}/{FILE_SIZE}").as_str())
            );
            assert_eq!(
                slice.as_slice(),
                &source_data[start..=end],
                "backward seek mismatch for {range_hdr}"
            );
        }

        // 3. Verify RAM cap was strictly respected and no extra files were written to temp_dir.
        let peak_ram = leecher.swarm.peak_ram_bytes(&item.infohash);
        assert!(
            peak_ram <= RAM_CAP,
            "peak RAM {peak_ram} exceeded cap {RAM_CAP}"
        );
        let stats = leecher
            .swarm_stats(item.infohash.clone())
            .expect("swarm stats");
        assert!(stats.ram_cached_bytes <= RAM_CAP);

        let dir_entries: Vec<_> = std::fs::read_dir(temp_dir.path())
            .expect("read temp_dir")
            .collect();
        assert_eq!(dir_entries.len(), 1, "leecher must not write files to disk");

        leecher.shutdown().await.expect("shutdown leecher");
        seeder.shutdown().await.expect("shutdown seeder");
    }

    async fn http_get_and_drop_early(url: &str, range_header: &str) {
        use http_body_util::BodyExt;
        let client = Client::builder(TokioExecutor::new()).build_http::<Empty<bytes::Bytes>>();
        let req = Request::builder()
            .method(Method::GET)
            .uri(url)
            .header(RANGE, range_header)
            .body(Empty::<bytes::Bytes>::new())
            .expect("build early-drop req");
        if let Ok(mut resp) = client.request(req).await {
            let _ = resp.body_mut().frame().await;
            drop(resp);
        }
    }

    #[tokio::test]
    async fn concurrent_http_range_seeks_and_abrupt_drops_remain_consistent() {
        const FILE_SIZE: usize = 8 * 1024 * 1024;
        const RAM_CAP: u64 = 2 * 1024 * 1024;

        let mut source_data = vec![0u8; FILE_SIZE];
        let mut state: u64 = 0xD1B5_4A32_D192_ED03;
        for chunk in source_data.as_chunks_mut::<8>().0 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            chunk.copy_from_slice(&state.to_le_bytes());
        }

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let source_path = temp_dir.path().join("concurrent_sample.mp4");
        tokio::fs::write(&source_path, &source_data)
            .await
            .expect("write source file");

        let seeder = TriangleNode::start(NodeConfig {
            device_name: "Stress Seeder".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start seeder");

        let leecher = TriangleNode::start(NodeConfig {
            device_name: "Stress Leecher".to_owned(),
            max_ram_buffer_bytes: RAM_CAP,
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start leecher");

        let item = seeder
            .swarm
            .share_file(
                source_path.to_string_lossy().into_owned(),
                Some("Stress Sample".to_owned()),
                MediaType::Video,
                Some("video/mp4".to_owned()),
            )
            .await
            .expect("share local file via swarm");

        let seeder_addr = SocketAddr::from(([127, 0, 0, 1], seeder.bt_listen_port()));
        let stream_url = leecher
            .prepare_stream_with_peers(item.clone(), vec![seeder_addr])
            .await
            .expect("prepare stream");

        // 4 concurrent overlapping HTTP 206 ranges + abrupt drops & rapid seeks in parallel.
        let r1 = (0usize, 1_572_863usize); // 0 .. 1.5 MiB
        let r2 = (1_048_576usize, 3_145_727usize); // 1.0 .. 3.0 MiB (overlaps r1)
        let r3 = (2_621_440usize, 5_242_879usize); // 2.5 .. 5.0 MiB (overlaps r2, forces eviction)
        let r4 = (6_291_456usize, FILE_SIZE - 1); // 6.0 .. 8.0 MiB (footer / moov)

        let url1 = stream_url.clone();
        let url2 = stream_url.clone();
        let url3 = stream_url.clone();
        let url4 = stream_url.clone();
        let url_churn = stream_url.clone();

        let h1 = format!("bytes={}-{}", r1.0, r1.1);
        let h2 = format!("bytes={}-{}", r2.0, r2.1);
        let h3 = format!("bytes={}-{}", r3.0, r3.1);
        let h4 = format!("bytes={}-{}", r4.0, r4.1);

        let (res1, res2, res3, res4, ()) = tokio::join!(
            http_get_bytes(&url1, Some(&h1)),
            http_get_bytes(&url2, Some(&h2)),
            http_get_bytes(&url3, Some(&h3)),
            http_get_bytes(&url4, Some(&h4)),
            async move {
                // Abrupt connection drops + rapid forward/backward probes.
                http_get_and_drop_early(&url_churn, "bytes=524288-2097151").await;
                http_get_and_drop_early(&url_churn, "bytes=4194304-6291455").await;
                http_get_and_drop_early(&url_churn, "bytes=131072-1048575").await;
            }
        );

        for ((start, end), (status, content_range, body)) in
            [(r1, res1), (r2, res2), (r3, res3), (r4, res4)]
        {
            assert_eq!(
                status,
                StatusCode::PARTIAL_CONTENT,
                "unexpected status for {start}-{end}"
            );
            assert_eq!(
                content_range.as_deref(),
                Some(format!("bytes {start}-{end}/{FILE_SIZE}").as_str())
            );
            assert_eq!(
                body.as_slice(),
                &source_data[start..=end],
                "byte-for-byte mismatch for concurrent range {start}-{end}"
            );
        }

        // Rapid backward seek after all concurrent streams & churn finish.
        let back = (262_144usize, 786_431usize);
        let (back_status, _, back_body) =
            http_get_bytes(&stream_url, Some(&format!("bytes={}-{}", back.0, back.1))).await;
        assert_eq!(back_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(back_body.as_slice(), &source_data[back.0..=back.1]);

        let peak_ram = leecher.swarm.peak_ram_bytes(&item.infohash);
        assert!(
            peak_ram <= RAM_CAP,
            "peak RAM {peak_ram} exceeded cap {RAM_CAP}"
        );

        leecher.shutdown().await.expect("shutdown leecher");
        seeder.shutdown().await.expect("shutdown seeder");
    }

    fn generate_deterministic_bytes(len: usize, seed: u64) -> Vec<u8> {
        let mut data = vec![0u8; len];
        let mut state = seed;
        for chunk in data.as_chunks_mut::<8>().0 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            chunk.copy_from_slice(&state.to_le_bytes());
        }
        data
    }

    #[tokio::test]
    async fn eof_moov_mp4_immediate_tail_seek_and_clean_stream_switch() {
        const FILE_SIZE: usize = 16 * 1024 * 1024;
        const RANGE_WINDOW: usize = 256 * 1024;

        let file1_data = generate_deterministic_bytes(FILE_SIZE, 0xA11C_E001_5EED_0001);
        let file2_data = generate_deterministic_bytes(FILE_SIZE, 0xB22D_F002_5EED_0002);

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let file1_path = temp_dir.path().join("eof_moov_1.mp4");
        let file2_path = temp_dir.path().join("eof_moov_2.mp4");
        tokio::fs::write(&file1_path, &file1_data)
            .await
            .expect("write file1");
        tokio::fs::write(&file2_path, &file2_data)
            .await
            .expect("write file2");

        let seeder = TriangleNode::start(NodeConfig {
            device_name: "MP4 Seeder".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start seeder");

        let leecher = TriangleNode::start(NodeConfig {
            device_name: "MP4 Leecher".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start leecher");

        let item1 = seeder
            .swarm
            .share_file(
                file1_path.to_string_lossy().into_owned(),
                Some("EOF Moov 1".to_owned()),
                MediaType::Video,
                Some("video/mp4".to_owned()),
            )
            .await
            .expect("share file1 via swarm");
        let item2 = seeder
            .swarm
            .share_file(
                file2_path.to_string_lossy().into_owned(),
                Some("EOF Moov 2".to_owned()),
                MediaType::Video,
                Some("video/mp4".to_owned()),
            )
            .await
            .expect("share file2 via swarm");
        seeder.catalog_state.upsert_item(item1.clone());
        seeder.catalog_state.upsert_item(item2.clone());

        let seeder_addr = SocketAddr::from(([127, 0, 0, 1], seeder.bt_listen_port()));
        let url1 = leecher
            .prepare_stream_with_peers(item1.clone(), vec![seeder_addr])
            .await
            .expect("prepare stream 1");

        // 1. Immediate EOF Range request for the final 256 KiB BEFORE reading byte 0.
        let eof_start = FILE_SIZE - RANGE_WINDOW;
        let eof_end = FILE_SIZE - 1;
        let (eof_status, eof_cr, eof_body) =
            http_get_bytes(&url1, Some(&format!("bytes={eof_start}-{eof_end}"))).await;
        assert_eq!(eof_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            eof_cr.as_deref(),
            Some(format!("bytes {eof_start}-{eof_end}/{FILE_SIZE}").as_str())
        );
        assert_eq!(Sha256::digest(&eof_body), Sha256::digest(&file1_data[eof_start..=eof_end]));

        // 2. Read byte 0..256 KiB after EOF probe.
        let head_end = RANGE_WINDOW - 1;
        let (head_status, head_cr, head_body) =
            http_get_bytes(&url1, Some(&format!("bytes=0-{head_end}"))).await;
        assert_eq!(head_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            head_cr.as_deref(),
            Some(format!("bytes 0-{head_end}/{FILE_SIZE}").as_str())
        );
        assert_eq!(Sha256::digest(&head_body), Sha256::digest(&file1_data[0..=head_end]));

        // 3. Seek into the middle of file 1.
        let mid_start = FILE_SIZE / 2 - RANGE_WINDOW / 2;
        let mid_end = mid_start + RANGE_WINDOW - 1;
        let (mid_status, mid_cr, mid_body) =
            http_get_bytes(&url1, Some(&format!("bytes={mid_start}-{mid_end}"))).await;
        assert_eq!(mid_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            mid_cr.as_deref(),
            Some(format!("bytes {mid_start}-{mid_end}/{FILE_SIZE}").as_str())
        );
        assert_eq!(Sha256::digest(&mid_body), Sha256::digest(&file1_data[mid_start..=mid_end]));
        assert_eq!(
            leecher.swarm.active_receiver_infohashes(),
            vec![item1.infohash.to_ascii_lowercase()]
        );

        // 4. Switch directly to file 2 and confirm file 1's receiver torrent was cleaned up.
        let url2 = leecher
            .prepare_stream_with_peers(item2.clone(), vec![seeder_addr])
            .await
            .expect("prepare stream 2");
        assert_eq!(
            leecher.swarm.active_receiver_infohashes(),
            vec![item2.infohash.to_ascii_lowercase()]
        );
        assert!(matches!(
            leecher.swarm_stats(item1.infohash.clone()),
            Err(TriangleError::NotFound { .. })
        ));
        assert_eq!(seeder.local_catalog().len(), 2);

        // Immediate EOF seek on file 2, then full stream SHA-256 verification.
        let (eof2_status, _, eof2_body) =
            http_get_bytes(&url2, Some(&format!("bytes={eof_start}-{eof_end}"))).await;
        assert_eq!(eof2_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            Sha256::digest(&eof2_body),
            Sha256::digest(&file2_data[eof_start..=eof_end])
        );

        let (full_status, _, full_body) = http_get_bytes(&url2, None).await;
        assert_eq!(full_status, StatusCode::OK);
        assert_eq!(full_body.len(), FILE_SIZE);
        assert_eq!(Sha256::digest(&full_body), Sha256::digest(&file2_data));

        // 5. Explicit stop_stream releases the active receiver torrent cleanly.
        leecher
            .stop_stream(item2.infohash.clone())
            .await
            .expect("stop stream 2");
        assert!(leecher.swarm.active_receiver_infohashes().is_empty());

        leecher.shutdown().await.expect("shutdown leecher");
        seeder.shutdown().await.expect("shutdown seeder");
    }

    #[tokio::test]
    async fn node_enforces_video_only_validation_and_cross_client_containers() {
        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let png_path = temp_dir.path().join("photo.png");
        let rmvb_path = temp_dir.path().join("movie.RMVB");
        let mkv_path = temp_dir.path().join("movie.MKV");
        let ts_path = temp_dir.path().join("broadcast.TS");
        tokio::fs::write(&png_path, b"not-a-video").await.unwrap();
        tokio::fs::write(&rmvb_path, vec![0x99; 4 * 1024]).await.unwrap();
        tokio::fs::write(&mkv_path, vec![0xAA; 64 * 1024]).await.unwrap();
        tokio::fs::write(&ts_path, vec![0xBB; 64 * 1024]).await.unwrap();

        let node = TriangleNode::start(NodeConfig {
            device_name: "ValidationNode".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start node");

        let img_res = node
            .share_local_file(
                png_path.to_string_lossy().into_owned(),
                None,
                MediaType::Video,
                None,
            )
            .await;
        assert!(img_res.is_err(), "images must be rejected");

        let rmvb_res = node
            .share_local_file(
                rmvb_path.to_string_lossy().into_owned(),
                None,
                MediaType::Video,
                None,
            )
            .await;
        assert!(rmvb_res.is_err(), "pruned dead format rmvb must be rejected");

        let mkv_item = node
            .share_local_file(
                mkv_path.to_string_lossy().into_owned(),
                None,
                MediaType::Video,
                None,
            )
            .await
            .expect("mkv should be accepted");
        assert_eq!(mkv_item.mime_type, "video/x-matroska");

        let ts_item = node
            .share_local_file(
                ts_path.to_string_lossy().into_owned(),
                None,
                MediaType::Video,
                None,
            )
            .await
            .expect("ts should be accepted");
        assert_eq!(ts_item.mime_type, "video/mp2t");

        let bad_stream = node
            .prepare_stream_with_peers(
                MediaItem {
                    infohash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                    title: "photo.jpg".to_owned(),
                    media_type: MediaType::Video,
                    size_bytes: 128,
                    mime_type: "image/jpeg".to_owned(),
                    duration_secs: None,
                },
                vec![],
            )
            .await;
        assert!(bad_stream.is_err(), "image streams must be rejected");

        node.refresh_discovery();
        node.shutdown().await.expect("shutdown node");
    }

    #[tokio::test]
    async fn zero_hash_mount_and_direct_http_range_bridge_playback() {
        const FILE_SIZE: usize = 4 * 1024 * 1024;
        const RANGE_WINDOW: usize = 128 * 1024;

        let file1_data = generate_deterministic_bytes(FILE_SIZE, 0x1111_2222_3333_4444);
        let file2_data = generate_deterministic_bytes(FILE_SIZE, 0x5555_6666_7777_8888);

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let file1_path = temp_dir.path().join("instant_1.mp4");
        let file2_path = temp_dir.path().join("instant_2.mkv");
        tokio::fs::write(&file1_path, &file1_data)
            .await
            .expect("write file1");
        tokio::fs::write(&file2_path, &file2_data)
            .await
            .expect("write file2");

        let seeder = TriangleNode::start(NodeConfig {
            device_name: "Direct Seeder".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start seeder");

        let leecher = TriangleNode::start(NodeConfig {
            device_name: "Direct Leecher".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start leecher");

        let mount_start = std::time::Instant::now();
        let item1 = seeder
            .share_local_file(
                file1_path.to_string_lossy().into_owned(),
                None,
                MediaType::Video,
                None,
            )
            .await
            .expect("share file1");
        let item2 = seeder
            .share_local_file(
                file2_path.to_string_lossy().into_owned(),
                None,
                MediaType::Video,
                None,
            )
            .await
            .expect("share file2");
        assert!(
            mount_start.elapsed() < Duration::from_millis(500),
            "zero-hash mounting took unexpectedly long: {:?}",
            mount_start.elapsed()
        );
        assert_eq!(item1.infohash.len(), 40);
        assert!(item1.infohash.chars().all(|c| c.is_ascii_hexdigit()));

        // Verify GET /catalog exposes both mounted items immediately.
        let (catalog_items, _) = leecher
            .fetch_catalog_from_addr("127.0.0.1".to_owned(), seeder.catalog_port().await)
            .await
            .expect("fetch catalog");
        assert_eq!(catalog_items.len(), 2);

        // Verify HEAD /raw/{id}, 206 Partial Content, and 416 Range Not Satisfiable on seeder.
        let raw_url1 = format!(
            "http://127.0.0.1:{}/raw/{}",
            seeder.catalog_port().await,
            item1.infohash
        );
        let client = Client::builder(TokioExecutor::new()).build_http::<Empty<bytes::Bytes>>();
        let head_req = Request::builder()
            .method(Method::HEAD)
            .uri(&raw_url1)
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let head_resp = client.request(head_req).await.expect("HEAD /raw");
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert_eq!(
            head_resp
                .headers()
                .get(hyper::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert_eq!(
            head_resp
                .headers()
                .get(hyper::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(FILE_SIZE.to_string().as_str())
        );

        let (oob_status, _, _) =
            http_get_bytes(&raw_url1, Some(&format!("bytes={FILE_SIZE}-"))).await;
        assert_eq!(oob_status, StatusCode::RANGE_NOT_SATISFIABLE);

        // Pause sharing -> 503 Service Unavailable, then resume -> 200 OK.
        seeder.set_sharing_enabled(false).await.expect("disable sharing");
        let (paused_status, _, _) = http_get_bytes(&raw_url1, Some("bytes=0-1023")).await;
        assert_eq!(paused_status, StatusCode::SERVICE_UNAVAILABLE);
        seeder.set_sharing_enabled(true).await.expect("enable sharing");

        // Register seeder in leecher's discovery table and test prepare_stream via /stream/{id}.
        leecher.discovery.insert_test_peer(PeerInfo {
            node_id: seeder.node_id(),
            device_name: seeder.device_name(),
            host: "127.0.0.1".to_owned(),
            catalog_port: seeder.catalog_port().await,
            bt_port: None,
            last_seen_epoch_ms: 0,
        });

        let stream_url1 = leecher
            .prepare_stream(item1.clone(), Some(seeder.node_id()))
            .await
            .expect("prepare stream 1");
        assert_eq!(
            stream_url1, raw_url1,
            "prepare_stream should return direct /raw LAN URL (bypassing localhost bridge)"
        );

        // HEAD /stream/{id} forwards upstream headers cleanly.
        let bridge_head_req = Request::builder()
            .method(Method::HEAD)
            .uri(&stream_url1)
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let bridge_head_resp = client.request(bridge_head_req).await.expect("HEAD /stream");
        assert_eq!(bridge_head_resp.status(), StatusCode::OK);
        assert_eq!(
            bridge_head_resp
                .headers()
                .get(hyper::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert_eq!(
            bridge_head_resp
                .headers()
                .get(hyper::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(FILE_SIZE.to_string().as_str())
        );

        // Short Range: bytes=0-15 via bridge asserts 206, Content-Range, Content-Length, and payload.
        let tiny_req = Request::builder()
            .method(Method::GET)
            .uri(&stream_url1)
            .header(RANGE, "bytes=0-15")
            .body(Empty::<bytes::Bytes>::new())
            .unwrap();
        let tiny_resp = client.request(tiny_req).await.expect("GET bytes=0-15");
        assert_eq!(tiny_resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            tiny_resp
                .headers()
                .get(hyper::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some(format!("bytes 0-15/{FILE_SIZE}").as_str())
        );
        assert_eq!(
            tiny_resp
                .headers()
                .get(hyper::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("16")
        );
        let tiny_body = tiny_resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(tiny_body.as_ref(), &file1_data[0..16]);

        // Concurrent Range requests against /stream/{id} (head + middle + EOF moov) never clobber offsets.
        let eof_start = FILE_SIZE - RANGE_WINDOW;
        let eof_end = FILE_SIZE - 1;
        let mid_start = FILE_SIZE / 2;
        let mid_end = mid_start + RANGE_WINDOW - 1;
        let mid_range = format!("bytes={mid_start}-{mid_end}");
        let eof_range = format!("bytes={eof_start}-{eof_end}");
        let (r_head, r_mid, r_eof) = tokio::join!(
            http_get_bytes(&stream_url1, Some("bytes=0-262143")),
            http_get_bytes(&stream_url1, Some(&mid_range)),
            http_get_bytes(&stream_url1, Some(&eof_range)),
        );
        assert_eq!(r_head.0, StatusCode::PARTIAL_CONTENT);
        assert_eq!(r_head.1.as_deref(), Some(format!("bytes 0-262143/{FILE_SIZE}").as_str()));
        assert_eq!(r_head.2.as_slice(), &file1_data[0..=262_143]);

        assert_eq!(r_mid.0, StatusCode::PARTIAL_CONTENT);
        assert_eq!(r_mid.1.as_deref(), Some(format!("bytes {mid_start}-{mid_end}/{FILE_SIZE}").as_str()));
        assert_eq!(r_mid.2.as_slice(), &file1_data[mid_start..=mid_end]);

        assert_eq!(r_eof.0, StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            r_eof.1.as_deref(),
            Some(format!("bytes {eof_start}-{eof_end}/{FILE_SIZE}").as_str())
        );
        assert_eq!(r_eof.2.as_slice(), &file1_data[eof_start..=eof_end]);

        // Bridge preserves upstream 503 when seeder sharing is disabled.
        seeder.set_sharing_enabled(false).await.expect("disable sharing");
        let (bridge_paused, _, _) = http_get_bytes(&stream_url1, Some("bytes=0-15")).await;
        assert_eq!(bridge_paused, StatusCode::SERVICE_UNAVAILABLE);
        seeder.set_sharing_enabled(true).await.expect("enable sharing");

        let (full_status, _, full_body) = http_get_bytes(&stream_url1, None).await;
        assert_eq!(full_status, StatusCode::OK);
        assert_eq!(Sha256::digest(&full_body), Sha256::digest(&file1_data));

        // Switch to item2 -> item1 is removed from active receiver streams.
        let stream_url2 = leecher
            .prepare_stream(item2.clone(), Some(seeder.node_id()))
            .await
            .expect("prepare stream 2");
        assert_eq!(
            leecher.active_receiver_infohashes(),
            vec![item2.infohash.to_ascii_lowercase()]
        );

        let (s2_status, _, s2_body) = http_get_bytes(&stream_url2, Some("bytes=0-65535")).await;
        assert_eq!(s2_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(s2_body.as_slice(), &file2_data[..65536]);

        // Verify local stream fallback still resolves through the localhost bridge (/stream/{id}).
        let local_bridge_url = seeder
            .prepare_stream(item1.clone(), None)
            .await
            .expect("prepare local bridge fallback stream");
        assert!(local_bridge_url.contains("/stream/"));
        let (local_status, _, local_body) =
            http_get_bytes(&local_bridge_url, Some("bytes=0-4095")).await;
        assert_eq!(local_status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(local_body.as_slice(), &file1_data[..4096]);
        seeder.stop_active_streams().await.expect("stop local streams");

        // Stop active stream and unshare item1.
        leecher.stop_active_streams().await.expect("stop active streams");
        assert!(leecher.active_receiver_infohashes().is_empty());

        seeder.unshare_media(item1.infohash.clone()).await.expect("unshare item1");
        let (unshared_status, _, _) = http_get_bytes(&raw_url1, None).await;
        assert_eq!(unshared_status, StatusCode::NOT_FOUND);

        leecher.shutdown().await.expect("shutdown leecher");
        seeder.shutdown().await.expect("shutdown seeder");
    }

    #[tokio::test]
    async fn sustained_direct_range_stream_and_midfile_seek_through_bridge() {
        use futures_util::StreamExt;

        const FILE_SIZE: usize = 10 * 1024 * 1024;
        const MID_OFFSET: usize = 2_097_152;
        const STALL_BUDGET: Duration = Duration::from_secs(5);

        let source_data = generate_deterministic_bytes(FILE_SIZE, 0xCAFE_BABE_1020_3040);
        let expected_sha256: [u8; 32] = Sha256::digest(&source_data).into();

        let temp_dir = tempfile::tempdir().expect("create temp dir");
        let source_path = temp_dir.path().join("sustained_direct_stream.mp4");
        tokio::fs::write(&source_path, &source_data)
            .await
            .expect("write source file");

        let seeder = TriangleNode::start(NodeConfig {
            device_name: "Sustained Seeder".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start seeder");

        let leecher = TriangleNode::start(NodeConfig {
            device_name: "Sustained Leecher".to_owned(),
            sharing_enabled: true,
            ..Default::default()
        })
        .await
        .expect("start leecher");

        let item = seeder
            .share_local_file(
                source_path.to_string_lossy().into_owned(),
                Some("Sustained Test".to_owned()),
                MediaType::Video,
                Some("video/mp4".to_owned()),
            )
            .await
            .expect("share local file");

        leecher.discovery.insert_test_peer(PeerInfo {
            node_id: seeder.node_id(),
            device_name: seeder.device_name(),
            host: "127.0.0.1".to_owned(),
            catalog_port: seeder.catalog_port().await,
            bt_port: None,
            last_seen_epoch_ms: 0,
        });

        let stream_url = leecher
            .prepare_stream(item.clone(), Some(seeder.node_id()))
            .await
            .expect("prepare direct bridge stream");

        let test_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(15))
            .tcp_nodelay(true)
            .no_proxy()
            .build()
            .expect("build test client");

        // 1. Open-ended Range: bytes=0- through /stream/{id} -> /raw/{id}
        let open_resp = tokio::time::timeout(
            STALL_BUDGET,
            test_client
                .get(&stream_url)
                .header(reqwest::header::RANGE, "bytes=0-")
                .send(),
        )
        .await
        .expect("open-ended response header timed out")
        .expect("send open-ended request");
        assert_eq!(open_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            open_resp
                .headers()
                .get(reqwest::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert_eq!(
            open_resp
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(FILE_SIZE.to_string().as_str())
        );
        assert_eq!(
            open_resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some(format!("bytes 0-{}/{FILE_SIZE}", FILE_SIZE - 1).as_str())
        );

        let mut full_received = Vec::with_capacity(FILE_SIZE);
        let mut open_stream = Box::pin(open_resp.bytes_stream());
        while let Some(chunk_res) = tokio::time::timeout(STALL_BUDGET, open_stream.next())
            .await
            .expect("stalled while streaming open-ended bytes=0-")
        {
            let chunk = chunk_res.expect("read open-ended chunk");
            full_received.extend_from_slice(&chunk);
        }
        assert_eq!(full_received.len(), FILE_SIZE, "open-ended byte count mismatch");
        assert_eq!(
            Sha256::digest(&full_received).as_slice(),
            expected_sha256.as_slice(),
            "open-ended payload SHA-256 mismatch"
        );

        // 2. Mid-file open-ended seek Range: bytes=2097152- through /stream/{id} -> /raw/{id}
        let expected_mid_len = FILE_SIZE - MID_OFFSET;
        let mid_resp = tokio::time::timeout(
            STALL_BUDGET,
            test_client
                .get(&stream_url)
                .header(reqwest::header::RANGE, format!("bytes={MID_OFFSET}-"))
                .send(),
        )
        .await
        .expect("mid-file seek response header timed out")
        .expect("send mid-file seek request");
        assert_eq!(mid_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            mid_resp
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(expected_mid_len.to_string().as_str())
        );
        assert_eq!(
            mid_resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some(format!("bytes {MID_OFFSET}-{}/{FILE_SIZE}", FILE_SIZE - 1).as_str())
        );

        let mut mid_received = Vec::with_capacity(expected_mid_len);
        let mut mid_stream = Box::pin(mid_resp.bytes_stream());
        while let Some(chunk_res) = tokio::time::timeout(STALL_BUDGET, mid_stream.next())
            .await
            .expect("stalled while streaming mid-file seek")
        {
            let chunk = chunk_res.expect("read mid-file seek chunk");
            mid_received.extend_from_slice(&chunk);
        }
        assert_eq!(mid_received.len(), expected_mid_len, "mid-file seek byte count mismatch");
        assert_eq!(
            Sha256::digest(&mid_received),
            Sha256::digest(&source_data[MID_OFFSET..]),
            "mid-file seek SHA-256 mismatch"
        );

        // 3. Suffix (-524288) and bounded (1048576-1572863) Range header & payload accuracy.
        let suffix_len = 524_288usize;
        let suffix_start = FILE_SIZE - suffix_len;
        let suffix_head = test_client
            .head(&stream_url)
            .header(reqwest::header::RANGE, format!("bytes=-{suffix_len}"))
            .send()
            .await
            .expect("HEAD suffix range");
        assert_eq!(suffix_head.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            suffix_head
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(suffix_len.to_string().as_str())
        );
        assert_eq!(
            suffix_head
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some(format!("bytes {suffix_start}-{}/{FILE_SIZE}", FILE_SIZE - 1).as_str())
        );

        let suffix_resp = test_client
            .get(&stream_url)
            .header(reqwest::header::RANGE, format!("bytes=-{suffix_len}"))
            .send()
            .await
            .expect("GET suffix range");
        assert_eq!(suffix_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            suffix_resp.bytes().await.expect("suffix bytes").as_ref(),
            &source_data[suffix_start..]
        );

        let bounded_start = 1_048_576usize;
        let bounded_end = 1_572_863usize;
        let bounded_len = bounded_end - bounded_start + 1;
        let bounded_resp = test_client
            .get(&stream_url)
            .header(
                reqwest::header::RANGE,
                format!("bytes={bounded_start}-{bounded_end}"),
            )
            .send()
            .await
            .expect("GET bounded range");
        assert_eq!(bounded_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            bounded_resp
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some(bounded_len.to_string().as_str())
        );
        assert_eq!(
            bounded_resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some(format!("bytes {bounded_start}-{bounded_end}/{FILE_SIZE}").as_str())
        );
        assert_eq!(
            bounded_resp.bytes().await.expect("bounded bytes").as_ref(),
            &source_data[bounded_start..=bounded_end]
        );

        // 4. Clean cancellation on early client drop + immediate recovery seek.
        let cancel_resp = tokio::time::timeout(
            STALL_BUDGET,
            test_client
                .get(&stream_url)
                .header(reqwest::header::RANGE, "bytes=0-")
                .send(),
        )
        .await
        .expect("cancel probe header timeout")
        .expect("send cancel probe");
        let mut cancel_stream = Box::pin(cancel_resp.bytes_stream());
        let first_chunk = tokio::time::timeout(STALL_BUDGET, cancel_stream.next())
            .await
            .expect("first chunk timeout")
            .expect("expected first chunk")
            .expect("valid first chunk");
        assert!(!first_chunk.is_empty());
        drop(cancel_stream);

        let after_drop_resp = tokio::time::timeout(
            STALL_BUDGET,
            test_client
                .get(&stream_url)
                .header(reqwest::header::RANGE, format!("bytes={MID_OFFSET}-"))
                .send(),
        )
        .await
        .expect("post-drop seek timed out")
        .expect("send post-drop seek");
        assert_eq!(after_drop_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        let after_drop_bytes = tokio::time::timeout(STALL_BUDGET, after_drop_resp.bytes())
            .await
            .expect("post-drop body timed out")
            .expect("collect post-drop body");
        assert_eq!(after_drop_bytes.len(), expected_mid_len);
        assert_eq!(
            Sha256::digest(&after_drop_bytes),
            Sha256::digest(&source_data[MID_OFFSET..])
        );

        leecher.shutdown().await.expect("shutdown leecher");
        seeder.shutdown().await.expect("shutdown seeder");
    }
}
