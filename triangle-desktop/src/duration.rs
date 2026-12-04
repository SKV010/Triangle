use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::mpv_ffi::MpvLibrary;

const DURATION_WORKER_COUNT: usize = 4;

struct DurationJob {
    infohash: String,
    local_path: String,
}

enum DurationResult {
    Ready {
        infohash: String,
        duration_secs: u64,
    },
    Failed {
        infohash: String,
    },
}

/// Standalone, single-purpose video duration resolver with `<exe_dir>/durations.json` persistence.
pub struct DurationManager {
    cache_path: PathBuf,
    memory_cache: HashMap<String, u64>,
    in_flight: HashSet<String>,
    job_tx: mpsc::Sender<DurationJob>,
    result_rx: mpsc::Receiver<DurationResult>,
}

impl DurationManager {
    pub fn new(exe_dir: &Path, ctx: egui::Context) -> Self {
        let cache_path = exe_dir.join("durations.json");
        let memory_cache = load_durations_from_disk(&cache_path);

        let mpv_lib = match MpvLibrary::load_from_dir(exe_dir) {
            Ok(lib) => Some(lib),
            Err(err) => {
                tracing::warn!(subsystem = "duration", %err, "DurationManager failed to load libmpv");
                None
            }
        };

        let (job_tx, job_rx) = mpsc::channel::<DurationJob>();
        let (result_tx, result_rx) = mpsc::channel::<DurationResult>();
        let shared_rx = Arc::new(Mutex::new(job_rx));

        for worker_idx in 0..DURATION_WORKER_COUNT {
            let rx = Arc::clone(&shared_rx);
            let tx = result_tx.clone();
            let lib = mpv_lib.clone();
            let worker_ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("triangle-duration-{worker_idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let Ok(guard) = rx.lock() else {
                                break;
                            };
                            guard.recv()
                        };
                        let Ok(job) = job else {
                            break;
                        };
                        let secs = lib
                            .as_deref()
                            .and_then(|mpv| mpv.probe_duration_secs(&job.local_path))
                            .filter(|&s| s > 0);
                        let msg = match secs {
                            Some(duration_secs) => DurationResult::Ready {
                                infohash: job.infohash,
                                duration_secs,
                            },
                            None => DurationResult::Failed {
                                infohash: job.infohash,
                            },
                        };
                        let _ = tx.send(msg);
                        worker_ctx.request_repaint();
                    }
                });
        }

        Self {
            cache_path,
            memory_cache,
            in_flight: HashSet::new(),
            job_tx,
            result_rx,
        }
    }

    /// Drains completed background duration probes, persists valid results, and returns `(infohash, secs)`.
    pub fn poll(&mut self) -> Vec<(String, u64)> {
        let mut resolved = Vec::new();
        let mut dirty = false;
        while let Ok(res) = self.result_rx.try_recv() {
            match res {
                DurationResult::Ready {
                    infohash,
                    duration_secs,
                } => {
                    self.in_flight.remove(&infohash);
                    if duration_secs > 0 {
                        if self.memory_cache.get(&infohash) != Some(&duration_secs) {
                            self.memory_cache.insert(infohash.clone(), duration_secs);
                            dirty = true;
                        }
                        resolved.push((infohash, duration_secs));
                    }
                }
                DurationResult::Failed { infohash } => {
                    // Never cache 0 or failed probes so future syncs can retry cleanly.
                    self.in_flight.remove(&infohash);
                }
            }
        }
        if dirty {
            save_durations_to_disk(&self.cache_path, &self.memory_cache);
        }
        resolved
    }

    /// Returns a cached duration in `<1 ms` or queues a background probe for a local file.
    pub fn get_or_request(
        &mut self,
        infohash: &str,
        local_path: Option<&str>,
        catalog_duration_secs: Option<u64>,
    ) -> Option<u64> {
        let key = normalize_key(infohash);
        if key.is_empty() {
            return None;
        }
        if let Some(secs) = catalog_duration_secs.filter(|&s| s > 0) {
            if self.memory_cache.get(&key) != Some(&secs) {
                self.memory_cache.insert(key, secs);
                save_durations_to_disk(&self.cache_path, &self.memory_cache);
            }
            return Some(secs);
        }
        if let Some(&secs) = self.memory_cache.get(&key).filter(|&&s| s > 0) {
            return Some(secs);
        }
        if !self.in_flight.contains(&key)
            && let Some(path) = local_path.filter(|p| !p.trim().is_empty())
        {
            self.in_flight.insert(key.clone());
            let _ = self.job_tx.send(DurationJob {
                infohash: key,
                local_path: path.to_owned(),
            });
        }
        None
    }

    /// Returns a cached duration synchronously without queueing new work.
    pub fn get_cached(&self, infohash: &str) -> Option<u64> {
        let key = normalize_key(infohash);
        self.memory_cache.get(&key).copied().filter(|&s| s > 0)
    }

    /// Clears in-flight tracking on manual Refresh while preserving `durations.json` cache.
    pub fn clear_in_flight(&mut self) {
        self.in_flight.clear();
    }
}

fn normalize_key(infohash: &str) -> String {
    infohash.trim().to_ascii_lowercase()
}

fn load_durations_from_disk(path: &Path) -> HashMap<String, u64> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<HashMap<String, u64>>(&raw) else {
        return HashMap::new();
    };
    parsed
        .into_iter()
        .filter_map(|(k, v)| {
            let key = normalize_key(&k);
            if key.is_empty() || v == 0 {
                None
            } else {
                Some((key, v))
            }
        })
        .collect()
}

fn save_durations_to_disk(path: &Path, map: &HashMap<String, u64>) {
    let Ok(json) = serde_json::to_string_pretty(map) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json.as_bytes()).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::write(path, json.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_json_roundtrips_and_drops_zero_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("durations.json");

        let mut map = HashMap::new();
        map.insert("ABC123".to_owned(), 95);
        map.insert("zero_entry".to_owned(), 0);
        save_durations_to_disk(&path, &map);

        let loaded = load_durations_from_disk(&path);
        assert_eq!(loaded.get("abc123"), Some(&95));
        assert!(!loaded.contains_key("zero_entry"));
    }
}
