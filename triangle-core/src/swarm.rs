use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::SeekFrom;
#[cfg(not(unix))]
use std::io::{Read, Seek};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::Context;
use bytes::Bytes;
use librqbit::api::TorrentIdOrHash;
use librqbit::spawn_utils::BlockingSpawner;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{
    AddTorrent, AddTorrentOptions, ConnectionOptions, FileInfos, ListenerOptions, ManagedTorrent,
    PeerConnectionOptions, Session, SessionOptions, TorrentMetadata, TorrentStatsState,
};

type ManagedTorrentHandle = Arc<ManagedTorrent>;
use librqbit_bencode::{WithRawBytes, bencode_serialize_to_writer};
use librqbit_buffers::ByteBufOwned;
use librqbit_core::Id20;
use librqbit_core::lengths::{Lengths, ValidPieceIndex};
use librqbit_core::torrent_metainfo::{TorrentMetaV1Info, TorrentMetaV1Owned};
use librqbit_sha1_wrapper::{ISha1, Sha1 as TorrentSha1};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{Notify, watch};
use tracing::{debug, info, warn};

use crate::catalog::{
    MediaItem, MediaType, infer_video_mime_from_name, infer_video_mime_type,
    validate_video_share_input,
};
use crate::error::TriangleError;

/// Combined `AsyncRead + AsyncSeek` trait for boxed stream handles.
pub trait AsyncReadSeek: tokio::io::AsyncRead + tokio::io::AsyncSeek {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncSeek + ?Sized> AsyncReadSeek for T {}

/// Default RAM ring buffer cap per received stream (64 MiB).
pub const DEFAULT_RAM_BUFFER_BYTES: u64 = 64 * 1024 * 1024;
const HEADER_FOOTER_PIN_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const EVICTED_PIECE_ERR_MARKER: &str = "piece not resident in RAM ring buffer";

/// Configuration for the LAN-only BitTorrent swarm manager.
#[derive(Debug, Clone)]
pub struct SwarmConfig {
    pub max_ram_buffer_bytes: u64,
    pub bt_listen_port: u16,
    pub sharing_enabled: bool,
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            max_ram_buffer_bytes: DEFAULT_RAM_BUFFER_BYTES,
            bt_listen_port: 0,
            sharing_enabled: true,
        }
    }
}

/// FFI-friendly runtime statistics for an active torrent swarm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmStats {
    pub infohash: String,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub ram_cached_bytes: u64,
    pub ram_capacity_bytes: u64,
    pub peer_count: u32,
    pub is_seeding: bool,
}

/// Shared bounded in-memory piece cache for a single streamed torrent.
pub struct RamRingCache {
    capacity_bytes: usize,
    lengths: Lengths,
    target_file_id: usize,
    pinned_pieces: HashSet<u32>,
    active_read_piece: AtomicU64,
    peak_resident_bytes: AtomicU64,
    hit_count: AtomicU64,
    miss_count: AtomicU64,
    evicted_pieces_total: AtomicU64,
    next_reader_id: AtomicU64,
    lookahead_pieces: u32,
    inner: Mutex<RamRingInner>,
    notify: Arc<Notify>,
}

struct RamRingInner {
    pieces: HashMap<u32, Box<[u8]>>,
    verified_pieces: HashSet<u32>,
    piece_last_write_seq: HashMap<u32, u64>,
    write_seq: u64,
    lru_order: VecDeque<u32>,
    active_readers: HashMap<u64, u64>,
    resident_bytes: usize,
}

impl RamRingCache {
    /// Creates a bounded RAM cache for the given torrent geometry.
    pub fn new(capacity_bytes: usize, lengths: Lengths, total_len: u64) -> Self {
        let piece_len = lengths.default_piece_length().max(1) as u64;
        let total_pieces = lengths.total_pieces();
        let mut pinned_pieces = HashSet::new();

        if total_pieces >= 8 && capacity_bytes >= (piece_len as usize).saturating_mul(8) {
            let max_pinned_bytes = (capacity_bytes / 4).max(piece_len as usize) as u64;
            let header_bytes = HEADER_FOOTER_PIN_BYTES.min(total_len).min(max_pinned_bytes / 2);
            let header_count = header_bytes.div_ceil(piece_len).max(1) as u32;
            for p in 0..header_count.min(total_pieces) {
                pinned_pieces.insert(p);
            }

            let footer_bytes = HEADER_FOOTER_PIN_BYTES.min(total_len).min(max_pinned_bytes / 2);
            let footer_count = footer_bytes.div_ceil(piece_len).max(1) as u32;
            let footer_start = total_pieces.saturating_sub(footer_count);
            for p in footer_start..total_pieces {
                pinned_pieces.insert(p);
            }
        } else if total_pieces >= 4 && capacity_bytes >= (piece_len as usize).saturating_mul(4) {
            // Preserve the first and last piece on moderate small-capacity caches (e.g. unit tests).
            pinned_pieces.insert(0);
            pinned_pieces.insert(total_pieces - 1);
        }

        let lookahead_bytes = (capacity_bytes / 2).max(piece_len as usize) as u64;
        let lookahead_pieces = u32::try_from(lookahead_bytes.div_ceil(piece_len).max(1))
            .unwrap_or(u32::MAX);

        Self {
            capacity_bytes: capacity_bytes.max(piece_len as usize),
            lengths,
            target_file_id: 0,
            pinned_pieces,
            active_read_piece: AtomicU64::new(0),
            peak_resident_bytes: AtomicU64::new(0),
            hit_count: AtomicU64::new(0),
            miss_count: AtomicU64::new(0),
            evicted_pieces_total: AtomicU64::new(0),
            next_reader_id: AtomicU64::new(1),
            lookahead_pieces,
            inner: Mutex::new(RamRingInner {
                pieces: HashMap::new(),
                verified_pieces: HashSet::new(),
                piece_last_write_seq: HashMap::new(),
                write_seq: 0,
                lru_order: VecDeque::new(),
                active_readers: HashMap::new(),
                resident_bytes: 0,
            }),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn set_active_read_offset(&self, file_offset: u64, file_abs_offset: u64) {
        let dpl = self.lengths.default_piece_length().max(1) as u64;
        let piece = file_abs_offset.saturating_add(file_offset) / dpl;
        self.active_read_piece.store(piece, Ordering::Relaxed);
    }

    pub fn register_reader(&self, file_offset: u64) -> u64 {
        let id = self.next_reader_id.fetch_add(1, Ordering::Relaxed);
        self.update_reader(id, file_offset);
        id
    }

    pub fn update_reader(&self, reader_id: u64, file_offset: u64) {
        let dpl = self.lengths.default_piece_length().max(1) as u64;
        let piece = file_offset / dpl;
        if let Ok(mut inner) = self.inner.lock() {
            inner.active_readers.insert(reader_id, piece);
            if let Some(&min_piece) = inner.active_readers.values().min() {
                self.active_read_piece.store(min_piece, Ordering::Relaxed);
            }
        }
    }

    pub fn unregister_reader(&self, reader_id: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.active_readers.remove(&reader_id);
            if let Some(&min_piece) = inner.active_readers.values().min() {
                self.active_read_piece.store(min_piece, Ordering::Relaxed);
            }
        }
    }

    pub fn resident_bytes(&self) -> u64 {
        self.inner
            .lock()
            .map(|g| g.resident_bytes as u64)
            .unwrap_or(0)
    }

    pub fn peak_resident_bytes(&self) -> u64 {
        self.peak_resident_bytes.load(Ordering::Relaxed)
    }

    pub fn capacity_bytes(&self) -> u64 {
        self.capacity_bytes as u64
    }

    pub fn hits(&self) -> u64 {
        self.hit_count.load(Ordering::Relaxed)
    }

    pub fn misses(&self) -> u64 {
        self.miss_count.load(Ordering::Relaxed)
    }

    pub fn evicted_pieces_total(&self) -> u64 {
        self.evicted_pieces_total.load(Ordering::Relaxed)
    }

    pub fn clear(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.pieces.clear();
            inner.verified_pieces.clear();
            inner.piece_last_write_seq.clear();
            inner.lru_order.clear();
            inner.resident_bytes = 0;
        }
    }

    pub fn mark_piece_verified(&self, piece_index: u32) {
        if let Ok(mut inner) = self.inner.lock()
            && inner.pieces.contains_key(&piece_index)
        {
            inner.verified_pieces.insert(piece_index);
        }
    }

    pub fn contains_offset(&self, file_abs_offset: u64, file_offset: u64) -> bool {
        let dpl = self.lengths.default_piece_length().max(1) as u64;
        let Ok(piece_idx) = u32::try_from(file_abs_offset.saturating_add(file_offset) / dpl) else {
            return false;
        };
        self.contains_piece(piece_idx)
    }

    pub fn is_piece_pinned(&self, piece_index: u32) -> bool {
        self.pinned_pieces.contains(&piece_index)
    }

    pub fn contains_piece(&self, piece_index: u32) -> bool {
        self.inner
            .lock()
            .map(|g| g.pieces.contains_key(&piece_index))
            .unwrap_or(false)
    }

    fn piece_byte_len(&self, piece_index: u32) -> usize {
        self.lengths
            .validate_piece_index(piece_index)
            .map(|v| self.lengths.piece_length(v) as usize)
            .unwrap_or_else(|| self.lengths.default_piece_length() as usize)
    }

    pub fn write_at_abs(&self, mut abs_offset: u64, mut src: &[u8]) -> anyhow::Result<()> {
        let dpl = self.lengths.default_piece_length().max(1) as u64;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("RamRingCache lock poisoned"))?;

        while !src.is_empty() {
            let piece_idx: u32 = (abs_offset / dpl).try_into()?;
            let in_piece_off: usize = (abs_offset % dpl).try_into()?;
            let piece_size = self.piece_byte_len(piece_idx);
            let avail = piece_size.saturating_sub(in_piece_off);
            let to_copy = src.len().min(avail);
            if to_copy == 0 {
                anyhow::bail!("write out of piece bounds at abs_offset={abs_offset}");
            }

            inner.write_seq = inner.write_seq.wrapping_add(1);
            let seq = inner.write_seq;
            inner.piece_last_write_seq.insert(piece_idx, seq);

            if !inner.pieces.contains_key(&piece_idx) {
                self.evict_if_needed(&mut inner, piece_size, Some(piece_idx));
                let buf = vec![0u8; piece_size].into_boxed_slice();
                inner.resident_bytes += piece_size;
                self.peak_resident_bytes
                    .fetch_max(inner.resident_bytes as u64, Ordering::Relaxed);
                inner.pieces.insert(piece_idx, buf);
                inner.lru_order.push_back(piece_idx);
            } else {
                // Touch LRU
                inner.lru_order.retain(|&p| p != piece_idx);
                inner.lru_order.push_back(piece_idx);
            }

            if let Some(piece_buf) = inner.pieces.get_mut(&piece_idx) {
                piece_buf[in_piece_off..in_piece_off + to_copy].copy_from_slice(&src[..to_copy]);
            }

            abs_offset += to_copy as u64;
            src = &src[to_copy..];
        }

        drop(inner);
        self.notify.notify_waiters();
        Ok(())
    }

    pub fn read_at_abs(&self, mut abs_offset: u64, mut dst: &mut [u8]) -> anyhow::Result<()> {
        let dpl = self.lengths.default_piece_length().max(1) as u64;
        let inner = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("RamRingCache lock poisoned"))?;

        while !dst.is_empty() {
            let piece_idx: u32 = (abs_offset / dpl).try_into()?;
            let in_piece_off: usize = (abs_offset % dpl).try_into()?;
            let Some(piece_buf) = inner.pieces.get(&piece_idx) else {
                let misses = self.miss_count.fetch_add(1, Ordering::Relaxed) + 1;
                let hits = self.hit_count.load(Ordering::Relaxed);
                let buffer_pct =
                    (inner.resident_bytes as f64 / self.capacity_bytes.max(1) as f64) * 100.0;
                warn!(
                    subsystem = "buffer",
                    piece = piece_idx,
                    resident_bytes = inner.resident_bytes,
                    capacity_bytes = self.capacity_bytes,
                    buffer_pct = %format!("{buffer_pct:.1}%"),
                    hits,
                    misses,
                    "RAM ring buffer cache miss (piece evicted)"
                );
                anyhow::bail!("{EVICTED_PIECE_ERR_MARKER}: piece={piece_idx}");
            };
            self.hit_count.fetch_add(1, Ordering::Relaxed);
            let avail = piece_buf.len().saturating_sub(in_piece_off);
            let to_copy = dst.len().min(avail);
            if to_copy == 0 {
                anyhow::bail!("read out of piece bounds at abs_offset={abs_offset}");
            }
            dst[..to_copy].copy_from_slice(&piece_buf[in_piece_off..in_piece_off + to_copy]);
            abs_offset += to_copy as u64;
            dst = &mut dst[to_copy..];
        }

        Ok(())
    }

    fn evict_if_needed(
        &self,
        inner: &mut RamRingInner,
        incoming_bytes: usize,
        incoming_piece: Option<u32>,
    ) {
        let active_min = inner
            .active_readers
            .values()
            .copied()
            .min()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or_else(|| {
                u32::try_from(self.active_read_piece.load(Ordering::Relaxed)).unwrap_or(u32::MAX)
            });

        let is_protected = |p: u32, readers: &HashMap<u64, u64>| -> bool {
            if readers.is_empty() {
                let end = active_min.saturating_add(self.lookahead_pieces);
                p >= active_min && p <= end
            } else {
                let p64 = u64::from(p);
                let la = u64::from(self.lookahead_pieces);
                readers
                    .values()
                    .any(|&c| p64 >= c && p64 <= c.saturating_add(la))
            }
        };

        let is_exact_cursor = |p: u32, readers: &HashMap<u64, u64>| -> bool {
            if readers.is_empty() {
                p == active_min
            } else {
                let p64 = u64::from(p);
                readers.values().any(|&c| p64 == c)
            }
        };

        let min_cursor_distance = |p: u32, readers: &HashMap<u64, u64>| -> u64 {
            if readers.is_empty() {
                u64::from(p).abs_diff(u64::from(active_min))
            } else {
                let p64 = u64::from(p);
                readers
                    .values()
                    .map(|&c| p64.abs_diff(c))
                    .min()
                    .unwrap_or(0)
            }
        };

        let mut evicted_in_pass = 0u64;
        while inner.resident_bytes + incoming_bytes > self.capacity_bytes {
            // Never evict an unverified in-flight piece while any verified piece can be evicted,
            // otherwise partial zero-filled reallocations fail librqbit's SHA-1 check and drop peers.
            let behind_verified = inner
                .pieces
                .keys()
                .copied()
                .filter(|&p| {
                    incoming_piece != Some(p)
                        && inner.verified_pieces.contains(&p)
                        && !self.pinned_pieces.contains(&p)
                        && !is_protected(p, &inner.active_readers)
                        && p < active_min
                })
                .min();

            let ahead_verified = behind_verified.or_else(|| {
                inner
                    .pieces
                    .keys()
                    .copied()
                    .filter(|&p| {
                        incoming_piece != Some(p)
                            && inner.verified_pieces.contains(&p)
                            && !self.pinned_pieces.contains(&p)
                            && !is_protected(p, &inner.active_readers)
                    })
                    .max_by_key(|&p| min_cursor_distance(p, &inner.active_readers))
            });

            let verified_candidate = ahead_verified
                .or_else(|| {
                    inner
                        .pieces
                        .keys()
                        .copied()
                        .filter(|&p| {
                            incoming_piece != Some(p)
                                && inner.verified_pieces.contains(&p)
                                && !is_exact_cursor(p, &inner.active_readers)
                                && !self.pinned_pieces.contains(&p)
                        })
                        .max_by_key(|&p| min_cursor_distance(p, &inner.active_readers))
                })
                .or_else(|| {
                    inner
                        .pieces
                        .keys()
                        .copied()
                        .filter(|&p| {
                            incoming_piece != Some(p)
                                && inner.verified_pieces.contains(&p)
                                && !self.pinned_pieces.contains(&p)
                        })
                        .max_by_key(|&p| min_cursor_distance(p, &inner.active_readers))
                })
                .or_else(|| {
                    inner
                        .pieces
                        .keys()
                        .copied()
                        .filter(|&p| {
                            incoming_piece != Some(p) && inner.verified_pieces.contains(&p)
                        })
                        .max_by_key(|&p| min_cursor_distance(p, &inner.active_readers))
                });

            // Last resort if RAM is saturated solely by in-flight pieces: evict oldest-touched unpinned first.
            let victim = verified_candidate
                .or_else(|| {
                    inner
                        .pieces
                        .keys()
                        .copied()
                        .filter(|&p| {
                            incoming_piece != Some(p)
                                && !self.pinned_pieces.contains(&p)
                                && !is_exact_cursor(p, &inner.active_readers)
                        })
                        .min_by_key(|&p| inner.piece_last_write_seq.get(&p).copied().unwrap_or(0))
                })
                .or_else(|| {
                    inner
                        .pieces
                        .keys()
                        .copied()
                        .filter(|&p| incoming_piece != Some(p) && !self.pinned_pieces.contains(&p))
                        .min_by_key(|&p| inner.piece_last_write_seq.get(&p).copied().unwrap_or(0))
                })
                .or_else(|| {
                    inner
                        .pieces
                        .keys()
                        .copied()
                        .filter(|&p| incoming_piece != Some(p))
                        .min_by_key(|&p| inner.piece_last_write_seq.get(&p).copied().unwrap_or(0))
                });

            let Some(victim_idx) = victim else {
                break;
            };

            if let Some(removed) = inner.pieces.remove(&victim_idx) {
                inner.resident_bytes = inner.resident_bytes.saturating_sub(removed.len());
                evicted_in_pass += 1;
            }
            inner.verified_pieces.remove(&victim_idx);
            inner.piece_last_write_seq.remove(&victim_idx);
            inner.lru_order.retain(|&p| p != victim_idx);
        }
        if evicted_in_pass > 0 {
            let total_evicted = self
                .evicted_pieces_total
                .fetch_add(evicted_in_pass, Ordering::Relaxed)
                + evicted_in_pass;
            let buffer_pct =
                (inner.resident_bytes as f64 / self.capacity_bytes.max(1) as f64) * 100.0;
            debug!(
                subsystem = "buffer",
                evicted_pieces = evicted_in_pass,
                total_evicted,
                resident_bytes = inner.resident_bytes,
                capacity_bytes = self.capacity_bytes,
                buffer_pct = %format!("{buffer_pct:.1}%"),
                "RAM ring buffer evicted pieces for seek/ahead"
            );
        }
    }
}

/// `StorageFactory` creating `RamRingStorage` instances (zero disk writes).
#[derive(Clone)]
pub struct RamRingStorageFactory {
    capacity_bytes: usize,
    registry: Arc<RwLock<HashMap<String, Arc<RamRingCache>>>>,
}

impl RamRingStorageFactory {
    pub fn new(
        capacity_bytes: u64,
        registry: Arc<RwLock<HashMap<String, Arc<RamRingCache>>>>,
    ) -> Self {
        Self {
            capacity_bytes: capacity_bytes.min(usize::MAX as u64) as usize,
            registry,
        }
    }
}

impl StorageFactory for RamRingStorageFactory {
    type Storage = RamRingStorage;

    fn create(
        &self,
        shared: &librqbit::ManagedTorrentShared,
        metadata: &TorrentMetadata,
    ) -> anyhow::Result<Self::Storage> {
        let infohash_hex = hex_id20(&shared.info_hash);
        let total_len = metadata.lengths().total_length();
        let cache = Arc::new(RamRingCache::new(
            self.capacity_bytes,
            *metadata.lengths(),
            total_len,
        ));
        if let Ok(mut guard) = self.registry.write() {
            guard.insert(infohash_hex, Arc::clone(&cache));
        }
        Ok(RamRingStorage {
            file_infos: metadata.file_infos.clone(),
            cache,
        })
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

/// `TorrentStorage` backed strictly by a bounded in-memory ring buffer.
pub struct RamRingStorage {
    file_infos: FileInfos,
    cache: Arc<RamRingCache>,
}

impl TorrentStorage for RamRingStorage {
    fn init(
        &mut self,
        _shared: &librqbit::ManagedTorrentShared,
        _metadata: &TorrentMetadata,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        let fi = self
            .file_infos
            .get(file_id)
            .with_context(|| format!("invalid file_id {file_id}"))?;
        let abs_offset = fi
            .offset_in_torrent
            .checked_add(offset)
            .context("file offset overflow")?;
        self.cache.read_at_abs(abs_offset, buf)?;
        if file_id == self.cache.target_file_id {
            self.cache.set_active_read_offset(offset, fi.offset_in_torrent);
        }
        Ok(())
    }

    fn pwrite_all(&self, file_id: usize, offset: u64, buf: &[u8]) -> anyhow::Result<()> {
        let fi = self
            .file_infos
            .get(file_id)
            .with_context(|| format!("invalid file_id {file_id}"))?;
        let abs_offset = fi
            .offset_in_torrent
            .checked_add(offset)
            .context("file offset overflow")?;
        self.cache.write_at_abs(abs_offset, buf)
    }

    fn remove_file(&self, _file_id: usize, _filename: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove_directory_if_empty(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn ensure_file_length(&self, _file_id: usize, _length: u64) -> anyhow::Result<()> {
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(Self {
            file_infos: self.file_infos.clone(),
            cache: Arc::clone(&self.cache),
        }))
    }

    fn on_piece_completed(&self, piece_index: ValidPieceIndex) -> anyhow::Result<()> {
        self.cache.mark_piece_verified(piece_index.get());
        self.cache.notify.notify_waiters();
        Ok(())
    }
}

/// Read-only `StorageFactory` for seeding an existing local file without copying or mutating it.
#[derive(Clone)]
struct ReadOnlySourceStorageFactory {
    source_path: PathBuf,
}

impl StorageFactory for ReadOnlySourceStorageFactory {
    type Storage = ReadOnlySourceStorage;

    fn create(
        &self,
        _shared: &librqbit::ManagedTorrentShared,
        _metadata: &TorrentMetadata,
    ) -> anyhow::Result<Self::Storage> {
        let file = open_source_file(&self.source_path)
            .with_context(|| format!("failed to open source file {:?}", self.source_path))?;
        Ok(ReadOnlySourceStorage {
            source_path: self.source_path.clone(),
            file: Mutex::new(file),
        })
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

struct ReadOnlySourceStorage {
    source_path: PathBuf,
    file: Mutex<File>,
}

impl TorrentStorage for ReadOnlySourceStorage {
    fn init(
        &mut self,
        _shared: &librqbit::ManagedTorrentShared,
        _metadata: &TorrentMetadata,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        if file_id != 0 {
            anyhow::bail!("read-only single-file storage does not have file_id {file_id}");
        }
        let guard = self
            .file
            .lock()
            .map_err(|_| anyhow::anyhow!("source file lock poisoned"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            guard.read_exact_at(buf, offset)?;
        }
        #[cfg(not(unix))]
        {
            let mut guard = guard;
            guard.seek(SeekFrom::Start(offset))?;
            guard.read_exact(buf)?;
        }
        Ok(())
    }

    fn pwrite_all(&self, _file_id: usize, _offset: u64, _buf: &[u8]) -> anyhow::Result<()> {
        anyhow::bail!("read-only seeder storage refuses writes")
    }

    fn remove_file(&self, _file_id: usize, _filename: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove_directory_if_empty(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn ensure_file_length(&self, _file_id: usize, _length: u64) -> anyhow::Result<()> {
        Ok(())
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        let file = open_source_file(&self.source_path)?;
        Ok(Box::new(Self {
            source_path: self.source_path.clone(),
            file: Mutex::new(file),
        }))
    }
}

struct ManagedEntry {
    handle: ManagedTorrentHandle,
    item: MediaItem,
    peer_addrs: Vec<SocketAddr>,
    is_seeding: bool,
    generation: u64,
    generation_tx: watch::Sender<u64>,
    nudge_cancel_tx: watch::Sender<bool>,
    stop_cancel_tx: watch::Sender<bool>,
    stream_epoch: u64,
}

/// Manages the LAN-only `librqbit` session, seeded files, and RAM-buffered streams.
pub struct SwarmManager {
    session: Arc<Session>,
    bt_listen_port: u16,
    max_ram_buffer_bytes: u64,
    sharing_enabled: Arc<AtomicBool>,
    ram_caches: Arc<RwLock<HashMap<String, Arc<RamRingCache>>>>,
    peak_ram_bytes_map: Arc<RwLock<HashMap<String, u64>>>,
    reacquire_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    entries: Arc<RwLock<HashMap<String, ManagedEntry>>>,
    next_stream_epoch: AtomicU64,
    spawner: BlockingSpawner,
}

impl SwarmManager {
    /// Initializes a LAN-only `librqbit` session (DHT=off, UPnP=off, Trackers=off, LSD=on, Persistence=off).
    pub async fn new(config: SwarmConfig) -> Result<Self, TriangleError> {
        let ram_caches: Arc<RwLock<HashMap<String, Arc<RamRingCache>>>> =
            Arc::new(RwLock::new(HashMap::new()));

        let storage_factory =
            RamRingStorageFactory::new(config.max_ram_buffer_bytes, Arc::clone(&ram_caches))
                .boxed();

        let opts = SessionOptions {
            dht: None,
            disable_trackers: true,
            fastresume: false,
            persistence: None,
            disable_local_service_discovery: false,
            ipv4_only: true,
            // Raise the blocking permit ceiling so concurrent FileStream instances never starve chunk writes.
            runtime_worker_threads: Some(64),
            connect: Some(ConnectionOptions {
                enable_tcp: true,
                proxy_url: None,
                peer_opts: Some(PeerConnectionOptions {
                    connect_timeout: Some(Duration::from_secs(5)),
                    read_write_timeout: Some(Duration::from_secs(20)),
                    keep_alive_interval: Some(Duration::from_secs(5)),
                    ..Default::default()
                }),
            }),
            listen: Some(ListenerOptions {
                listen_addr: SocketAddr::from(([0, 0, 0, 0], config.bt_listen_port)),
                enable_upnp_port_forwarding: false,
                ipv4_only: true,
                ..Default::default()
            }),
            default_storage_factory: Some(storage_factory),
            ..Default::default()
        };

        // Dummy path is never written to because RamRingStorageFactory / ReadOnlySourceStorageFactory
        // handle all I/O without creating files on disk.
        let virtual_root = PathBuf::from(".");
        let session = Session::new_with_opts(virtual_root, opts)
            .await
            .map_err(|err| TriangleError::Swarm {
                reason: format!("failed to start librqbit session: {err}"),
            })?;

        let bt_listen_port = session
            .listen_addr()
            .map(|a| a.port())
            .or_else(|| session.announce_port())
            .unwrap_or(config.bt_listen_port);

        info!(bt_listen_port, "initialized LAN-only librqbit session");

        Ok(Self {
            session,
            bt_listen_port,
            max_ram_buffer_bytes: config.max_ram_buffer_bytes,
            sharing_enabled: Arc::new(AtomicBool::new(config.sharing_enabled)),
            ram_caches,
            peak_ram_bytes_map: Arc::new(RwLock::new(HashMap::new())),
            reacquire_locks: Mutex::new(HashMap::new()),
            entries: Arc::new(RwLock::new(HashMap::new())),
            next_stream_epoch: AtomicU64::new(1),
            spawner: BlockingSpawner::new(1),
        })
    }

    pub fn bt_listen_port(&self) -> u16 {
        self.bt_listen_port
    }

    pub fn max_ram_buffer_bytes(&self) -> u64 {
        self.max_ram_buffer_bytes
    }

    pub fn is_sharing_enabled(&self) -> bool {
        self.sharing_enabled.load(Ordering::Acquire)
    }

    /// Toggles seeding on or off across all locally shared torrents.
    pub async fn set_sharing_enabled(&self, enabled: bool) -> Result<(), TriangleError> {
        self.sharing_enabled.store(enabled, Ordering::Release);
        let handles: Vec<ManagedTorrentHandle> = self
            .entries
            .read()
            .map(|g| {
                g.values()
                    .filter(|e| e.is_seeding)
                    .map(|e| e.handle.clone())
                    .collect()
            })
            .unwrap_or_default();

        for handle in handles {
            let res = if enabled {
                self.session.unpause(&handle).await
            } else {
                self.session.pause(&handle).await
            };
            if let Err(err) = res {
                warn!("failed to toggle pause on seeded torrent: {err}");
            }
        }
        Ok(())
    }

    /// Creates a trackerless torrent for a local file and seeds it read-only from disk.
    pub async fn share_file(
        &self,
        path: String,
        title: Option<String>,
        media_type: MediaType,
        mime_type: Option<String>,
    ) -> Result<MediaItem, TriangleError> {
        let path_buf = PathBuf::from(&path);
        validate_video_share_input(&path_buf, title.as_deref(), mime_type.as_deref())?;
        let metadata = tokio::fs::metadata(&path_buf).await.map_err(|err| {
            TriangleError::Io {
                reason: format!("cannot stat source file {path}: {err}"),
            }
        })?;
        if !metadata.is_file() {
            return Err(TriangleError::InvalidConfig {
                reason: format!("path is not a regular file: {path}"),
            });
        }
        let metadata_len = metadata.len();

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

        let (infohash, torrent_bytes, hashed_size) =
            create_single_file_torrent_bytes(&path_buf, &final_title, &self.spawner)
                .await
                .map_err(|err| TriangleError::Swarm {
                    reason: format!("failed to hash/create torrent: {err}"),
                })?;

        if metadata_len != hashed_size {
            warn!(
                infohash = %infohash,
                metadata_len,
                hashed_size,
                "source file metadata length differed from hashed byte length; using hashed length"
            );
        }
        let size_bytes = hashed_size;

        let paused = !self.is_sharing_enabled();
        let storage_factory = ReadOnlySourceStorageFactory {
            source_path: path_buf,
        }
        .boxed();

        let add_resp = self
            .session
            .add_torrent(
                AddTorrent::from_bytes(torrent_bytes),
                Some(AddTorrentOptions {
                    paused,
                    overwrite: true,
                    disable_trackers: true,
                    storage_factory: Some(storage_factory),
                    ..Default::default()
                }),
            )
            .await
            .map_err(|err| TriangleError::Swarm {
                reason: format!("failed to add seeded torrent: {err}"),
            })?;

        let handle = add_resp.into_handle().ok_or_else(|| TriangleError::Swarm {
            reason: "missing torrent handle after add_torrent".to_owned(),
        })?;

        handle
            .wait_until_initialized()
            .await
            .map_err(|err| TriangleError::Swarm {
                reason: format!("seeded torrent failed initialization: {err}"),
            })?;

        let seed_stats = handle.stats();
        if !seed_stats.finished {
            warn!(
                infohash = %infohash,
                state = ?seed_stats.state,
                progress_bytes = seed_stats.progress_bytes,
                total_bytes = seed_stats.total_bytes,
                "seeded torrent did not report finished=true immediately after initialization"
            );
        }

        let item = MediaItem {
            infohash: infohash.clone(),
            title: final_title,
            media_type,
            size_bytes,
            mime_type: final_mime,
            duration_secs: None,
        };

        if let Ok(mut guard) = self.entries.write() {
            let (generation_tx, _) = watch::channel(1u64);
            let (nudge_cancel_tx, _) = watch::channel(false);
            let (stop_cancel_tx, _) = watch::channel(false);
            let stream_epoch = self.next_stream_epoch.fetch_add(1, Ordering::Relaxed);
            guard.insert(
                infohash,
                ManagedEntry {
                    handle,
                    item: item.clone(),
                    peer_addrs: Vec::new(),
                    is_seeding: true,
                    generation: 1,
                    generation_tx,
                    nudge_cancel_tx,
                    stop_cancel_tx,
                    stream_epoch,
                },
            );
        }

        Ok(item)
    }

    /// Removes a torrent from the session and clears any associated RAM cache.
    pub async fn remove_media(&self, infohash: &str) -> Result<(), TriangleError> {
        let key = infohash.to_ascii_lowercase();
        self.signal_entry_stop(&key);

        let lock = self.reacquire_lock_for(&key);
        let _guard = lock.lock().await;

        let entry = self
            .entries
            .write()
            .ok()
            .and_then(|mut g| g.remove(&key));

        self.clear_ram_cache_entry(&key);

        if let Some(entry) = entry {
            let _ = entry.nudge_cancel_tx.send(true);
            let _ = entry.stop_cancel_tx.send(true);
            let id = TorrentIdOrHash::Hash(entry.handle.info_hash());
            self.session
                .delete(id, false)
                .await
                .map_err(|err| TriangleError::Swarm {
                    reason: format!("failed to delete torrent {key}: {err}"),
                })?;
        }
        Ok(())
    }

    fn signal_entry_stop(&self, key: &str) {
        if let Ok(guard) = self.entries.read()
            && let Some(entry) = guard.get(key)
        {
            let _ = entry.nudge_cancel_tx.send(true);
            let _ = entry.stop_cancel_tx.send(true);
        }
    }

    fn clear_ram_cache_entry(&self, key: &str) {
        if let Ok(mut caches) = self.ram_caches.write()
            && let Some(cache) = caches.remove(key)
        {
            cache.clear();
        }
    }

    /// Returns infohashes of currently active non-seeding receiver torrents.
    pub fn active_receiver_infohashes(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .entries
            .read()
            .map(|g| {
                g.iter()
                    .filter(|(_, e)| !e.is_seeding)
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default();
        keys.sort();
        keys
    }

    /// Stops a non-seeding receiver stream cleanly, releasing RAM cache and session resources.
    /// Never stops or removes locally seeded (`is_seeding == true`) media.
    pub async fn stop_stream(&self, infohash: &str) -> Result<(), TriangleError> {
        let key = infohash.to_ascii_lowercase();
        if let Ok(guard) = self.entries.read() {
            match guard.get(&key) {
                Some(entry) if entry.is_seeding => return Ok(()),
                Some(entry) => {
                    let _ = entry.nudge_cancel_tx.send(true);
                    let _ = entry.stop_cancel_tx.send(true);
                }
                None => return Ok(()),
            }
        }

        let lock = self.reacquire_lock_for(&key);
        let _guard = lock.lock().await;

        let removed_entry = if let Ok(mut guard) = self.entries.write() {
            if guard.get(&key).is_some_and(|e| e.is_seeding) {
                return Ok(());
            }
            guard.remove(&key)
        } else {
            None
        };

        self.record_peak_ram(&key);
        self.clear_ram_cache_entry(&key);

        if let Some(entry) = removed_entry {
            let _ = entry.nudge_cancel_tx.send(true);
            let _ = entry.stop_cancel_tx.send(true);
            let id = TorrentIdOrHash::Hash(entry.handle.info_hash());
            if let Err(err) = self.session.delete(id, false).await {
                warn!(infohash = %key, "failed deleting receiver stream during stop_stream: {err}");
            } else {
                info!(infohash = %key, "stopped receiver stream and cleared RAM buffer");
            }
        }

        Ok(())
    }

    /// Stops all active non-seeding receiver streams without disturbing seeded files.
    pub async fn stop_all_receiver_streams(&self) -> Result<(), TriangleError> {
        self.stop_other_receiver_streams(None).await
    }

    async fn stop_other_receiver_streams(
        &self,
        keep_key: Option<&str>,
    ) -> Result<(), TriangleError> {
        let keys: Vec<String> = self
            .entries
            .read()
            .map(|g| {
                g.iter()
                    .filter(|(k, e)| !e.is_seeding && keep_key != Some(k.as_str()))
                    .map(|(k, _)| k.clone())
                    .collect()
            })
            .unwrap_or_default();

        for old_key in keys {
            if let Err(err) = self.stop_stream(&old_key).await {
                warn!(infohash = %old_key, "failed stopping superseded receiver stream: {err}");
            }
        }
        Ok(())
    }

    /// Starts or attaches to a RAM-only receiver stream for a peer's `MediaItem`.
    pub async fn start_stream(
        &self,
        item: &MediaItem,
        peer_addrs: Vec<SocketAddr>,
    ) -> Result<(), TriangleError> {
        let key = item.infohash.to_ascii_lowercase();
        let _ = self.stop_other_receiver_streams(Some(&key)).await;

        let lock = self.reacquire_lock_for(&key);
        let _guard = lock.lock().await;

        enum ExistingAction {
            Reuse,
            Recreate(ManagedTorrentHandle, watch::Sender<bool>, watch::Sender<bool>),
        }

        let existing_action = if let Ok(mut guard) = self.entries.write()
            && let Some(entry) = guard.get_mut(&key)
        {
            if entry.is_seeding {
                Some(ExistingAction::Reuse)
            } else {
                let mut gained_new_peer = false;
                for &addr in &peer_addrs {
                    if !entry.peer_addrs.contains(&addr) {
                        entry.peer_addrs.push(addr);
                        gained_new_peer = true;
                    }
                }
                let st = entry.handle.stats();
                let live_peers = st.live.as_ref().map(|l| l.snapshot.peer_stats.live).unwrap_or(0);
                let in_error = matches!(st.state, TorrentStatsState::Error);
                if in_error || (gained_new_peer && st.progress_bytes == 0 && live_peers == 0) {
                    Some(ExistingAction::Recreate(
                        Arc::clone(&entry.handle),
                        entry.nudge_cancel_tx.clone(),
                        entry.stop_cancel_tx.clone(),
                    ))
                } else {
                    Some(ExistingAction::Reuse)
                }
            }
        } else {
            None
        };

        let merged_peers = if let Ok(guard) = self.entries.read()
            && let Some(entry) = guard.get(&key)
        {
            entry.peer_addrs.clone()
        } else {
            peer_addrs.clone()
        };

        if let Some(ExistingAction::Reuse) = existing_action {
            return Ok(());
        }

        if let Some(ExistingAction::Recreate(old_handle, old_nudge_tx, old_stop_tx)) = existing_action {
            warn!(infohash = %key, peers = ?merged_peers, "recreating unhealthy or stalled receiver stream");
            let _ = old_nudge_tx.send(true);
            let _ = old_stop_tx.send(true);
            if let Ok(mut guard) = self.entries.write() {
                guard.remove(&key);
            }
            self.clear_ram_cache_entry(&key);
            let _ = delete_torrent_best_effort(&self.session, &key, Some(&old_handle)).await;
        } else {
            self.clear_ram_cache_entry(&key);
        }

        let (nudge_cancel_tx, _) = watch::channel(false);
        let (stop_cancel_tx, mut stop_cancel_rx) = watch::channel(false);

        let handle = add_stream_torrent_with_retry(
            &self.session,
            &key,
            &merged_peers,
            self.max_ram_buffer_bytes,
            &self.ram_caches,
            None,
            Some(&mut stop_cancel_rx),
        )
        .await?;

        // Nudge header & footer piece prioritization right away so container metadata arrives first.
        spawn_stream_nudges(&handle, item.size_bytes, &nudge_cancel_tx);

        if let Ok(mut guard) = self.entries.write() {
            let (generation_tx, _) = watch::channel(1u64);
            let stream_epoch = self.next_stream_epoch.fetch_add(1, Ordering::Relaxed);
            guard.insert(
                key,
                ManagedEntry {
                    handle,
                    item: item.clone(),
                    peer_addrs: merged_peers,
                    is_seeding: false,
                    generation: 1,
                    generation_tx,
                    nudge_cancel_tx,
                    stop_cancel_tx,
                    stream_epoch,
                },
            );
        }

        Ok(())
    }

    pub fn media_metadata(&self, infohash: &str) -> Option<MediaItem> {
        let key = infohash.to_ascii_lowercase();
        self.entries
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|e| e.item.clone()))
    }

    /// Subscribes to torrent generation updates for an infohash (wakes concurrent readers on reacquire).
    pub fn subscribe_generation(&self, infohash: &str) -> Option<watch::Receiver<u64>> {
        let key = infohash.to_ascii_lowercase();
        self.entries
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|e| e.generation_tx.subscribe()))
    }

    /// Opens a `librqbit` stream along with its current generation and generation watch channel
    /// under a consistent snapshot after any in-flight torrent reacquisition settles.
    pub async fn open_stream_with_gen_and_watch(
        &self,
        infohash: &str,
    ) -> Result<(Box<dyn AsyncReadSeek + Unpin + Send>, u64, watch::Receiver<u64>), TriangleError> {
        let key = infohash.to_ascii_lowercase();
        let lock = self.reacquire_lock_for(&key);
        let guard = lock.lock().await;
        let (handle, generation, gen_rx) = self
            .entries
            .read()
            .ok()
            .and_then(|g| {
                g.get(&key).map(|e| {
                    (
                        Arc::clone(&e.handle),
                        e.generation,
                        e.generation_tx.subscribe(),
                    )
                })
            })
            .ok_or_else(|| TriangleError::NotFound {
                infohash: key.clone(),
            })?;
        drop(guard);

        let fs = handle
            .stream(0)
            .await
            .map_err(|err| TriangleError::Swarm {
                reason: format!("failed to open stream for {key}: {err}"),
            })?;
        Ok((Box::new(fs), generation, gen_rx))
    }

    /// Opens a `librqbit` stream (`AsyncRead + AsyncSeek`) along with its current generation.
    pub async fn open_stream_with_gen(
        &self,
        infohash: &str,
    ) -> Result<(Box<dyn AsyncReadSeek + Unpin + Send>, u64), TriangleError> {
        let (fs, generation, _) = self.open_stream_with_gen_and_watch(infohash).await?;
        Ok((fs, generation))
    }

    /// Opens a `librqbit` stream (`AsyncRead + AsyncSeek`) for the given infohash.
    pub async fn open_stream(
        &self,
        infohash: &str,
    ) -> Result<Box<dyn AsyncReadSeek + Unpin + Send>, TriangleError> {
        let (fs, _) = self.open_stream_with_gen(infohash).await?;
        Ok(fs)
    }

    /// Registers an active HTTP stream reader cursor in `RamRingCache` and returns its ID.
    pub fn register_stream_reader(&self, infohash: &str, offset: u64) -> Option<u64> {
        let key = infohash.to_ascii_lowercase();
        self.ram_caches
            .read()
            .ok()
            .and_then(|caches| caches.get(&key).map(|c| c.register_reader(offset)))
    }

    /// Updates an active HTTP stream reader cursor in `RamRingCache`.
    pub fn update_stream_reader(&self, infohash: &str, reader_id: u64, offset: u64) {
        let key = infohash.to_ascii_lowercase();
        if let Ok(caches) = self.ram_caches.read()
            && let Some(cache) = caches.get(&key)
        {
            cache.update_reader(reader_id, offset);
        }
    }

    /// Unregisters an HTTP stream reader cursor from `RamRingCache`.
    pub fn unregister_stream_reader(&self, infohash: &str, reader_id: u64) {
        let key = infohash.to_ascii_lowercase();
        if let Ok(caches) = self.ram_caches.read()
            && let Some(cache) = caches.get(&key)
        {
            cache.unregister_reader(reader_id);
        }
    }

    /// Updates the active read cursor in `RamRingCache` ahead of an HTTP Range seek.
    pub fn set_active_read_offset(&self, infohash: &str, offset: u64) {
        let key = infohash.to_ascii_lowercase();
        if let Ok(caches) = self.ram_caches.read()
            && let Some(cache) = caches.get(&key)
        {
            cache.set_active_read_offset(offset, 0);
        }
    }

    /// Returns `true` if `err` represents an evicted RAM piece on a receiver stream.
    pub fn is_evicted_piece_error(&self, infohash: &str, err: &std::io::Error) -> bool {
        let key = infohash.to_ascii_lowercase();
        let is_seeding = self
            .entries
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|e| e.is_seeding))
            .unwrap_or(true);
        !is_seeding && err.to_string().contains(EVICTED_PIECE_ERR_MARKER)
    }

    /// Returns `true` if `err` is recoverable by re-attaching/reacquiring the stream
    /// (either an evicted RAM piece or a concurrent torrent reacquisition tearing down `old_handle`).
    pub fn is_recoverable_stream_error(
        &self,
        infohash: &str,
        stream_gen: u64,
        err: &std::io::Error,
    ) -> bool {
        if self.is_evicted_piece_error(infohash, err) {
            return true;
        }
        let key = infohash.to_ascii_lowercase();
        let (is_seeding, current_gen) = self
            .entries
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|e| (e.is_seeding, e.generation)))
            .unwrap_or((true, stream_gen));
        if is_seeding {
            return false;
        }
        current_gen != stream_gen || err.to_string().contains("no chunk tracker")
    }

    /// Returns the peak RAM bytes ever held in `RamRingCache` for `infohash` (including across reacquisitions).
    pub fn peak_ram_bytes(&self, infohash: &str) -> u64 {
        let key = infohash.to_ascii_lowercase();
        let current_peak = self
            .ram_caches
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|c| c.peak_resident_bytes()))
            .unwrap_or(0);
        let historical_peak = self
            .peak_ram_bytes_map
            .read()
            .ok()
            .and_then(|g| g.get(&key).copied())
            .unwrap_or(0);
        current_peak.max(historical_peak)
    }

    fn record_peak_ram(&self, key: &str) {
        record_peak_ram_into(&self.ram_caches, &self.peak_ram_bytes_map, key);
    }

    fn reacquire_lock_for(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .reacquire_locks
            .lock()
            .expect("reacquire_locks mutex poisoned");
        locks
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Transparently re-acquires a RAM-only stream at `offset` after a piece was evicted from `RamRingCache`.
    /// Also returns a fresh generation watch receiver attached to the current torrent handle.
    pub async fn reacquire_stream_with_watch_at(
        &self,
        infohash: &str,
        offset: u64,
        expected_gen: u64,
    ) -> Result<(Box<dyn AsyncReadSeek + Unpin + Send>, u64, watch::Receiver<u64>), TriangleError> {
        let key = infohash.to_ascii_lowercase();
        let lock = self.reacquire_lock_for(&key);
        let session = Arc::clone(&self.session);
        let entries = Arc::clone(&self.entries);
        let ram_caches = Arc::clone(&self.ram_caches);
        let peak_ram_bytes_map = Arc::clone(&self.peak_ram_bytes_map);
        let max_ram_buffer_bytes = self.max_ram_buffer_bytes;

        // Spawn so deleting and re-adding the torrent cannot be cancelled midway if the HTTP caller disconnects.
        let join = tokio::spawn(async move {
            let _guard = lock.lock_owned().await;

            let (
                current_gen,
                old_handle,
                peer_addrs,
                is_seeding,
                stream_epoch,
                old_nudge_tx,
                stop_cancel_tx,
                old_gen_rx,
            ) = entries
                .read()
                .ok()
                .and_then(|g| {
                    g.get(&key).map(|e| {
                        (
                            e.generation,
                            Arc::clone(&e.handle),
                            e.peer_addrs.clone(),
                            e.is_seeding,
                            e.stream_epoch,
                            e.nudge_cancel_tx.clone(),
                            e.stop_cancel_tx.clone(),
                            e.generation_tx.subscribe(),
                        )
                    })
                })
                .ok_or_else(|| TriangleError::NotFound {
                    infohash: key.clone(),
                })?;

            // Fast path 1: another concurrent request already reacquired to a newer generation.
            if current_gen != expected_gen {
                set_cache_active_offset(&ram_caches, &key, offset);
                return open_and_seek_stream(&old_handle, &key, offset)
                    .await
                    .map(|fs| (fs, current_gen, old_gen_rx));
            }

            // Fast path 2: piece became resident right before acquiring the lock.
            let cache_opt = ram_caches
                .read()
                .ok()
                .and_then(|caches| caches.get(&key).cloned());
            if let Some(cache) = cache_opt.as_ref().filter(|c| c.contains_offset(0, offset)) {
                cache.set_active_read_offset(offset, 0);
                return open_and_seek_stream(&old_handle, &key, offset)
                    .await
                    .map(|fs| (fs, current_gen, old_gen_rx));
            }

            if is_seeding {
                return Err(TriangleError::Swarm {
                    reason: format!("cannot reacquire seeded torrent {key}"),
                });
            }

            // Fast path 3: nothing has downloaded yet on a live torrent, so nothing was evicted.
            let cached_bytes = cache_opt.as_ref().map(|c| c.resident_bytes()).unwrap_or(0);
            let st = old_handle.stats();
            if cached_bytes == 0
                && st.progress_bytes == 0
                && matches!(st.state, TorrentStatsState::Live)
            {
                debug!(
                    infohash = %key,
                    offset,
                    expected_gen,
                    "skipping destructive reacquire on live 0-byte torrent"
                );
                if let Some(cache) = cache_opt {
                    cache.set_active_read_offset(offset, 0);
                }
                return open_and_seek_stream(&old_handle, &key, offset)
                    .await
                    .map(|fs| (fs, current_gen, old_gen_rx));
            }

            let mut stop_cancel_rx = stop_cancel_tx.subscribe();
            if *stop_cancel_rx.borrow() {
                return Err(TriangleError::NotFound { infohash: key });
            }

            info!(
                subsystem = "buffer",
                infohash = %key,
                offset,
                expected_gen,
                capacity_bytes = max_ram_buffer_bytes,
                "reacquiring stream after RAM ring eviction"
            );

            let cached_torrent_bytes = old_handle
                .metadata
                .load_full()
                .map(|m| build_torrent_bytes_from_info(&m.info_bytes));

            let _ = old_nudge_tx.send(true);
            record_peak_ram_into(&ram_caches, &peak_ram_bytes_map, &key);
            if let Ok(mut caches) = ram_caches.write()
                && let Some(old_cache) = caches.remove(&key)
            {
                old_cache.clear();
            }

            if let Err(err) = delete_torrent_best_effort(&session, &key, Some(&old_handle)).await {
                warn!(infohash = %key, "failed deleting evicted torrent before reacquire: {err}");
            }

            let new_handle = add_stream_torrent_with_retry(
                &session,
                &key,
                &peer_addrs,
                max_ram_buffer_bytes,
                &ram_caches,
                cached_torrent_bytes.as_ref(),
                Some(&mut stop_cancel_rx),
            )
            .await?;

            let committed = if *stop_cancel_rx.borrow() {
                None
            } else if let Ok(mut guard) = entries.write()
                && let Some(entry) = guard.get_mut(&key)
                && entry.stream_epoch == stream_epoch
            {
                entry.handle = Arc::clone(&new_handle);
                entry.generation = entry.generation.saturating_add(1);
                entry.generation_tx.send_replace(entry.generation);
                Some((entry.generation, entry.generation_tx.subscribe()))
            } else {
                None
            };

            let Some((new_gen, new_gen_rx)) = committed else {
                let _ = delete_torrent_best_effort(&session, &key, Some(&new_handle)).await;
                if let Ok(mut caches) = ram_caches.write()
                    && let Some(cache) = caches.remove(&key)
                {
                    cache.clear();
                }
                return Err(TriangleError::NotFound { infohash: key });
            };

            set_cache_active_offset(&ram_caches, &key, offset);
            open_and_seek_stream(&new_handle, &key, offset)
                .await
                .map(|fs| (fs, new_gen, new_gen_rx))
        });

        join.await.map_err(|err| TriangleError::Swarm {
            reason: format!("reacquire task failed for {infohash}: {err}"),
        })?
    }

    /// Transparently re-acquires a RAM-only stream at `offset` after a piece was evicted from `RamRingCache`.
    /// If another concurrent connection already reacquired the torrent (`current_gen != expected_gen`),
    /// attaches to the new torrent generation without tearing it down.
    pub async fn reacquire_stream_at(
        &self,
        infohash: &str,
        offset: u64,
        expected_gen: u64,
    ) -> Result<(Box<dyn AsyncReadSeek + Unpin + Send>, u64), TriangleError> {
        let (fs, new_gen, _) = self
            .reacquire_stream_with_watch_at(infohash, offset, expected_gen)
            .await?;
        Ok((fs, new_gen))
    }

    /// Reads an exact byte range from the active torrent stream, updating the RAM cursor.
    pub async fn read_range(
        &self,
        infohash: &str,
        offset: u64,
        len: usize,
    ) -> Result<Bytes, TriangleError> {
        let mut stream = self.open_stream(infohash).await?;
        stream
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(|err| TriangleError::Io {
                reason: format!("seek failed at {offset}: {err}"),
            })?;

        let mut buf = vec![0u8; len];
        let mut read_total = 0;
        while read_total < len {
            let n = stream
                .read(&mut buf[read_total..])
                .await
                .map_err(|err| TriangleError::Io {
                    reason: format!("stream read failed: {err}"),
                })?;
            if n == 0 {
                break;
            }
            read_total += n;
        }
        buf.truncate(read_total);
        Ok(Bytes::from(buf))
    }

    pub fn stats(&self, infohash: &str) -> Result<SwarmStats, TriangleError> {
        let key = infohash.to_ascii_lowercase();
        let (handle, is_seeding) = self
            .entries
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|e| (Arc::clone(&e.handle), e.is_seeding)))
            .ok_or_else(|| TriangleError::NotFound {
                infohash: key.clone(),
            })?;

        let st = handle.stats();
        let peer_count = st
            .live
            .as_ref()
            .map(|l| l.snapshot.peer_stats.live)
            .unwrap_or(0);

        let ram_cached_bytes = self
            .ram_caches
            .read()
            .ok()
            .and_then(|g| g.get(&key).map(|c| c.resident_bytes()))
            .unwrap_or(0);
        let buffer_pct =
            (ram_cached_bytes as f64 / self.max_ram_buffer_bytes.max(1) as f64) * 100.0;

        debug!(
            subsystem = "buffer",
            infohash = %key,
            ram_cached_bytes,
            capacity_bytes = self.max_ram_buffer_bytes,
            buffer_pct = %format!("{buffer_pct:.1}%"),
            peer_count,
            "swarm stats"
        );

        Ok(SwarmStats {
            infohash: key,
            downloaded_bytes: st.progress_bytes,
            uploaded_bytes: st.uploaded_bytes,
            ram_cached_bytes,
            ram_capacity_bytes: self.max_ram_buffer_bytes,
            peer_count,
            is_seeding,
        })
    }

    /// Returns `(total_resident_bytes, max_ram_buffer_bytes)` across active RAM ring caches.
    pub fn total_ram_usage_bytes(&self) -> (u64, u64) {
        let used = self
            .ram_caches
            .read()
            .map(|g| g.values().map(|c| c.resident_bytes()).sum())
            .unwrap_or(0);
        (used, self.max_ram_buffer_bytes)
    }

    pub async fn shutdown(&self) {
        if let Ok(guard) = self.entries.read() {
            for entry in guard.values() {
                let _ = entry.nudge_cancel_tx.send(true);
                let _ = entry.stop_cancel_tx.send(true);
            }
        }
        self.session.stop().await;
        if let Ok(mut caches) = self.ram_caches.write() {
            for (_, cache) in caches.drain() {
                cache.clear();
            }
        }
    }
}

fn record_peak_ram_into(
    ram_caches: &Arc<RwLock<HashMap<String, Arc<RamRingCache>>>>,
    peak_ram_bytes_map: &Arc<RwLock<HashMap<String, u64>>>,
    key: &str,
) {
    let current_peak = ram_caches
        .read()
        .ok()
        .and_then(|g| g.get(key).map(|c| c.peak_resident_bytes()))
        .unwrap_or(0);
    if let Ok(mut peaks) = peak_ram_bytes_map.write() {
        let entry = peaks.entry(key.to_owned()).or_insert(0);
        *entry = (*entry).max(current_peak);
    }
}

fn set_cache_active_offset(
    ram_caches: &Arc<RwLock<HashMap<String, Arc<RamRingCache>>>>,
    key: &str,
    offset: u64,
) {
    if let Ok(caches) = ram_caches.read()
        && let Some(cache) = caches.get(key)
    {
        cache.set_active_read_offset(offset, 0);
    }
}

async fn open_and_seek_stream(
    handle: &ManagedTorrentHandle,
    key: &str,
    offset: u64,
) -> Result<Box<dyn AsyncReadSeek + Unpin + Send>, TriangleError> {
    let mut fs = handle
        .clone()
        .stream(0)
        .await
        .map_err(|err| TriangleError::Swarm {
            reason: format!("failed to open stream for {key}: {err}"),
        })?;
    if offset > 0 {
        fs.seek(SeekFrom::Start(offset))
            .await
            .map_err(|err| TriangleError::Io {
                reason: format!("seek failed on stream at {offset}: {err}"),
            })?;
    }
    Ok(Box::new(fs))
}

async fn delete_torrent_best_effort(
    session: &Session,
    key: &str,
    handle: Option<&ManagedTorrentHandle>,
) -> Result<(), TriangleError> {
    let id20 = match handle {
        Some(h) => Some(h.info_hash()),
        None => Id20::from_str(key).ok(),
    };
    let Some(id20) = id20 else {
        return Ok(());
    };
    session
        .delete(TorrentIdOrHash::Hash(id20), false)
        .await
        .map_err(|err| TriangleError::Swarm {
            reason: format!("failed deleting torrent {key}: {err}"),
        })
}

async fn wait_cancelled(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
}

fn spawn_stream_nudges(
    handle: &ManagedTorrentHandle,
    size_bytes: u64,
    cancel_tx: &watch::Sender<bool>,
) {
    if size_bytes == 0 {
        return;
    }
    for offset in [0u64, size_bytes.saturating_sub(1)] {
        let h = Arc::clone(handle);
        let mut cancel_rx = cancel_tx.subscribe();
        tokio::spawn(async move {
            let work = async {
                if let Ok(mut fs) = h.stream(0).await {
                    if offset > 0 && fs.seek(SeekFrom::Start(offset)).await.is_err() {
                        return;
                    }
                    let mut byte = [0u8; 1];
                    let _ = fs.read_exact(&mut byte).await;
                }
            };
            tokio::select! {
                biased;
                _ = wait_cancelled(&mut cancel_rx) => {}
                _ = tokio::time::timeout(Duration::from_secs(15), work) => {}
            }
        });
    }
}

fn build_torrent_bytes_from_info(info_bytes: &Bytes) -> Bytes {
    let mut out = Vec::with_capacity(8 + info_bytes.len());
    out.extend_from_slice(b"d4:info");
    out.extend_from_slice(info_bytes);
    out.push(b'e');
    Bytes::from(out)
}

async fn add_stream_torrent_with_retry(
    session: &Arc<Session>,
    key: &str,
    peer_addrs: &[SocketAddr],
    max_ram_buffer_bytes: u64,
    ram_caches: &Arc<RwLock<HashMap<String, Arc<RamRingCache>>>>,
    cached_torrent_bytes: Option<&Bytes>,
    mut cancel_rx: Option<&mut watch::Receiver<bool>>,
) -> Result<ManagedTorrentHandle, TriangleError> {
    const MAX_ATTEMPTS: usize = 3;
    const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(8);
    let mut last_err = TriangleError::Timeout;

    for attempt in 1..=MAX_ATTEMPTS {
        if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            return Err(TriangleError::NotFound {
                infohash: key.to_owned(),
            });
        }

        if attempt > 1 {
            let delay = Duration::from_millis(250 * attempt as u64);
            let sleep = tokio::time::sleep(delay);
            match cancel_rx.as_mut() {
                Some(rx) => {
                    tokio::select! {
                        biased;
                        _ = wait_cancelled(rx) => {
                            return Err(TriangleError::NotFound {
                                infohash: key.to_owned(),
                            });
                        }
                        _ = sleep => {}
                    }
                }
                None => sleep.await,
            }
        }

        if let Ok(mut caches) = ram_caches.write()
            && let Some(stale) = caches.remove(key)
        {
            stale.clear();
        }

        let add_torrent = match cached_torrent_bytes {
            Some(bytes) => AddTorrent::from_bytes(bytes.clone()),
            None => AddTorrent::from_url(format!("magnet:?xt=urn:btih:{key}")),
        };
        let storage_factory =
            RamRingStorageFactory::new(max_ram_buffer_bytes, Arc::clone(ram_caches)).boxed();
        let add_fut = session.add_torrent(
            add_torrent,
            Some(AddTorrentOptions {
                paused: false,
                overwrite: true,
                disable_trackers: true,
                initial_peers: (!peer_addrs.is_empty()).then(|| peer_addrs.to_vec()),
                storage_factory: Some(storage_factory),
                ..Default::default()
            }),
        );

        let add_outcome = match cancel_rx.as_mut() {
            Some(rx) => {
                tokio::select! {
                    biased;
                    _ = wait_cancelled(rx) => {
                        let _ = delete_torrent_best_effort(session, key, None).await;
                        return Err(TriangleError::NotFound { infohash: key.to_owned() });
                    }
                    res = tokio::time::timeout(ATTEMPT_TIMEOUT, add_fut) => res,
                }
            }
            None => tokio::time::timeout(ATTEMPT_TIMEOUT, add_fut).await,
        };

        let mut obtained_handle: Option<ManagedTorrentHandle> = None;
        let attempt_res: Result<ManagedTorrentHandle, TriangleError> = match add_outcome {
            Err(_) => Err(TriangleError::Timeout),
            Ok(Err(err)) => Err(TriangleError::Swarm {
                reason: format!("failed to add stream torrent {key}: {err}"),
            }),
            Ok(Ok(add_resp)) => match add_resp.into_handle() {
                None => Err(TriangleError::Swarm {
                    reason: "missing torrent handle for stream".to_owned(),
                }),
                Some(handle) => {
                    obtained_handle = Some(Arc::clone(&handle));
                    let init_fut = handle.wait_until_initialized();
                    let init_outcome = match cancel_rx.as_mut() {
                        Some(rx) => {
                            tokio::select! {
                                biased;
                                _ = wait_cancelled(rx) => {
                                    let _ = delete_torrent_best_effort(session, key, Some(&handle)).await;
                                    return Err(TriangleError::NotFound { infohash: key.to_owned() });
                                }
                                res = tokio::time::timeout(ATTEMPT_TIMEOUT, init_fut) => res,
                            }
                        }
                        None => tokio::time::timeout(ATTEMPT_TIMEOUT, init_fut).await,
                    };

                    match init_outcome {
                        Err(_) => Err(TriangleError::Timeout),
                        Ok(Err(err)) => Err(TriangleError::Swarm {
                            reason: format!("stream torrent initialization failed: {err}"),
                        }),
                        Ok(Ok(())) => Ok(handle),
                    }
                }
            },
        };

        match attempt_res {
            Ok(handle) => {
                if attempt > 1 {
                    info!(
                        infohash = %key,
                        attempt,
                        peers = ?peer_addrs,
                        "stream BEP-9 metadata/peer exchange recovered on retry"
                    );
                }
                return Ok(handle);
            }
            Err(err) => {
                warn!(
                    infohash = %key,
                    attempt,
                    max_attempts = MAX_ATTEMPTS,
                    peers = ?peer_addrs,
                    error = %err,
                    "stream metadata/peer exchange attempt failed"
                );
                let _ = delete_torrent_best_effort(session, key, obtained_handle.as_ref()).await;
                if let Ok(mut caches) = ram_caches.write()
                    && let Some(stale) = caches.remove(key)
                {
                    stale.clear();
                }
                last_err = err;
            }
        }
    }

    Err(last_err)
}

fn hex_id20(id: &Id20) -> String {
    id.as_string()
}

/// Opens a source file for reading, duplicating `/proc/self/fd/<fd>` directly on Unix/Android
/// so SAF `ParcelFileDescriptor`s work without re-opening via FUSE/SELinux path traversal.
pub(crate) fn open_source_file(path: &Path) -> std::io::Result<File> {
    #[cfg(unix)]
    if let Some(s) = path.to_str()
        && let Some(fd_str) = s.strip_prefix("/proc/self/fd/")
        && let Ok(fd) = fd_str.parse::<std::os::unix::io::RawFd>()
    {
        use std::os::unix::io::BorrowedFd;
        // SAFETY: The caller (`TriangleService` on Android) keeps the `ParcelFileDescriptor`
        // open for the lifetime of the shared media entry.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
        let owned = borrowed.try_clone_to_owned()?;
        return Ok(File::from(owned));
    }
    File::open(path)
}

/// Builds a single-file BitTorrent v1 metainfo directly from `File::open(path)` without
/// `canonicalize()`, allowing Android SAF `/proc/self/fd/<fd>` paths to be hashed zero-copy.
async fn create_single_file_torrent_bytes(
    path: &Path,
    name: &str,
    spawner: &BlockingSpawner,
) -> anyhow::Result<(String, Bytes, u64)> {
    const PIECE_LENGTH: u32 = 2 * 1024 * 1024;
    const READ_SIZE: usize = 8192;

    #[cfg_attr(unix, allow(unused_mut))]
    let mut file = open_source_file(path)
        .with_context(|| format!("error opening source file {path:?}"))?;
    let mut read_buf = vec![0u8; READ_SIZE];
    let mut total_length: u64 = 0;
    let mut remaining_piece_length = PIECE_LENGTH;
    let mut piece_checksum = TorrentSha1::new();
    let mut piece_hashes = Vec::<u8>::new();

    let _permit = spawner.semaphore().acquire_owned().await?;

    loop {
        let max_bytes = (remaining_piece_length as usize).min(READ_SIZE);
        let size = spawner
            .block_in_place(|| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::FileExt;
                    file.read_at(&mut read_buf[..max_bytes], total_length)
                }
                #[cfg(not(unix))]
                {
                    file.read(&mut read_buf[..max_bytes])
                }
            })
            .with_context(|| format!("error reading source file {path:?}"))?;
        if size == 0 {
            break;
        }
        total_length += size as u64;
        piece_checksum.update(&read_buf[..size]);
        remaining_piece_length -= size as u32;
        if remaining_piece_length == 0 {
            remaining_piece_length = PIECE_LENGTH;
            piece_hashes.extend_from_slice(&piece_checksum.finish());
            piece_checksum = TorrentSha1::new();
        }
    }

    if remaining_piece_length > 0 && (total_length > 0 || piece_hashes.is_empty()) {
        piece_hashes.extend_from_slice(&piece_checksum.finish());
    }

    let info = TorrentMetaV1Info::<ByteBufOwned> {
        name: Some(name.as_bytes().into()),
        pieces: piece_hashes.into(),
        piece_length: PIECE_LENGTH,
        length: Some(total_length),
        md5sum: None,
        files: None,
        attr: None,
        sha1: None,
        symlink_path: None,
        private: false,
    };

    let mut info_raw = Vec::new();
    bencode_serialize_to_writer(&info, &mut info_raw)?;
    let info_raw_bytes: Bytes = info_raw.into();
    let info_hash = Id20::new({
        let mut h = TorrentSha1::new();
        h.update(&info_raw_bytes);
        h.finish()
    });

    let meta = TorrentMetaV1Owned {
        announce: None,
        announce_list: vec![vec![]],
        info: WithRawBytes {
            data: info,
            raw_bytes: ByteBufOwned(info_raw_bytes),
        },
        comment: None,
        created_by: None,
        encoding: Some(b"utf-8"[..].into()),
        publisher: None,
        publisher_url: None,
        creation_date: None,
        info_hash,
    };

    let mut out = Vec::new();
    bencode_serialize_to_writer(&meta, &mut out).context("error serializing torrent")?;
    Ok((hex_id20(&info_hash), out.into(), total_length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_ring_cache_evicts_unpinned_pieces_and_preserves_headers_footers() {
        // 10 pieces * 1024 bytes = 10 KiB torrent, 4 KiB RAM cap (4 pieces max).
        let lengths = Lengths::new(10 * 1024, 1024).expect("valid lengths");
        let cache = RamRingCache::new(4 * 1024, lengths, 10 * 1024);

        // Piece 0 (header) and piece 9 (footer) must be pinned.
        assert!(cache.is_piece_pinned(0));
        assert!(cache.is_piece_pinned(9));

        cache.write_at_abs(0, &[0xAA; 1024]).expect("write piece 0");
        cache
            .write_at_abs(9 * 1024, &[0xFF; 1024])
            .expect("write piece 9");

        // Write pieces 2, 3, 4, 5 while active read cursor is at piece 4.
        cache.set_active_read_offset(4 * 1024, 0);
        for p in [2u64, 3, 4, 5] {
            cache
                .write_at_abs(p * 1024, &[p as u8; 1024])
                .expect("write middle piece");
        }

        assert!(cache.resident_bytes() <= 4 * 1024);
        assert!(cache.contains_piece(0), "header piece must stay pinned");
        assert!(cache.contains_piece(9), "footer piece must stay pinned");
    }

    #[test]
    fn ram_ring_cache_never_evicts_inflight_pieces_ahead_of_verified_ones() {
        let lengths = Lengths::new(10 * 1024, 1024).expect("valid lengths");
        let cache = RamRingCache::new(4 * 1024, lengths, 10 * 1024);

        cache.set_active_read_offset(0, 0);
        // Pieces 0, 1, 2 are downloaded and verified; piece 9 is still in-flight (partially written).
        for p in [0u64, 1, 2] {
            cache.write_at_abs(p * 1024, &[0x11; 1024]).expect("write");
            cache.mark_piece_verified(p as u32);
        }
        cache.write_at_abs(9 * 1024, &[0x22; 512]).expect("partial write piece 9");

        // Writing piece 8 while piece 9 is farthest ahead & in-flight must evict verified piece 2, NOT in-flight piece 9.
        cache.write_at_abs(8 * 1024, &[0x33; 512]).expect("partial write piece 8");
        assert!(cache.contains_piece(9), "in-flight piece 9 must not be evicted before verified piece 2");
        assert!(cache.contains_piece(8), "incoming piece 8 must remain resident");
        assert!(!cache.contains_piece(2), "verified unpinned piece 2 should be evicted first");
    }
}
