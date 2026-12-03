use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, Local};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

pub use triangle_core::{
    LogEvent, LogLevel, LogPlatform, LogSubsystem, TELEMETRY_RING_CAPACITY, TelemetryNodeSummary,
    TelemetryStore,
};

/// Maximum number of telemetry events kept in HQ memory (`5,000`).
pub const LOG_BUFFER_CAPACITY: usize = TELEMETRY_RING_CAPACITY;

/// Formats a UNIX-epoch millisecond timestamp cleanly as local `HH:mm:ss.SSS`.
pub fn format_timestamp_hms(timestamp_ms: u64) -> String {
    let millis_i64 = i64::try_from(timestamp_ms).unwrap_or(i64::MAX);
    DateTime::from_timestamp_millis(millis_i64)
        .map(|dt| dt.with_timezone(&Local).format("%H:%M:%S%.3f").to_string())
        .unwrap_or_else(|| "00:00:00.000".to_owned())
}

/// Formats a single [`LogEvent`] for plain-text clipboard or `.txt` export.
pub fn format_event_line(event: &LogEvent) -> String {
    let ts_ms = if event.hq_received_ms > 0 {
        event.hq_received_ms
    } else {
        event.timestamp_ms
    };
    let ts = format_timestamp_hms(ts_ms);
    event.format_line_with_ts(&ts)
}

/// Serializes filtered [`LogEvent`]s as newline-delimited `.jsonl` records.
pub fn format_events_jsonl(events: &[&LogEvent]) -> String {
    let mut out = String::new();
    for event in events {
        if let Ok(line) = serde_json::to_string(event) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&line);
        }
    }
    out
}

/// Shared bounded telemetry log buffer backing both `tracing` capture and `POST /api/telemetry/logs`.
#[derive(Clone, Default)]
pub struct LogBuffer {
    store: TelemetryStore,
}

impl LogBuffer {
    pub fn new() -> Self {
        Self {
            store: TelemetryStore::new("hq", "PC (HQ)", LogPlatform::Pc),
        }
    }

    pub fn store(&self) -> TelemetryStore {
        self.store.clone()
    }

    pub fn arc_store(&self) -> std::sync::Arc<TelemetryStore> {
        std::sync::Arc::new(self.store.clone())
    }

    pub fn set_local_identity(&self, node_id: impl Into<String>, node_name: impl Into<String>) {
        self.store
            .set_local_identity(node_id, node_name, LogPlatform::Pc);
    }

    pub fn local_node_id(&self) -> String {
        self.store.local_identity().0
    }

    pub fn push(&self, event: LogEvent) -> LogEvent {
        self.store.push(event)
    }

    pub fn clear(&self) {
        self.store.clear();
    }

    pub fn revision(&self) -> u64 {
        self.store.revision()
    }

    pub fn len(&self) -> usize {
        self.store.len()
    }

    pub fn is_empty(&self) -> bool {
        self.store.is_empty()
    }

    pub fn total_recorded(&self) -> u64 {
        self.store.total_recorded()
    }

    pub fn snapshot(&self) -> Vec<LogEvent> {
        self.store.snapshot()
    }

    pub fn known_nodes(&self) -> Vec<TelemetryNodeSummary> {
        self.store.known_nodes()
    }
}

#[derive(Default)]
struct StructuredVisitor {
    message: Option<String>,
    subsystem: Option<LogSubsystem>,
    details: BTreeMap<String, String>,
}

impl StructuredVisitor {
    fn clean_debug_string(raw: String) -> String {
        if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
            raw[1..raw.len() - 1].replace("\\\"", "\"")
        } else {
            raw
        }
    }
}

impl Visit for StructuredVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let name = field.name();
        let formatted = format!("{value:?}");
        if name == "message" {
            self.message = Some(formatted);
        } else if name == "subsystem" {
            if let Some(parsed) = LogSubsystem::parse_lossy(&Self::clean_debug_string(formatted.clone())) {
                self.subsystem = Some(parsed);
            }
        } else {
            self.details
                .insert(name.to_owned(), Self::clean_debug_string(formatted));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        let name = field.name();
        if name == "message" {
            self.message = Some(value.to_owned());
        } else if name == "subsystem" {
            if let Some(parsed) = LogSubsystem::parse_lossy(value) {
                self.subsystem = Some(parsed);
            }
        } else {
            self.details.insert(name.to_owned(), value.to_owned());
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.details
            .insert(field.name().to_owned(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.details
            .insert(field.name().to_owned(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.details
            .insert(field.name().to_owned(), value.to_string());
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.details
            .insert(field.name().to_owned(), value.to_string());
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.details
            .insert(field.name().to_owned(), value.to_string());
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.details
            .insert(field.name().to_owned(), value.to_string());
    }
}

/// Custom `tracing_subscriber::Layer` translating structured `tracing` events into [`LogEvent`]s.
pub struct InMemoryLogLayer {
    buffer: LogBuffer,
}

impl InMemoryLogLayer {
    pub fn new(buffer: LogBuffer) -> Self {
        Self { buffer }
    }
}

impl<S> Layer<S> for InMemoryLogLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let mut visitor = StructuredVisitor::default();
        event.record(&mut visitor);

        let message = visitor.message.unwrap_or_else(|| meta.target().to_owned());
        let subsystem = visitor
            .subsystem
            .unwrap_or_else(|| LogSubsystem::infer_from_target(meta.target(), &message));
        let level = LogLevel::from(*meta.level());

        self.buffer
            .store
            .push_local(level, subsystem, message, visitor.details);
    }
}

/// Initializes the global `tracing` subscriber with both console formatting and [`InMemoryLogLayer`].
pub fn init_tracing(buffer: LogBuffer) {
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,triangle_core=debug,triangle_desktop=debug"));

    let _ = tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer())
        .with(InMemoryLogLayer::new(buffer))
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_5000_and_clears() {
        let buf = LogBuffer::new();
        for i in 0..5_060u64 {
            buf.push(LogEvent {
                id: 0,
                timestamp_ms: 1_700_000_000_000 + i,
                hq_received_ms: 0,
                node_id: "hq".to_owned(),
                node_name: "PC HQ".to_owned(),
                platform: LogPlatform::Pc,
                level: LogLevel::Info,
                subsystem: LogSubsystem::Net,
                message: format!("msg-{i}"),
                details: BTreeMap::new(),
            });
        }
        let snap = buf.snapshot();
        assert_eq!(snap.len(), LOG_BUFFER_CAPACITY);
        assert_eq!(snap.first().map(|e| e.message.as_str()), Some("msg-60"));
        assert_eq!(snap.last().map(|e| e.message.as_str()), Some("msg-5059"));

        let rev_before = buf.revision();
        buf.clear();
        assert!(buf.snapshot().is_empty());
        assert!(buf.revision() > rev_before);
    }

    #[test]
    fn in_memory_layer_captures_structured_fields_and_subsystem() {
        let buf = LogBuffer::new();
        let subscriber = tracing_subscriber::registry().with(InMemoryLogLayer::new(buf.clone()));
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(
                subsystem = "http",
                client_ip = "10.66.38.158",
                status = 206u16,
                range = "bytes=0-1023",
                "bridge bind retry"
            );
            tracing::error!("fatal test");
        });

        let snap = buf.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].level, LogLevel::Warn);
        assert_eq!(snap[0].subsystem, LogSubsystem::Http);
        assert_eq!(snap[0].message, "bridge bind retry");
        assert_eq!(
            snap[0].details.get("client_ip").map(String::as_str),
            Some("10.66.38.158")
        );
        assert_eq!(snap[0].details.get("status").map(String::as_str), Some("206"));
        assert!(!snap[0].details.contains_key("subsystem"));
        assert_eq!(snap[1].level, LogLevel::Error);
        assert_eq!(snap[1].message, "fatal test");
    }
}
