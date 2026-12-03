# Triangle Supported Media Formats

This document is derived directly from the Triangle codebase (`triangle-core`, `triangle-desktop`, `triangle-android`, and `triangle-tv`).

---

## 1. Catalog & Share Validation (`triangle-core/src/catalog.rs`)

Triangle is **video-only** for catalog sharing and LAN streaming. All nodes validate shared files and incoming catalog entries using `validate_video_share_input` and `is_valid_video_catalog_item` in `triangle-core/src/catalog.rs`.

Desktop folder scanning (`triangle-desktop/src/library.rs`) and file-picker MIME inference (`triangle-desktop/src/config.rs`) delegate directly to `triangle_core::is_supported_video_path` and `triangle_core::infer_video_mime_type`.

### Accepted Video Extensions (`SUPPORTED_VIDEO_EXTENSIONS`)

Case-insensitive (39 extensions):

```text
mp4, m4v, mkv, webm, mov, avi, wmv, asf, flv, f4v, mpg, mpeg, mpe,
mpv, m2v, ts, m2ts, mts, vob, ogv, ogg, 3gp, 3g2, rm, rmvb, divx,
xvid, wtv, mxf, nut, y4m, bik, drc, gifv, nsv, roq, svi, amv, iso
```

### Accepted MIME Types (`is_supported_video_mime`)

- Any `video/*` MIME essence
- `application/x-matroska`
- `application/vnd.rn-realmedia`
- `application/vnd.rn-realmedia-vbr`
- `application/mxf`
- `application/ogg`
- `application/mp4`
- `application/x-iso9660-image`
- `application/x-shockwave-flash`
- `application/x-mpegurl`

### Inferred HTTP MIME Types (`infer_video_mime_from_name`)

| Extensions | Inferred MIME Type |
| :--- | :--- |
| `mp4`, `m4v` | `video/mp4` |
| `mkv` | `video/x-matroska` |
| `webm` | `video/webm` |
| `mov` | `video/quicktime` |
| `avi`, `divx`, `xvid` | `video/x-msvideo` |
| `wmv` | `video/x-ms-wmv` |
| `asf`, `wtv` | `video/x-ms-asf` |
| `flv`, `f4v` | `video/x-flv` |
| `mpg`, `mpeg`, `mpe`, `mpv`, `m2v`, `vob` | `video/mpeg` |
| `ts`, `m2ts`, `mts` | `video/mp2t` |
| `ogv`, `ogg` | `video/ogg` |
| `3gp` | `video/3gpp` |
| `3g2` | `video/3gpp2` |
| `rm`, `rmvb` | `application/vnd.rn-realmedia` |
| `mxf` | `application/mxf` |
| `iso` | `application/x-iso9660-image` |
| Other accepted extensions | `application/octet-stream` |

### Explicitly Rejected Types (`BLOCKED_IMAGE_EXTENSIONS` & `is_image_mime_type`)

Image files and `image/*` MIME types are rejected from sharing and filtered out of peer catalogs:

```text
jpg, jpeg, png, gif, webp, bmp, tiff, tif, heic, heif, svg, ico, avif
```

---

## 2. Playback Support by Client

All clients stream strictly from RAM over local HTTP Range (`127.0.0.1` bridge) with zero disk caching.

| Capability | `triangle-desktop` (Windows) | `triangle-android` (Phone, `arm64-v8a`) | `triangle-tv` (Android TV) |
| :--- | :--- | :--- | :--- |
| **Playback Engine** | `libmpv-2.dll` (FFmpeg-backed, OpenGL render context, `hwdec = "auto-safe"`) | `androidx.media3:media3-exoplayer:1.6.1` + `org.jellyfin.media3:media3-ffmpeg-decoder:1.6.1+2` | `androidx.media3:media3-exoplayer:1.4.1` |
| **Renderer Config** | `libmpv` hardware-safe + FFmpeg software fallback | `DefaultRenderersFactory` with `EXTENSION_RENDERER_MODE_PREFER` + `setEnableDecoderFallback(true)` | `DefaultRenderersFactory` with `EXTENSION_RENDERER_MODE_OFF` + `setEnableDecoderFallback(true)` |
| **Data Source** | Local HTTP Range stream (`Progressive` via `libmpv`) | `DefaultHttpDataSource.Factory` + `ProgressiveMediaSource.Factory` (RAM-only) | `DefaultHttpDataSource.Factory` + `ProgressiveMediaSource.Factory` (RAM-only) |
| **Containers** | All 39 `SUPPORTED_VIDEO_EXTENSIONS` via FFmpeg/libmpv demuxers (`.mkv`, `.mp4`, `.mov`, `.avi`, `.ts`, `.m2ts`, `.webm`, `.flv`, `.wmv`, `.rmvb`, `.iso`, etc.) | Media3 built-in extractors (`.mp4`, `.m4v`, `.mkv`, `.webm`, `.mov`, `.ts`, `.m2ts`, `.mts`, `.flv`, `.ogv`/`.ogg`, `.3gp`) | Media3 built-in extractors (`.mp4`, `.m4v`, `.mkv`, `.webm`, `.mov`, `.ts`, `.m2ts`, `.mts`, `.flv`, `.ogv`/`.ogg`, `.3gp`) |
| **Video Codecs** | Hardware (`auto-safe`) + FFmpeg software: H.264/AVC, H.265/HEVC, VP8, VP9, AV1, MPEG-2, MPEG-4, VC-1, Theora, etc. | Android device `MediaCodec` (H.264/AVC, H.265/HEVC, VP8, VP9, AV1 where supported by hardware/platform) | Android TV device `MediaCodec` (H.264/AVC, H.265/HEVC, VP8, VP9, AV1 where supported by hardware/platform) |
| **Audio Codecs** | Full FFmpeg audio decoding: AAC, MP3, Opus, Vorbis, FLAC, AC-3, E-AC-3 (`DDP5.1`), DTS, TrueHD, PCM, WMA, etc. | Bundled Jellyfin FFmpeg audio decoder (`EXTENSION_RENDERER_MODE_PREFER`) + platform fallback: E-AC-3 (`DDP5.1`), AC-3, DTS, TrueHD, AAC, MP3, Opus, Vorbis, FLAC, ALAC, PCM | Platform/hardware `MediaCodec` audio decoders only (AAC, MP3, Opus, Vorbis, FLAC, PCM; AC-3/E-AC-3/DTS only if device firmware supports them) |
| **Subtitles** | Selectable embedded subtitle tracks via `mpv` `track-list` / `sid` (ASS/SSA, SRT, WebVTT, PGS, VobSub) | Rendered by Media3 `PlayerView` for Media3-supported tracks (SRT, WebVTT, SSA/ASS, TTML, CEA-608/708) | Rendered by Media3 `PlayerView` for Media3-supported tracks (SRT, WebVTT, SSA/ASS, TTML, CEA-608/708) |
