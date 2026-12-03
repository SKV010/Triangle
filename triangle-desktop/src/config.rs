use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use triangle_core::{MediaType, TriangleError};

pub const DEFAULT_DEVICE_NAME: &str = "Triangle Desktop";
pub const DEFAULT_RAM_BUFFER_MB: u64 = 64;
pub const MIN_RAM_BUFFER_MB: u64 = 8;
pub const DEFAULT_RESOLUTION: &str = "original";

pub const VALID_RESOLUTION_KEYS: &[&str] = &[
    "original", "360p", "480p", "720p", "1080p", "1440p", "4k", "4k30", "4k60",
];

/// Normalizes a resolution preset key to a supported canonical value (`"original"` if unknown).
pub fn normalize_resolution_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if VALID_RESOLUTION_KEYS.contains(&lower.as_str()) {
        lower
    } else {
        DEFAULT_RESOLUTION.to_owned()
    }
}

/// Portable configuration stored in `config.json` next to `triangle-desktop.exe`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PortableConfig {
    pub device_name: String,
    pub sharing_enabled: bool,
    pub max_ram_buffer_mb: u64,
    pub shared_file_paths: Vec<String>,
    pub default_resolution: String,
}

impl Default for PortableConfig {
    fn default() -> Self {
        Self {
            device_name: DEFAULT_DEVICE_NAME.to_owned(),
            sharing_enabled: true,
            max_ram_buffer_mb: DEFAULT_RAM_BUFFER_MB,
            shared_file_paths: Vec::new(),
            default_resolution: DEFAULT_RESOLUTION.to_owned(),
        }
    }
}

impl PortableConfig {
    /// Enforces sane defaults and bounds (`max_ram_buffer_mb >= 8`, non-empty device name, deduplicated paths).
    pub fn normalized(mut self) -> Self {
        let trimmed = self.device_name.trim().to_owned();
        self.device_name = if trimmed.is_empty() {
            DEFAULT_DEVICE_NAME.to_owned()
        } else {
            trimmed
        };
        self.max_ram_buffer_mb = self.max_ram_buffer_mb.max(MIN_RAM_BUFFER_MB);

        let mut seen = HashSet::new();
        self.shared_file_paths.retain(|p| {
            let trimmed_path = p.trim();
            !trimmed_path.is_empty()
                && triangle_core::is_supported_video_path(Path::new(trimmed_path))
                && seen.insert(trimmed_path.to_owned())
        });
        self.default_resolution = normalize_resolution_key(&self.default_resolution);
        self
    }

    pub fn max_ram_buffer_bytes(&self) -> u64 {
        self.max_ram_buffer_mb.max(MIN_RAM_BUFFER_MB) * 1024 * 1024
    }

    /// Directory containing the running executable (never AppData or Registry).
    pub fn exe_dir() -> Result<PathBuf, TriangleError> {
        let exe = std::env::current_exe().map_err(|e| TriangleError::Io {
            reason: format!("failed to locate current_exe: {e}"),
        })?;
        exe.parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| TriangleError::InvalidConfig {
                reason: "could not determine executable parent directory".to_owned(),
            })
    }

    /// Path to `config.json` strictly adjacent to `triangle-desktop.exe`.
    pub fn default_path() -> Result<PathBuf, TriangleError> {
        Ok(Self::exe_dir()?.join("config.json"))
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(cfg) => cfg.normalized(),
                Err(err) => {
                    tracing::warn!(
                        ?path,
                        %err,
                        "invalid config.json, falling back to default portable config"
                    );
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), TriangleError> {
        let normalized = self.clone().normalized();
        let json = serde_json::to_string_pretty(&normalized).map_err(|e| {
            TriangleError::InvalidConfig {
                reason: format!("failed to serialize config.json: {e}"),
            }
        })?;

        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json.as_bytes()).map_err(|e| TriangleError::Io {
            reason: format!("failed writing {}: {e}", tmp_path.display()),
        })?;

        if let Err(rename_err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            fs::write(path, json.as_bytes()).map_err(|e| {
                tracing::warn!(%rename_err, "atomic rename failed, fallback write also failed");
                TriangleError::Io {
                    reason: format!("failed writing {}: {e}", path.display()),
                }
            })?;
        }

        tracing::info!(
            subsystem = "system",
            path = %path.display(),
            device_name = %normalized.device_name,
            sharing_enabled = normalized.sharing_enabled,
            max_ram_mb = normalized.max_ram_buffer_mb,
            default_resolution = %normalized.default_resolution,
            shared_files = normalized.shared_file_paths.len(),
            "saved portable config.json"
        );

        Ok(())
    }
}

/// Infers video `MediaType` and MIME type from a file extension for UI file-picker imports.
pub fn infer_media_type_and_mime(path: &Path) -> (MediaType, String) {
    (
        MediaType::Video,
        triangle_core::infer_video_mime_type(path).to_owned(),
    )
}

/// Formats byte counts cleanly for catalog rows and RAM buffer telemetry.
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_normalizes_ram_floor_and_roundtrips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg_path = dir.path().join("config.json");

        let cfg = PortableConfig {
            device_name: "   ".to_owned(),
            sharing_enabled: false,
            max_ram_buffer_mb: 2,
            shared_file_paths: vec![
                "E:\\media\\a.mp4".to_owned(),
                "E:\\media\\a.mp4".to_owned(),
                "E:\\media\\legacy.flv".to_owned(),
                "E:\\media\\disc.m2ts".to_owned(),
                "".to_owned(),
            ],
            default_resolution: "1080P".to_owned(),
        };

        cfg.save_to(&cfg_path).expect("save config");
        let loaded = PortableConfig::load_from(&cfg_path);

        assert_eq!(loaded.device_name, DEFAULT_DEVICE_NAME);
        assert!(!loaded.sharing_enabled);
        assert_eq!(loaded.max_ram_buffer_mb, MIN_RAM_BUFFER_MB);
        assert_eq!(loaded.max_ram_buffer_bytes(), 8 * 1024 * 1024);
        assert_eq!(loaded.shared_file_paths, vec!["E:\\media\\a.mp4"]);
        assert_eq!(loaded.default_resolution, "1080p");

        let fallback = PortableConfig {
            default_resolution: "invalid_8k".to_owned(),
            ..PortableConfig::default()
        }
        .normalized();
        assert_eq!(fallback.default_resolution, DEFAULT_RESOLUTION);
    }

    #[test]
    fn infers_video_mime_types() {
        assert_eq!(
            infer_media_type_and_mime(Path::new("clip.MKV")),
            (MediaType::Video, "video/x-matroska".to_owned())
        );
        assert_eq!(
            infer_media_type_and_mime(Path::new("stream.TS")),
            (MediaType::Video, "video/mp2t".to_owned())
        );
        assert_eq!(
            infer_media_type_and_mime(Path::new("clip.flv")),
            (MediaType::Video, "application/octet-stream".to_owned())
        );
        assert_eq!(
            infer_media_type_and_mime(Path::new("clip.avi")),
            (MediaType::Video, "application/octet-stream".to_owned())
        );
        assert_eq!(
            infer_media_type_and_mime(Path::new("archive.rmvb")),
            (MediaType::Video, "application/octet-stream".to_owned())
        );
        assert_eq!(
            infer_media_type_and_mime(Path::new("disc.ISO")),
            (MediaType::Video, "application/octet-stream".to_owned())
        );
        assert_eq!(
            infer_media_type_and_mime(Path::new("movie.mp4")),
            (MediaType::Video, "video/mp4".to_owned())
        );
    }
}
