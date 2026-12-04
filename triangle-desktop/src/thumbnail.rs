use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::mpv_ffi::MpvLibrary;
use crate::theme;

pub const THUMB_W: usize = 360;
pub const THUMB_H: usize = 202;
const THUMB_JPEG_QUALITY: u8 = 80;
const THUMB_WORKER_COUNT: usize = 4;

struct ThumbJob {
    infohash: String,
    local_path: Option<String>,
    remote_raw_url: Option<String>,
}

enum ThumbResult {
    Ready {
        infohash: String,
        image: egui::ColorImage,
    },
    Failed {
        infohash: String,
    },
}

/// Standalone two-tier (RAM `TextureHandle` + `<exe_dir>/thumbnails/<infohash>.jpg`) thumbnail loader.
pub struct ThumbnailManager {
    memory_cache: HashMap<String, egui::TextureHandle>,
    in_flight: HashSet<String>,
    job_tx: mpsc::Sender<ThumbJob>,
    result_rx: mpsc::Receiver<ThumbResult>,
    ctx: egui::Context,
}

impl ThumbnailManager {
    pub fn new(exe_dir: &Path, ctx: egui::Context) -> Self {
        let disk_dir = exe_dir.join("thumbnails");
        if let Err(err) = std::fs::create_dir_all(&disk_dir) {
            tracing::warn!(subsystem = "thumb", ?disk_dir, %err, "failed to create thumbnails dir");
        }

        let mpv_lib = match MpvLibrary::load_from_dir(exe_dir) {
            Ok(lib) => Some(lib),
            Err(err) => {
                tracing::warn!(subsystem = "thumb", %err, "ThumbnailManager failed to load libmpv");
                None
            }
        };

        let (job_tx, job_rx) = mpsc::channel::<ThumbJob>();
        let (result_tx, result_rx) = mpsc::channel::<ThumbResult>();
        let shared_rx = Arc::new(Mutex::new(job_rx));

        for worker_idx in 0..THUMB_WORKER_COUNT {
            let rx = Arc::clone(&shared_rx);
            let tx = result_tx.clone();
            let dir = disk_dir.clone();
            let lib = mpv_lib.clone();
            let worker_ctx = ctx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("triangle-thumb-{worker_idx}"))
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
                        let res = process_thumb_job(&job, &dir, lib.as_deref());
                        let msg = match res {
                            Some(image) => ThumbResult::Ready {
                                infohash: job.infohash,
                                image,
                            },
                            None => ThumbResult::Failed {
                                infohash: job.infohash,
                            },
                        };
                        let _ = tx.send(msg);
                        worker_ctx.request_repaint();
                    }
                });
        }

        Self {
            memory_cache: HashMap::new(),
            in_flight: HashSet::new(),
            job_tx,
            result_rx,
            ctx,
        }
    }

    /// Drains completed background thumbnail loads and uploads ready images to GPU textures.
    pub fn poll(&mut self) {
        while let Ok(res) = self.result_rx.try_recv() {
            match res {
                ThumbResult::Ready { infohash, image } => {
                    self.in_flight.remove(&infohash);
                    let tex = self.ctx.load_texture(
                        format!("thumb:{infohash}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.memory_cache.insert(infohash, tex);
                }
                ThumbResult::Failed { infohash } => {
                    // Never cache failures so Refresh or re-entering view can retry cleanly.
                    self.in_flight.remove(&infohash);
                }
            }
        }
    }

    /// Returns a cached texture handle without triggering new background work.
    pub fn get_texture(&self, infohash: &str) -> Option<&egui::TextureHandle> {
        let key = infohash.trim().to_ascii_lowercase();
        self.memory_cache.get(&key)
    }

    /// Returns a cached `TextureId` in `0 ms`, or queues a background disk/first-frame load once.
    pub fn get_or_request(
        &mut self,
        infohash: &str,
        local_path: Option<&str>,
        remote_raw_url: Option<&str>,
    ) -> Option<egui::TextureId> {
        let key = infohash.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        if let Some(tex) = self.memory_cache.get(&key) {
            return Some(tex.id());
        }
        if !self.in_flight.contains(&key) && (local_path.is_some() || remote_raw_url.is_some()) {
            self.in_flight.insert(key.clone());
            let _ = self.job_tx.send(ThumbJob {
                infohash: key,
                local_path: local_path.map(str::to_owned),
                remote_raw_url: remote_raw_url.map(str::to_owned),
            });
        }
        None
    }

    /// Clears in-flight tracking on manual Refresh while preserving valid RAM and disk caches.
    pub fn clear_failed_and_stale(&mut self) {
        self.in_flight.clear();
    }
}

fn process_thumb_job(
    job: &ThumbJob,
    disk_dir: &Path,
    mpv_lib: Option<&MpvLibrary>,
) -> Option<egui::ColorImage> {
    let jpg_path = disk_path_for(disk_dir, &job.infohash);

    // Tier 2: Check persistent JPEG disk cache first (<5ms decode, zero video/network I/O).
    if let Ok(bytes) = std::fs::read(&jpg_path)
        && let Some(image) = decode_jpeg_to_color_image(&bytes)
    {
        return Some(image);
    }

    let source = job
        .local_path
        .as_deref()
        .or(job.remote_raw_url.as_deref())?;
    let lib = mpv_lib?;
    let rgba = lib.extract_sw_first_frame(source, THUMB_W, THUMB_H)?;
    if rgba.len() != THUMB_W * THUMB_H * 4 {
        return None;
    }

    if let Some(jpeg) = encode_rgba_to_jpeg(&rgba, THUMB_W as u32, THUMB_H as u32) {
        let tmp_path = jpg_path.with_extension("jpg.tmp");
        if std::fs::write(&tmp_path, &jpeg).is_ok() {
            let _ = std::fs::rename(&tmp_path, &jpg_path);
        }
    }

    Some(egui::ColorImage::from_rgba_unmultiplied(
        [THUMB_W, THUMB_H],
        &rgba,
    ))
}

fn disk_path_for(disk_dir: &Path, infohash: &str) -> PathBuf {
    let safe_name: String = infohash
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    disk_dir.join(format!("{safe_name}.jpg"))
}

fn decode_jpeg_to_color_image(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        rgba.as_raw(),
    ))
}

fn encode_rgba_to_jpeg(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, THUMB_JPEG_QUALITY);
    encoder
        .encode(rgb.as_raw(), width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

/// Renders a rounded `16:9` thumbnail card with `#161616` play-triangle placeholder and
/// viewport-gated async loading (`aspect-fill` center-crop, no stretching).
pub fn draw_video_thumbnail(
    ui: &mut egui::Ui,
    manager: &mut ThumbnailManager,
    infohash: &str,
    local_path: Option<&str>,
    remote_raw_url: Option<&str>,
    rect: egui::Rect,
) {
    let p = ui.painter();
    p.rect_filled(
        rect,
        egui::CornerRadius::same(14),
        egui::Color32::from_rgb(0x16, 0x16, 0x16),
    );
    theme::draw_play_icon(p, rect.center(), 24.0, egui::Color32::from_rgb(0x6E, 0x6E, 0x6E));

    if !ui.is_rect_visible(rect) {
        return;
    }

    if let Some(tex_id) = manager.get_or_request(infohash, local_path, remote_raw_url) {
        let tex_size = manager
            .get_texture(infohash)
            .map_or([THUMB_W, THUMB_H], egui::TextureHandle::size);
        egui::Image::new((tex_id, rect.size()))
            .uv(aspect_fill_uv(tex_size, rect.size()))
            .corner_radius(14.0)
            .paint_at(ui, rect);
    }
}

fn aspect_fill_uv(tex_size: [usize; 2], target_size: egui::Vec2) -> egui::Rect {
    let tw = tex_size[0].max(1) as f32;
    let th = tex_size[1].max(1) as f32;
    let tex_aspect = tw / th;
    let dst_aspect = (target_size.x / target_size.y.max(1.0)).max(0.01);
    if (tex_aspect - dst_aspect).abs() < 0.001 {
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
    } else if tex_aspect > dst_aspect {
        let crop_w = dst_aspect / tex_aspect;
        let x0 = (1.0 - crop_w) * 0.5;
        egui::Rect::from_min_max(egui::pos2(x0, 0.0), egui::pos2(x0 + crop_w, 1.0))
    } else {
        let crop_h = tex_aspect / dst_aspect;
        let y0 = (1.0 - crop_h) * 0.5;
        egui::Rect::from_min_max(egui::pos2(0.0, y0), egui::pos2(1.0, y0 + crop_h))
    }
}
