use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use triangle_core::{TriangleError, is_supported_video_path};

use crate::config::PortableConfig;

pub const LIBRARY_VERSION: u32 = 1;

/// Registered media folder in the portable `library.json` database.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryFolder {
    pub path: PathBuf,
    pub enabled: bool,
    pub recursive: bool,
}

/// Cached metadata and opt-out state for a single video file inside a library folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssetRecord {
    pub infohash: Option<String>,
    pub file_size: u64,
    pub modified_unix: u64,
    pub title: String,
    pub duration_secs: Option<u64>,
    pub excluded: bool,
    pub tags: Vec<String>,
}

/// Portable folder-level Asset Library stored in `library.json` next to `triangle-desktop.exe`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AssetLibrary {
    pub version: u32,
    pub folders: Vec<LibraryFolder>,
    pub assets: HashMap<PathBuf, AssetRecord>,
}

impl Default for AssetLibrary {
    fn default() -> Self {
        Self {
            version: LIBRARY_VERSION,
            folders: Vec::new(),
            assets: HashMap::new(),
        }
    }
}

impl AssetLibrary {
    /// Path to `library.json` strictly adjacent to `triangle-desktop.exe`.
    pub fn default_path() -> Result<PathBuf, TriangleError> {
        Ok(PortableConfig::exe_dir()?.join("library.json"))
    }

    /// Loads `library.json`, falling back to an empty library if missing or malformed.
    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(mut lib) => {
                    if lib.version == 0 {
                        lib.version = LIBRARY_VERSION;
                    }
                    lib
                }
                Err(err) => {
                    tracing::warn!(
                        ?path,
                        %err,
                        "invalid library.json, falling back to empty asset library"
                    );
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    /// Atomically writes `library.json` via `library.json.tmp` -> `rename`.
    pub fn save_to(&self, path: &Path) -> Result<(), TriangleError> {
        let json = serde_json::to_string_pretty(self).map_err(|e| TriangleError::InvalidConfig {
            reason: format!("failed to serialize library.json: {e}"),
        })?;

        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json.as_bytes()).map_err(|e| TriangleError::Io {
            reason: format!("failed writing {}: {e}", tmp_path.display()),
        })?;

        if let Err(rename_err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(TriangleError::Io {
                reason: format!("failed renaming {} to {}: {rename_err}", tmp_path.display(), path.display()),
            });
        }
        Ok(())
    }

    /// Adds a folder if not already registered. Returns `true` if inserted.
    pub fn add_folder(&mut self, path: PathBuf) -> bool {
        if self.folders.iter().any(|f| paths_equal(&f.path, &path)) {
            return false;
        }
        self.folders.push(LibraryFolder {
            path,
            enabled: true,
            recursive: true,
        });
        true
    }

    /// Sets `enabled` for the matching folder. Returns `true` if changed.
    pub fn set_folder_enabled(&mut self, path: &Path, enabled: bool) -> bool {
        if let Some(folder) = self.folders.iter_mut().find(|f| paths_equal(&f.path, path))
            && folder.enabled != enabled
        {
            folder.enabled = enabled;
            return true;
        }
        false
    }

    /// Sets `recursive` for the matching folder. Returns `true` if changed.
    pub fn set_folder_recursive(&mut self, path: &Path, recursive: bool) -> bool {
        if let Some(folder) = self.folders.iter_mut().find(|f| paths_equal(&f.path, path))
            && folder.recursive != recursive
        {
            folder.recursive = recursive;
            return true;
        }
        false
    }

    /// Removes a folder and prunes any orphaned asset records, returning removed asset paths.
    pub fn remove_folder(&mut self, path: &Path) -> Vec<PathBuf> {
        let before = self.folders.len();
        self.folders.retain(|f| !paths_equal(&f.path, path));
        if self.folders.len() == before {
            return Vec::new();
        }
        let folders = &self.folders;
        let mut removed = Vec::new();
        self.assets.retain(|asset_path, _| {
            let keep = folders
                .iter()
                .any(|folder| path_belongs_to_folder(asset_path, folder));
            if !keep {
                removed.push(asset_path.clone());
            }
            keep
        });
        removed
    }

    /// Scans enabled folders for supported videos, reuses unchanged fingerprints, and prunes missing files.
    pub fn scan_and_prune(&mut self) {
        let folders = self.folders.clone();

        // Prune records whose files no longer exist on disk, are no longer supported video
        // containers, or no longer belong to any folder.
        self.assets.retain(|asset_path, _| {
            asset_path.is_file()
                && is_supported_video_path(asset_path)
                && folders
                    .iter()
                    .any(|folder| path_belongs_to_folder(asset_path, folder))
        });

        for folder in &folders {
            if !folder.enabled || !folder.path.is_dir() {
                continue;
            }
            let discovered = collect_folder_videos(&folder.path, folder.recursive);
            for (file_path, file_size, modified_unix) in discovered {
                if let Some(existing) = self.assets.get(&file_path)
                    && existing.file_size == file_size
                    && existing.modified_unix == modified_unix
                {
                    continue;
                }

                let title = file_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| file_path.file_name().and_then(|s| s.to_str()))
                    .unwrap_or("video")
                    .to_owned();
                let mut tags = Vec::new();
                if let Some(parent_name) = file_path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                {
                    tags.push(parent_name.to_owned());
                }

                self.assets.insert(
                    file_path,
                    AssetRecord {
                        infohash: None,
                        file_size,
                        modified_unix,
                        title,
                        duration_secs: None,
                        excluded: false,
                        tags,
                    },
                );
            }
        }
    }

    /// Returns all non-excluded asset paths belonging to currently enabled folders.
    pub fn active_asset_paths(&self) -> HashSet<PathBuf> {
        self.assets
            .iter()
            .filter(|(asset_path, record)| {
                !record.excluded
                    && self
                        .folders
                        .iter()
                        .any(|folder| folder.enabled && path_belongs_to_folder(asset_path, folder))
            })
            .map(|(asset_path, _)| asset_path.clone())
            .collect()
    }

    /// Marks an asset as opted-out (`excluded = true`) if it is tracked in the library.
    pub fn mark_excluded(&mut self, path: &Path) -> bool {
        if let Some((_, record)) = self.assets.iter_mut().find(|(p, _)| paths_equal(p, path)) {
            record.excluded = true;
            return true;
        }
        false
    }

    /// Counts opted-out (`excluded = true`) assets inside the given folder.
    pub fn excluded_count_for_folder(&self, folder: &LibraryFolder) -> usize {
        self.assets
            .iter()
            .filter(|(asset_path, record)| {
                record.excluded && path_belongs_to_folder(asset_path, folder)
            })
            .count()
    }

    /// Resets `excluded = false` for all assets inside the given folder.
    pub fn restore_hidden_for_folder(&mut self, folder_path: &Path) -> usize {
        let Some(folder) = self
            .folders
            .iter()
            .find(|f| paths_equal(&f.path, folder_path))
            .cloned()
        else {
            return 0;
        };
        let mut restored = 0usize;
        for (asset_path, record) in &mut self.assets {
            if record.excluded && path_belongs_to_folder(asset_path, &folder) {
                record.excluded = false;
                restored += 1;
            }
        }
        restored
    }

    /// Updates cached `infohash` for a tracked asset.
    pub fn set_infohash(&mut self, path: &Path, infohash: String) {
        if let Some((_, record)) = self.assets.iter_mut().find(|(p, _)| paths_equal(p, path)) {
            record.infohash = Some(infohash);
        }
    }

    /// Updates cached `duration_secs` for any asset matching `infohash`.
    pub fn set_duration_by_infohash(&mut self, infohash: &str, duration_secs: u64) -> bool {
        let mut updated = false;
        for record in self.assets.values_mut() {
            if record.infohash.as_deref() == Some(infohash)
                && record.duration_secs != Some(duration_secs)
            {
                record.duration_secs = Some(duration_secs);
                updated = true;
            }
        }
        updated
    }
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

fn path_belongs_to_folder(asset_path: &Path, folder: &LibraryFolder) -> bool {
    if folder.recursive {
        asset_path.starts_with(&folder.path)
    } else {
        asset_path
            .parent()
            .is_some_and(|parent| paths_equal(parent, &folder.path))
    }
}

fn is_hidden_entry(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

fn collect_folder_videos(root: &Path, recursive: bool) -> Vec<(PathBuf, u64, u64)> {
    let mut results = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(root.to_path_buf());

    while let Some(dir) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            if is_hidden_entry(&child) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if recursive {
                    queue.push_back(child);
                }
            } else if ft.is_file() && is_supported_video_path(&child) {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let file_size = meta.len();
                let modified_unix = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                results.push((child, file_size, modified_unix));
            }
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_atomic_save_load_and_fingerprint_reuse() {
        let dir = tempfile::tempdir().expect("tempdir");
        let media_dir = dir.path().join("Movies");
        let sub_dir = media_dir.join("SciFi");
        fs::create_dir_all(&sub_dir).unwrap();

        let vid1 = media_dir.join("alpha.mp4");
        let vid2 = sub_dir.join("beta.mkv");
        let img = media_dir.join("poster.png");
        fs::write(&vid1, b"video-one").unwrap();
        fs::write(&vid2, b"video-two").unwrap();
        fs::write(&img, b"image-ignored").unwrap();

        let mut lib = AssetLibrary::default();
        assert!(lib.add_folder(media_dir.clone()));
        assert!(!lib.add_folder(media_dir.clone()));

        lib.scan_and_prune();
        assert_eq!(lib.assets.len(), 2);
        assert!(!lib.assets.contains_key(&img));
        assert_eq!(lib.assets[&vid1].title, "alpha");
        assert_eq!(lib.assets[&vid1].tags, vec!["Movies"]);
        assert_eq!(lib.assets[&vid2].tags, vec!["SciFi"]);

        // Simulate cached hash/duration/exclusion and ensure unchanged fingerprint preserves them.
        lib.set_infohash(&vid1, "hash1".to_owned());
        assert!(lib.set_duration_by_infohash("hash1", 125));
        assert!(lib.mark_excluded(&vid2));

        let db_path = dir.path().join("library.json");
        lib.save_to(&db_path).unwrap();
        assert!(!db_path.with_extension("json.tmp").exists());

        let mut reloaded = AssetLibrary::load_from(&db_path);
        reloaded.scan_and_prune();
        assert_eq!(reloaded.assets[&vid1].infohash.as_deref(), Some("hash1"));
        assert_eq!(reloaded.assets[&vid1].duration_secs, Some(125));
        assert!(reloaded.assets[&vid2].excluded);
        assert_eq!(
            reloaded.excluded_count_for_folder(&reloaded.folders[0]),
            1
        );

        let active = reloaded.active_asset_paths();
        assert!(active.contains(&vid1));
        assert!(!active.contains(&vid2));

        // Persist a dead-format record (e.g. legacy .rmvb) and verify scan_and_prune drops it.
        let dead_vid = media_dir.join("legacy.rmvb");
        fs::write(&dead_vid, b"legacy-rmvb").unwrap();
        reloaded.assets.insert(
            dead_vid.clone(),
            AssetRecord {
                infohash: Some("deadhash".to_owned()),
                file_size: 11,
                modified_unix: 1,
                title: "legacy".to_owned(),
                duration_secs: None,
                excluded: false,
                tags: vec!["Movies".to_owned()],
            },
        );
        reloaded.scan_and_prune();
        assert!(!reloaded.assets.contains_key(&dead_vid));

        // Restore hidden & delete vid1 on disk -> scan prunes vid1 cleanly.
        assert_eq!(reloaded.restore_hidden_for_folder(&media_dir), 1);
        fs::remove_file(&vid1).unwrap();
        reloaded.scan_and_prune();
        assert!(!reloaded.assets.contains_key(&vid1));
        assert!(reloaded.assets.contains_key(&vid2));
        assert!(!reloaded.assets[&vid2].excluded);
    }
}
