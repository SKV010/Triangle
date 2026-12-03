use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Bounded capacity of HQ's in-memory structured telemetry ring buffer (`5,000` events).
pub const TELEMETRY_RING_CAPACITY: usize = 5_000;

/// Origin platform classification for a [`LogEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogPlatform {
    Pc,
    Android,
    Tv,
}

impl LogPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pc => "pc",
            Self::Android => "android",
            Self::Tv => "tv",
        }
    }
}

/// Severity level for a [`LogEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

impl From<tracing::Level> for LogLevel {
    fn from(level: tracing::Level) -> Self {
        match level {
            tracing::Level::TRACE => Self::Trace,
            tracing::Level::DEBUG => Self::Debug,
            tracing::Level::INFO => Self::Info,
            tracing::Level::WARN => Self::Warn,
            tracing::Level::ERROR => Self::Error,
        }
    }
}

/// Network-chain subsystem classification for a [`LogEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogSubsystem {
    Net,
    Peer,
    Http,
    Buffer,
    Stream,
    Player,
    Library,
    System,
}

impl LogSubsystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Net => "net",
            Self::Peer => "peer",
            Self::Http => "http",
            Self::Buffer => "buffer",
            Self::Stream => "stream",
            Self::Player => "player",
            Self::Library => "library",
            Self::System => "system",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Net => "Net",
            Self::Peer => "Peer",
            Self::Http => "HTTP",
            Self::Buffer => "Buffer",
            Self::Stream => "Stream",
            Self::Player => "Player",
            Self::Library => "Library",
            Self::System => "System",
        }
    }

    /// Parses a subsystem string case-insensitively (`Option::None` if unrecognized).
    pub fn parse_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "net" | "network" => Some(Self::Net),
            "peer" | "peers" | "discovery" | "mdns" | "udp" => Some(Self::Peer),
            "http" => Some(Self::Http),
            "buffer" | "ram" | "ring" | "cache" => Some(Self::Buffer),
            "stream" | "bridge" => Some(Self::Stream),
            "player" | "exo" | "exoplayer" | "mpv" => Some(Self::Player),
            "library" | "catalog" | "thumb" => Some(Self::Library),
            "system" | "sys" | "config" => Some(Self::System),
            _ => None,
        }
    }

    /// Infers a clean [`LogSubsystem`] from a Rust `tracing` module target and message text.
    pub fn infer_from_target(target: &str, message: &str) -> Self {
        let tgt = target.to_ascii_lowercase();
        if tgt.contains("discovery") {
            return Self::Peer;
        }
        if tgt.contains("catalog") {
            let msg = message.to_ascii_lowercase();
            if msg.contains("/raw") || msg.contains("/catalog") || msg.contains("/thumb") || msg.contains("telemetry") {
                return Self::Http;
            }
            return Self::Library;
        }
        if tgt.contains("bridge") {
            return Self::Stream;
        }
        if tgt.contains("swarm") {
            let msg = message.to_ascii_lowercase();
            if msg.contains("ram") || msg.contains("ring") || msg.contains("evict") || msg.contains("buffer") {
                return Self::Buffer;
            }
            return Self::Stream;
        }
        if tgt.contains("video_player") || tgt.contains("mpv") {
            return Self::Player;
        }
        if tgt.contains("library") {
            return Self::Library;
        }
        if tgt.contains("config") {
            return Self::System;
        }
        let msg = message.to_ascii_lowercase();
        if msg.contains("peer") || msg.contains("mdns") || msg.contains("beacon") {
            Self::Peer
        } else if msg.contains("http") || msg.contains("/raw") || msg.contains("range") {
            Self::Http
        } else if msg.contains("stream") {
            Self::Stream
        } else if msg.contains("ram") || msg.contains("buffer") {
            Self::Buffer
        } else {
            Self::System
        }
    }
}

fn default_platform() -> LogPlatform {
    LogPlatform::Android
}

fn default_level() -> LogLevel {
    LogLevel::Info
}

fn default_subsystem() -> LogSubsystem {
    LogSubsystem::System
}

/// Structured telemetry log event shared across `triangle-core`, PC HQ, and remote LAN nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEvent {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub timestamp_ms: u64,
    #[serde(default)]
    pub hq_received_ms: u64,
    #[serde(default)]
    pub node_id: String,
    #[serde(default)]
    pub node_name: String,
    #[serde(default = "default_platform")]
    pub platform: LogPlatform,
    #[serde(default = "default_level")]
    pub level: LogLevel,
    #[serde(default = "default_subsystem")]
    pub subsystem: LogSubsystem,
    pub message: String,
    #[serde(default)]
    pub details: BTreeMap<String, String>,
}

impl LogEvent {
    /// Formats a plain-text single-line developer representation given a rendered `HH:mm:ss.SSS` timestamp.
    pub fn format_line_with_ts(&self, ts_hms: &str) -> String {
        let mut line = format!(
            "{} {} [{} | {}] {}",
            ts_hms,
            self.level.badge(),
            if self.node_name.is_empty() {
                self.platform.as_str()
            } else {
                self.node_name.as_str()
            },
            self.subsystem.tag(),
            self.message
        );
        if !self.details.is_empty() {
            line.push_str(" {");
            for (idx, (k, v)) in self.details.iter().enumerate() {
                if idx > 0 {
                    line.push_str(", ");
                }
                line.push_str(k);
                line.push('=');
                line.push_str(v);
            }
            line.push('}');
        }
        line
    }
}

/// Summary descriptor for any node that has contributed log events to HQ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryNodeSummary {
    pub node_id: String,
    pub node_name: String,
    pub platform: LogPlatform,
}

#[derive(Clone)]
struct LocalIdentity {
    node_id: String,
    node_name: String,
    platform: LogPlatform,
}

/// Thread-safe, strictly bounded (`5,000`-event) HQ in-memory structured log ring buffer.
#[derive(Clone)]
pub struct TelemetryStore {
    inner: Arc<TelemetryInner>,
}

struct TelemetryInner {
    events: Mutex<VecDeque<LogEvent>>,
    nodes: Mutex<Vec<TelemetryNodeSummary>>,
    local: RwLock<LocalIdentity>,
    next_id: AtomicU64,
    revision: AtomicU64,
}

impl Default for TelemetryStore {
    fn default() -> Self {
        Self::new("hq", "Triangle HQ", LogPlatform::Pc)
    }
}

impl TelemetryStore {
    /// Creates a new [`TelemetryStore`] initialized with the local node identity.
    pub fn new(
        node_id: impl Into<String>,
        node_name: impl Into<String>,
        platform: LogPlatform,
    ) -> Self {
        let id = node_id.into();
        let name = node_name.into();
        Self {
            inner: Arc::new(TelemetryInner {
                events: Mutex::new(VecDeque::with_capacity(512)),
                nodes: Mutex::new(vec![TelemetryNodeSummary {
                    node_id: id.clone(),
                    node_name: name.clone(),
                    platform,
                }]),
                local: RwLock::new(LocalIdentity {
                    node_id: id,
                    node_name: name,
                    platform,
                }),
                next_id: AtomicU64::new(1),
                revision: AtomicU64::new(0),
            }),
        }
    }

    /// Updates the local HQ node metadata stamped on locally captured `tracing` events.
    pub fn set_local_identity(
        &self,
        node_id: impl Into<String>,
        node_name: impl Into<String>,
        platform: LogPlatform,
    ) {
        let id = node_id.into();
        let name = node_name.into();
        if let Ok(mut guard) = self.inner.local.write() {
            *guard = LocalIdentity {
                node_id: id.clone(),
                node_name: name.clone(),
                platform,
            };
        }
        self.record_node(&id, &name, platform);
        self.inner.revision.fetch_add(1, Ordering::Release);
    }

    pub fn local_identity(&self) -> (String, String, LogPlatform) {
        self.inner
            .local
            .read()
            .map(|g| (g.node_id.clone(), g.node_name.clone(), g.platform))
            .unwrap_or_else(|_| ("hq".to_owned(), "Triangle HQ".to_owned(), LogPlatform::Pc))
    }

    /// Records a locally generated event (filling local identity, `id`, and `timestamp_ms`).
    pub fn push_local(
        &self,
        level: LogLevel,
        subsystem: LogSubsystem,
        message: String,
        details: BTreeMap<String, String>,
    ) {
        let (node_id, node_name, platform) = self.local_identity();
        let now = now_epoch_ms();
        self.push(LogEvent {
            id: 0,
            timestamp_ms: now,
            hq_received_ms: now,
            node_id,
            node_name,
            platform,
            level,
            subsystem,
            message,
            details,
        });
    }

    /// Appends a single pre-built [`LogEvent`], assigning a monotonic HQ sequence `id` and `hq_received_ms`.
    pub fn push(&self, mut event: LogEvent) -> LogEvent {
        let now = now_epoch_ms();
        if event.timestamp_ms == 0 {
            event.timestamp_ms = now;
        }
        event.hq_received_ms = now;
        if event.node_name.trim().is_empty() {
            event.node_name = if event.node_id.trim().is_empty() {
                self.local_identity().1
            } else {
                event.node_id.clone()
            };
        }
        if event.node_id.trim().is_empty() {
            event.node_id = self.local_identity().0;
        }
        event.id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);

        let node_id = event.node_id.clone();
        let node_name = event.node_name.clone();
        let platform = event.platform;

        if let Ok(mut guard) = self.inner.events.lock() {
            while guard.len() >= TELEMETRY_RING_CAPACITY {
                guard.pop_front();
            }
            guard.push_back(event.clone());
        }
        self.record_node(&node_id, &node_name, platform);
        self.inner.revision.fetch_add(1, Ordering::Release);
        event
    }

    /// Appends a batch of remote [`LogEvent`]s from `POST /api/telemetry/logs`, annotating `client_ip`.
    pub fn push_remote_batch(&self, events: Vec<LogEvent>, client_ip: &str) -> usize {
        if events.is_empty() {
            return 0;
        }

        let mut prepared = Vec::with_capacity(events.len().min(1024));
        let now = now_epoch_ms();

        for mut ev in events.into_iter().take(1024) {
            ev.id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
            ev.hq_received_ms = now;
            if ev.timestamp_ms == 0 {
                ev.timestamp_ms = now;
            } else {
                ev.details
                    .entry("device_ts_ms".to_owned())
                    .or_insert_with(|| ev.timestamp_ms.to_string());
            }
            if ev.node_id.trim().is_empty() {
                ev.node_id = if client_ip.is_empty() {
                    "remote".to_owned()
                } else {
                    client_ip.to_owned()
                };
            }
            if ev.node_name.trim().is_empty() {
                ev.node_name = ev.node_id.clone();
            }
            if !client_ip.is_empty() {
                ev.details
                    .entry("client_ip".to_owned())
                    .or_insert_with(|| client_ip.to_owned());
            }
            prepared.push(ev);
        }

        let accepted = prepared.len();
        for ev in &prepared {
            self.record_node(&ev.node_id, &ev.node_name, ev.platform);
        }

        if let Ok(mut guard) = self.inner.events.lock() {
            for ev in prepared {
                while guard.len() >= TELEMETRY_RING_CAPACITY {
                    guard.pop_front();
                }
                guard.push_back(ev);
            }
        }
        self.inner.revision.fetch_add(1, Ordering::Release);
        accepted
    }

    /// Clears all buffered events (preserving local identity metadata).
    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.events.lock() {
            guard.clear();
        }
        let (id, name, platform) = self.local_identity();
        if let Ok(mut nodes) = self.inner.nodes.lock() {
            nodes.clear();
            nodes.push(TelemetryNodeSummary {
                node_id: id,
                node_name: name,
                platform,
            });
        }
        self.inner.revision.fetch_add(1, Ordering::Release);
    }

    pub fn revision(&self) -> u64 {
        self.inner.revision.load(Ordering::Acquire)
    }

    pub fn len(&self) -> usize {
        self.inner
            .events
            .lock()
            .map(|guard| guard.len())
            .unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns total events ingested since startup (including evicted events).
    pub fn total_recorded(&self) -> u64 {
        self.inner
            .next_id
            .load(Ordering::Relaxed)
            .saturating_sub(1)
    }

    pub fn snapshot(&self) -> Vec<LogEvent> {
        self.inner
            .events
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Drains and returns all currently buffered events atomically in FIFO order.
    pub fn drain_all(&self) -> Vec<LogEvent> {
        let drained = self
            .inner
            .events
            .lock()
            .map(|mut guard| guard.drain(..).collect())
            .unwrap_or_default();
        self.inner.revision.fetch_add(1, Ordering::Release);
        drained
    }

    pub fn known_nodes(&self) -> Vec<TelemetryNodeSummary> {
        self.inner
            .nodes
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn record_node(&self, node_id: &str, node_name: &str, platform: LogPlatform) {
        if node_id.trim().is_empty() {
            return;
        }
        if let Ok(mut nodes) = self.inner.nodes.lock() {
            if let Some(existing) = nodes.iter_mut().find(|n| n.node_id == node_id) {
                if !node_name.trim().is_empty() && existing.node_name != node_name {
                    existing.node_name = node_name.to_owned();
                }
                existing.platform = platform;
            } else {
                nodes.push(TelemetryNodeSummary {
                    node_id: node_id.to_owned(),
                    node_name: if node_name.trim().is_empty() {
                        node_id.to_owned()
                    } else {
                        node_name.to_owned()
                    },
                    platform,
                });
            }
        }
    }
}

/// Returns current UNIX epoch time in milliseconds.
pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_5000_and_assigns_monotonic_ids() {
        let store = TelemetryStore::new("pc-hq", "PC HQ", LogPlatform::Pc);
        for i in 0..5_120u64 {
            let mut details = BTreeMap::new();
            details.insert("seq".to_owned(), i.to_string());
            store.push_local(
                LogLevel::Info,
                LogSubsystem::Http,
                format!("event-{i}"),
                details,
            );
        }

        let snap = store.snapshot();
        assert_eq!(snap.len(), TELEMETRY_RING_CAPACITY);
        assert_eq!(snap.first().map(|e| e.message.as_str()), Some("event-120"));
        assert_eq!(snap.last().map(|e| e.message.as_str()), Some("event-5119"));
        assert_eq!(snap.first().map(|e| e.id), Some(121));
        assert_eq!(snap.last().map(|e| e.id), Some(5_120));
        assert_eq!(store.total_recorded(), 5_120);

        store.clear();
        assert!(store.is_empty());
    }

    #[test]
    fn remote_batch_annotates_client_ip_and_registers_remote_node() {
        let store = TelemetryStore::new("pc-hq", "PC HQ", LogPlatform::Pc);
        let accepted = store.push_remote_batch(
            vec![LogEvent {
                id: 0,
                timestamp_ms: 1_700_000_000_000,
                hq_received_ms: 0,
                node_id: "android-1".to_owned(),
                node_name: "I2302".to_owned(),
                platform: LogPlatform::Android,
                level: LogLevel::Warn,
                subsystem: LogSubsystem::Player,
                message: "seek stalled cleanly recovered".to_owned(),
                details: BTreeMap::from([("seek_ms".to_owned(), "142".to_owned())]),
            }],
            "10.66.38.158",
        );

        assert_eq!(accepted, 1);
        let snap = store.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].details.get("client_ip").map(String::as_str), Some("10.66.38.158"));
        assert_eq!(snap[0].details.get("seek_ms").map(String::as_str), Some("142"));
        assert_eq!(
            snap[0].details.get("device_ts_ms").map(String::as_str),
            Some("1700000000000")
        );
        assert!(snap[0].hq_received_ms > 0);
        assert_eq!(snap[0].platform, LogPlatform::Android);

        let nodes = store.known_nodes();
        assert!(nodes.iter().any(|n| n.node_id == "android-1" && n.node_name == "I2302"));

        let drained = store.drain_all();
        assert_eq!(drained.len(), 1);
        assert!(store.is_empty());
    }
}
