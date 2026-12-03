use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use futures_util::{StreamExt, stream};
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::catalog::MediaItem;
use crate::error::TriangleError;
use crate::swarm::SwarmManager;

const STREAM_CHUNK_SIZE: usize = 128 * 1024;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const UPSTREAM_READ_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) struct NoDelayTcpListener(pub(crate) TcpListener);

impl axum::serve::Listener for NoDelayTcpListener {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.0.accept().await {
                Ok((stream, addr)) => {
                    let _ = stream.set_nodelay(true);
                    let keepalive = TcpKeepalive::new()
                        .with_time(Duration::from_secs(10))
                        .with_interval(Duration::from_secs(5));
                    let _ = SockRef::from(&stream).set_tcp_keepalive(&keepalive);
                    return (stream, addr);
                }
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

#[derive(Clone)]
struct RawStreamTarget {
    upstream_url: String,
    cancel_tx: watch::Sender<bool>,
    open_stream_cancel: Arc<Mutex<Option<watch::Sender<bool>>>>,
}

fn build_streaming_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .http1_only()
        .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
        .read_timeout(UPSTREAM_READ_TIMEOUT)
        .tcp_nodelay(true)
        .tcp_keepalive(Some(Duration::from_secs(10)))
        .pool_max_idle_per_host(8)
        .no_proxy()
        .build()
        .unwrap_or_else(|err| {
            tracing::warn!(
                error = %err,
                "failed to build streaming reqwest client; using http1_only no-proxy fallback"
            );
            reqwest::Client::builder()
                .http1_only()
                .no_proxy()
                .build()
                .unwrap_or_default()
        })
}

/// Shared state for the localhost HTTP Range bridge, supporting both direct HTTP Range upstream
/// forwarding (`/raw/{id}`) and lazy BitTorrent `SwarmManager` streams.
pub struct BridgeState {
    swarm: Arc<SwarmManager>,
    raw_sources: RwLock<HashMap<String, RawStreamTarget>>,
    http_client: reqwest::Client,
}

impl BridgeState {
    fn new(swarm: Arc<SwarmManager>) -> Self {
        let http_client = build_streaming_http_client();
        Self {
            swarm,
            raw_sources: RwLock::new(HashMap::new()),
            http_client,
        }
    }

    pub fn register_raw_stream(&self, item: &MediaItem, upstream_url: String) {
        let key = item.infohash.trim().to_ascii_lowercase();
        self.stop_other_raw_streams(Some(&key));
        if let Ok(mut guard) = self.raw_sources.write() {
            if let Some(prev) = guard.get(&key) {
                let _ = prev.cancel_tx.send(true);
            }
            let (cancel_tx, _) = watch::channel(false);
            guard.insert(
                key,
                RawStreamTarget {
                    upstream_url,
                    cancel_tx,
                    open_stream_cancel: Arc::new(Mutex::new(None)),
                },
            );
        }
    }

    pub fn stop_raw_stream(&self, infohash: &str) {
        let key = infohash.trim().to_ascii_lowercase();
        if let Ok(mut guard) = self.raw_sources.write()
            && let Some(removed) = guard.remove(&key)
        {
            let _ = removed.cancel_tx.send(true);
        }
    }

    pub fn stop_all_raw_streams(&self) {
        self.stop_other_raw_streams(None);
    }

    fn stop_other_raw_streams(&self, keep_key: Option<&str>) {
        if let Ok(mut guard) = self.raw_sources.write() {
            let to_remove: Vec<String> = guard
                .keys()
                .filter(|k| keep_key != Some(k.as_str()))
                .cloned()
                .collect();
            for k in to_remove {
                if let Some(removed) = guard.remove(&k) {
                    let _ = removed.cancel_tx.send(true);
                }
            }
        }
    }

    pub fn active_raw_infohashes(&self) -> Vec<String> {
        self.raw_sources
            .read()
            .map(|guard| guard.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn get_raw_target(&self, infohash: &str) -> Option<RawStreamTarget> {
        let key = infohash.trim().to_ascii_lowercase();
        self.raw_sources
            .read()
            .ok()
            .and_then(|guard| guard.get(&key).cloned())
    }
}

/// Localhost-only HTTP Range bridge (`127.0.0.1:<port>`) for native media players.
pub struct HttpBridge {
    port: u16,
    state: Arc<BridgeState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl HttpBridge {
    /// Binds to `127.0.0.1:<requested_port>` (use `0` for an ephemeral port) and serves `GET /stream/{infohash}`.
    pub async fn start(
        requested_port: u16,
        swarm: Arc<SwarmManager>,
    ) -> Result<Self, TriangleError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], requested_port));
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|err| TriangleError::Bridge {
                reason: format!("failed to bind HTTP bridge on {addr}: {err}"),
            })?;

        let port = listener
            .local_addr()
            .map_err(|err| TriangleError::Bridge {
                reason: format!("failed to read bridge local_addr: {err}"),
            })?
            .port();

        let state = Arc::new(BridgeState::new(swarm));
        let router = Router::new()
            .route("/stream/{infohash}", get(stream_get_handler).head(stream_head_handler))
            .with_state(Arc::clone(&state));

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let server = axum::serve(NoDelayTcpListener(listener), router)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                });
            let _ = server.await;
        });

        Ok(Self {
            port,
            state,
            shutdown_tx: Some(shutdown_tx),
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn state(&self) -> Arc<BridgeState> {
        Arc::clone(&self.state)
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

impl Drop for HttpBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

async fn stream_head_handler(
    State(state): State<Arc<BridgeState>>,
    Path(infohash): Path<String>,
    req_headers: HeaderMap,
) -> Response {
    if let Some(target) = state.get_raw_target(&infohash) {
        return forward_raw_request(&state, &infohash, Method::HEAD, target, &req_headers).await;
    }

    let Some(meta) = state.swarm.media_metadata(&infohash) else {
        return (StatusCode::NOT_FOUND, "media not found").into_response();
    };

    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(len_val) = HeaderValue::from_str(&meta.size_bytes.to_string()) {
        headers.insert(CONTENT_LENGTH, len_val);
    }
    if let Ok(ct_val) = HeaderValue::from_str(&meta.mime_type) {
        headers.insert(CONTENT_TYPE, ct_val);
    }

    (StatusCode::OK, headers, Body::empty()).into_response()
}

struct StreamReaderGuard {
    swarm: Arc<SwarmManager>,
    infohash: String,
    reader_id: Option<u64>,
}

impl StreamReaderGuard {
    fn new(swarm: Arc<SwarmManager>, infohash: String, offset: u64) -> Self {
        let reader_id = swarm.register_stream_reader(&infohash, offset);
        Self {
            swarm,
            infohash,
            reader_id,
        }
    }

    fn update(&self, offset: u64) {
        if let Some(id) = self.reader_id {
            self.swarm.update_stream_reader(&self.infohash, id, offset);
        }
    }

    fn reregister(&mut self, offset: u64) {
        if let Some(id) = self.reader_id.take() {
            self.swarm.unregister_stream_reader(&self.infohash, id);
        }
        self.reader_id = self.swarm.register_stream_reader(&self.infohash, offset);
    }
}

impl Drop for StreamReaderGuard {
    fn drop(&mut self) {
        if let Some(id) = self.reader_id.take() {
            self.swarm.unregister_stream_reader(&self.infohash, id);
        }
    }
}

fn is_open_ended_range(req_headers: &HeaderMap) -> bool {
    let Some(raw) = req_headers.get(RANGE).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let Some(spec) = lower.strip_prefix("bytes=") else {
        return true;
    };
    let single = spec.split(',').next().unwrap_or("").trim();
    match single.split_once('-') {
        Some((_, end_part)) => end_part.trim().is_empty(),
        None => true,
    }
}

struct UpstreamStreamGuard {
    infohash: String,
    upstream_url: String,
    range_label: String,
    started_at: Instant,
    bytes_forwarded: u64,
    first_byte_logged: bool,
    completed: bool,
    superseded: bool,
}

impl UpstreamStreamGuard {
    fn mark_superseded(&mut self, superseded: bool) {
        self.superseded = superseded;
    }

    fn mark_completed(&mut self) {
        self.completed = true;
    }
}

impl Drop for UpstreamStreamGuard {
    fn drop(&mut self) {
        if !self.completed {
            tracing::debug!(
                subsystem = "stream",
                infohash = %self.infohash,
                upstream_url = %self.upstream_url,
                range = %self.range_label,
                bytes = self.bytes_forwarded,
                latency_ms = self.started_at.elapsed().as_millis(),
                superseded = self.superseded,
                aborted = true,
                "bridge /stream closed early (cancelling upstream TCP stream)"
            );
        }
    }
}

async fn wait_optional_cancel(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(inner) => {
            let _ = inner.changed().await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn forward_raw_request(
    state: &BridgeState,
    infohash: &str,
    method: Method,
    target: RawStreamTarget,
    req_headers: &HeaderMap,
) -> Response {
    let started_at = Instant::now();
    let range_label = req_headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| "none".to_string());

    let mut cancel_rx = target.cancel_tx.subscribe();
    if *cancel_rx.borrow() {
        return (StatusCode::SERVICE_UNAVAILABLE, "stream stopped").into_response();
    }

    let is_head = method == Method::HEAD;
    let mut req_cancel_rx = if !is_head && is_open_ended_range(req_headers) {
        let (tx, rx) = watch::channel(false);
        if let Ok(mut guard) = target.open_stream_cancel.lock()
            && let Some(prev_tx) = guard.replace(tx)
        {
            let _ = prev_tx.send(true);
            tracing::debug!(
                infohash = %infohash,
                range = %range_label,
                "superseded prior open-ended /stream request on seek"
            );
        }
        Some(rx)
    } else {
        None
    };

    let mut builder = state.http_client.request(method.clone(), &target.upstream_url);
    if let Some(range_val) = req_headers.get(RANGE) {
        builder = builder.header(RANGE, range_val);
    }

    let resp = tokio::select! {
        biased;
        _ = cancel_rx.changed() => {
            return (StatusCode::SERVICE_UNAVAILABLE, "stream stopped").into_response();
        }
        _ = wait_optional_cancel(&mut req_cancel_rx) => {
            tracing::debug!(
                infohash = %infohash,
                range = %range_label,
                elapsed_ms = started_at.elapsed().as_millis(),
                "bridge /stream request superseded before upstream headers"
            );
            return (StatusCode::SERVICE_UNAVAILABLE, "stream superseded").into_response();
        }
        res = builder.send() => match res {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(
                    method = %method,
                    infohash = %infohash,
                    range = %range_label,
                    upstream_url = %target.upstream_url,
                    elapsed_ms = started_at.elapsed().as_millis(),
                    error = %err,
                    "bridge upstream request failed"
                );
                return (
                    StatusCode::BAD_GATEWAY,
                    format!("upstream range request failed: {err}"),
                )
                    .into_response();
            }
        }
    };

    let status = resp.status();
    let headers_ms = started_at.elapsed().as_millis();
    let mut headers = HeaderMap::new();
    for header_name in [ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE] {
        if let Some(val) = resp.headers().get(&header_name) {
            headers.insert(header_name, val.clone());
        }
    }

    let content_length = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string();
    let content_range = headers
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string();

    if !status.is_success() {
        tracing::warn!(
            subsystem = "stream",
            method = %method,
            infohash = %infohash,
            range = %range_label,
            status = status.as_u16(),
            bytes = %content_length,
            content_range = %content_range,
            latency_ms = headers_ms,
            upstream_url = %target.upstream_url,
            "bridge upstream returned non-2xx status"
        );
    } else if is_head {
        tracing::info!(
            subsystem = "stream",
            method = "HEAD",
            infohash = %infohash,
            range = %range_label,
            status = status.as_u16(),
            bytes = %content_length,
            content_range = %content_range,
            latency_ms = headers_ms,
            "bridge /stream response"
        );
    }

    if is_head {
        return (status, headers, Body::empty()).into_response();
    }

    let stream_guard = UpstreamStreamGuard {
        infohash: infohash.to_string(),
        upstream_url: target.upstream_url,
        range_label,
        started_at,
        bytes_forwarded: 0,
        first_byte_logged: !status.is_success(),
        completed: false,
        superseded: false,
    };

    let body_stream = Box::pin(resp.bytes_stream());
    let status_u16 = status.as_u16();
    let byte_stream = stream::unfold(
        (
            body_stream,
            cancel_rx,
            req_cancel_rx,
            stream_guard,
            status_u16,
            content_length,
            content_range,
            headers_ms,
        ),
        |(
            mut body_stream,
            mut cancel_rx,
            mut req_cancel_rx,
            mut guard,
            status_u16,
            content_length,
            content_range,
            headers_ms,
        )| async move {
            if *cancel_rx.borrow()
                || req_cancel_rx.as_ref().is_some_and(|rx| *rx.borrow())
            {
                guard.mark_superseded(req_cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()));
                return None;
            }
            loop {
                let next_chunk = tokio::select! {
                    biased;
                    _ = cancel_rx.changed() => {
                        return None;
                    }
                    _ = wait_optional_cancel(&mut req_cancel_rx) => {
                        guard.mark_superseded(true);
                        return None;
                    }
                    item = body_stream.next() => item,
                };
                match next_chunk {
                    Some(Ok(data)) => {
                        if data.is_empty() {
                            continue;
                        }
                        if !guard.first_byte_logged {
                            guard.first_byte_logged = true;
                            tracing::info!(
                                subsystem = "stream",
                                method = "GET",
                                infohash = %guard.infohash,
                                range = %guard.range_label,
                                status = status_u16,
                                bytes = %content_length,
                                content_range = %content_range,
                                latency_ms = guard.started_at.elapsed().as_millis(),
                                headers_ms,
                                "bridge /stream response"
                            );
                        }
                        guard.bytes_forwarded = guard.bytes_forwarded.saturating_add(data.len() as u64);
                        return Some((
                            Ok::<Bytes, std::io::Error>(data),
                            (
                                body_stream,
                                cancel_rx,
                                req_cancel_rx,
                                guard,
                                status_u16,
                                content_length,
                                content_range,
                                headers_ms,
                            ),
                        ));
                    }
                    Some(Err(err)) => {
                        tracing::warn!(
                            infohash = %guard.infohash,
                            range = %guard.range_label,
                            upstream_url = %guard.upstream_url,
                            bytes_forwarded = guard.bytes_forwarded,
                            elapsed_ms = guard.started_at.elapsed().as_millis(),
                            error = %err,
                            "bridge upstream stream read error"
                        );
                        guard.mark_completed();
                        return Some((
                            Err(std::io::Error::other(format!(
                                "upstream stream error: {err}"
                            ))),
                            (
                                body_stream,
                                cancel_rx,
                                req_cancel_rx,
                                guard,
                                status_u16,
                                content_length,
                                content_range,
                                headers_ms,
                            ),
                        ));
                    }
                    None => {
                        if !guard.first_byte_logged {
                            guard.first_byte_logged = true;
                            tracing::info!(
                                subsystem = "stream",
                                method = "GET",
                                infohash = %guard.infohash,
                                range = %guard.range_label,
                                status = status_u16,
                                bytes = %content_length,
                                content_range = %content_range,
                                latency_ms = guard.started_at.elapsed().as_millis(),
                                headers_ms,
                                "bridge /stream response"
                            );
                        }
                        guard.mark_completed();
                        return None;
                    }
                }
            }
        },
    );

    (status, headers, Body::from_stream(byte_stream)).into_response()
}

async fn stream_get_handler(
    State(state): State<Arc<BridgeState>>,
    Path(infohash): Path<String>,
    req_headers: HeaderMap,
) -> Response {
    if let Some(target) = state.get_raw_target(&infohash) {
        return forward_raw_request(&state, &infohash, Method::GET, target, &req_headers).await;
    }

    let swarm = Arc::clone(&state.swarm);
    let Some(meta) = swarm.media_metadata(&infohash) else {
        return (StatusCode::NOT_FOUND, "media not found").into_response();
    };

    let total_size = meta.size_bytes;
    let range_header = req_headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok());

    let (status, start, end) = match parse_http_range(range_header, total_size) {
        Ok(Some((s, e))) => (StatusCode::PARTIAL_CONTENT, s, e),
        Ok(None) => {
            if total_size == 0 {
                let mut headers = HeaderMap::new();
                headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                headers.insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
                if let Ok(ct_val) = HeaderValue::from_str(&meta.mime_type) {
                    headers.insert(CONTENT_TYPE, ct_val);
                }
                return (StatusCode::OK, headers, Body::empty()).into_response();
            }
            (StatusCode::OK, 0, total_size - 1)
        }
        Err(_) => {
            let mut headers = HeaderMap::new();
            if let Ok(cr) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
                headers.insert(CONTENT_RANGE, cr);
            }
            return (StatusCode::RANGE_NOT_SATISFIABLE, headers, Body::empty()).into_response();
        }
    };

    swarm.set_active_read_offset(&infohash, start);
    let reader_guard = StreamReaderGuard::new(Arc::clone(&swarm), infohash.clone(), start);

    let (mut file_stream, stream_gen, gen_rx) =
        match swarm.open_stream_with_gen_and_watch(&infohash).await {
            Ok((fs, stream_gen, rx)) => (fs, stream_gen, Some(rx)),
            Err(err) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to open stream: {err}"),
                )
                    .into_response();
            }
        };

    if start > 0
        && let Err(err) = file_stream.seek(SeekFrom::Start(start)).await
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to seek stream: {err}"),
        )
            .into_response();
    }

    let content_len = end - start + 1;
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(len_val) = HeaderValue::from_str(&content_len.to_string()) {
        headers.insert(CONTENT_LENGTH, len_val);
    }
    if let Ok(ct_val) = HeaderValue::from_str(&meta.mime_type) {
        headers.insert(CONTENT_TYPE, ct_val);
    }
    if status == StatusCode::PARTIAL_CONTENT
        && let Ok(cr) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total_size}"))
    {
        headers.insert(CONTENT_RANGE, cr);
    }

    let byte_stream = stream::unfold(
        (
            swarm,
            infohash,
            file_stream,
            stream_gen,
            gen_rx,
            reader_guard,
            start,
            content_len,
        ),
        |(
            swarm,
            infohash,
            mut fs,
            mut stream_gen,
            mut gen_rx,
            mut guard,
            current_offset,
            remaining,
        )| async move {
            if remaining == 0 {
                return None;
            }
            let to_read = remaining.min(STREAM_CHUNK_SIZE as u64) as usize;
            let mut buf = vec![0u8; to_read];
            let mut reacquire_attempts = 0u8;

            loop {
                let read_or_gen = tokio::select! {
                    biased;
                    res = fs.read(&mut buf) => Ok(res),
                    changed = async {
                        match gen_rx.as_mut() {
                            Some(rx) => rx.changed().await.is_ok(),
                            None => std::future::pending::<bool>().await,
                        }
                    } => Err(changed),
                };

                match read_or_gen {
                    Ok(Ok(0)) if reacquire_attempts < 16 => {
                        reacquire_attempts += 1;
                    }
                    Ok(Ok(0)) => {
                        return Some((
                            Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                format!(
                                    "stream {infohash} reached unexpected EOF at offset {current_offset}"
                                ),
                            )),
                            (
                                swarm,
                                infohash,
                                fs,
                                stream_gen,
                                gen_rx,
                                guard,
                                current_offset,
                                0,
                            ),
                        ));
                    }
                    Ok(Ok(n)) => {
                        buf.truncate(n);
                        let next_offset = current_offset.saturating_add(n as u64);
                        let next_remaining = remaining.saturating_sub(n as u64);
                        guard.update(next_offset);
                        return Some((
                            Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                            (
                                swarm,
                                infohash,
                                fs,
                                stream_gen,
                                gen_rx,
                                guard,
                                next_offset,
                                next_remaining,
                            ),
                        ));
                    }
                    Ok(Err(err))
                        if swarm.is_recoverable_stream_error(&infohash, stream_gen, &err)
                            && reacquire_attempts < 16 =>
                    {
                        reacquire_attempts += 1;
                    }
                    Ok(Err(err)) => {
                        return Some((
                            Err(err),
                            (
                                swarm,
                                infohash,
                                fs,
                                stream_gen,
                                gen_rx,
                                guard,
                                current_offset,
                                0,
                            ),
                        ));
                    }
                    Err(true) => {
                        if gen_rx
                            .as_ref()
                            .is_some_and(|rx| *rx.borrow() == stream_gen)
                        {
                            continue;
                        }
                    }
                    Err(false) => {
                        gen_rx = None;
                        continue;
                    }
                }

                match swarm
                    .reacquire_stream_with_watch_at(&infohash, current_offset, stream_gen)
                    .await
                {
                    Ok((new_fs, new_gen, new_rx)) => {
                        fs = new_fs;
                        stream_gen = new_gen;
                        gen_rx = Some(new_rx);
                        guard.reregister(current_offset);
                    }
                    Err(re_err) => {
                        return Some((
                            Err(std::io::Error::other(re_err.to_string())),
                            (
                                swarm,
                                infohash,
                                fs,
                                stream_gen,
                                gen_rx,
                                guard,
                                current_offset,
                                0,
                            ),
                        ));
                    }
                }
            }
        },
    );

    (status, headers, Body::from_stream(byte_stream)).into_response()
}

/// Parses an RFC 9110 `Range: bytes=...` header into inclusive `(start, end)` bounds.
pub fn parse_http_range(
    header: Option<&str>,
    total_size: u64,
) -> Result<Option<(u64, u64)>, crate::error::TriangleError> {
    use crate::error::TriangleError::InvalidRange;

    let Some(raw) = header else {
        return Ok(None);
    };
    if total_size == 0 {
        return Err(InvalidRange);
    }

    let raw = raw.trim();
    let spec = raw.strip_prefix("bytes=").ok_or(InvalidRange)?.trim();
    // Multi-range requests are not needed for media players; reject cleanly with 416.
    if spec.contains(',') {
        return Err(InvalidRange);
    }
    let (start_str, end_str) = spec.split_once('-').ok_or(InvalidRange)?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        // Suffix range: bytes=-N
        let suffix_len: u64 = end_str.parse().map_err(|_| InvalidRange)?;
        if suffix_len == 0 {
            return Err(InvalidRange);
        }
        let start = total_size.saturating_sub(suffix_len);
        return Ok(Some((start, total_size - 1)));
    }

    let start: u64 = start_str.parse().map_err(|_| InvalidRange)?;
    if start >= total_size {
        return Err(InvalidRange);
    }

    let end = if end_str.is_empty() {
        total_size - 1
    } else {
        let parsed_end: u64 = end_str.parse().map_err(|_| InvalidRange)?;
        if parsed_end < start {
            return Err(InvalidRange);
        }
        parsed_end.min(total_size - 1)
    };

    Ok(Some((start, end)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::TriangleError;

    #[test]
    fn parses_rfc9110_byte_ranges() {
        assert_eq!(parse_http_range(None, 1000), Ok(None));
        assert_eq!(parse_http_range(Some("bytes=0-99"), 1000), Ok(Some((0, 99))));
        assert_eq!(parse_http_range(Some("bytes=500-"), 1000), Ok(Some((500, 999))));
        assert_eq!(parse_http_range(Some("bytes=-200"), 1000), Ok(Some((800, 999))));
        assert_eq!(parse_http_range(Some("bytes=900-5000"), 1000), Ok(Some((900, 999))));
        assert_eq!(parse_http_range(Some("bytes=1000-"), 1000), Err(TriangleError::InvalidRange));
        assert_eq!(parse_http_range(Some("bytes=500-400"), 1000), Err(TriangleError::InvalidRange));
        assert_eq!(parse_http_range(Some("bytes=-0"), 1000), Err(TriangleError::InvalidRange));

        // 100 GiB+ 64-bit range calculations
        let hundred_gib: u64 = 100 * 1024 * 1024 * 1024;
        assert_eq!(
            parse_http_range(Some("bytes=4294967296-4295000000"), hundred_gib),
            Ok(Some((4_294_967_296, 4_295_000_000)))
        );
        assert_eq!(
            parse_http_range(Some("bytes=-1048576"), hundred_gib),
            Ok(Some((hundred_gib - 1_048_576, hundred_gib - 1)))
        );
    }

    #[test]
    fn is_open_ended_range_classifies_open_vs_bounded_requests() {
        let mut headers = HeaderMap::new();
        assert!(is_open_ended_range(&headers));

        headers.insert(RANGE, HeaderValue::from_static("bytes=0-"));
        assert!(is_open_ended_range(&headers));

        headers.insert(RANGE, HeaderValue::from_static("bytes=1048576-"));
        assert!(is_open_ended_range(&headers));

        headers.insert(RANGE, HeaderValue::from_static("bytes=0-262143"));
        assert!(!is_open_ended_range(&headers));

        headers.insert(RANGE, HeaderValue::from_static("bytes=-65536"));
        assert!(!is_open_ended_range(&headers));
    }
}
