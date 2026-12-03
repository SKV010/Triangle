package com.triangle.app.ffi

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

data class NodeConfigDto(
    val nodeId: String = "",
    val deviceName: String = "Android Node",
    val maxRamBufferBytes: Long = 64L * 1024L * 1024L,
    val btListenPort: Int = 0,
    val catalogPort: Int = 0,
    val bridgePort: Int = 0,
    val sharingEnabled: Boolean = true,
) {
    fun toJson(): String = JSONObject().apply {
        put("nodeId", nodeId)
        put("deviceName", deviceName)
        put("maxRamBufferBytes", maxRamBufferBytes)
        put("btListenPort", btListenPort)
        put("catalogPort", catalogPort)
        put("bridgePort", bridgePort)
        put("sharingEnabled", sharingEnabled)
    }.toString()
}

data class NodeInfo(
    val nodeId: String,
    val deviceName: String,
    val catalogPort: Int,
    val bridgePort: Int,
    val btListenPort: Int,
    val sharingEnabled: Boolean,
) {
    companion object {
        fun fromJson(raw: String): NodeInfo {
            val obj = JSONObject(raw)
            return NodeInfo(
                nodeId = obj.getString("nodeId"),
                deviceName = obj.getString("deviceName"),
                catalogPort = obj.getInt("catalogPort"),
                bridgePort = obj.getInt("bridgePort"),
                btListenPort = obj.getInt("btListenPort"),
                sharingEnabled = obj.getBoolean("sharingEnabled"),
            )
        }
    }
}

enum class MediaType(val wireName: String) {
    Video("Video");

    companion object {
        fun fromWireOrNull(value: String): MediaType? =
            if (value.equals("Video", ignoreCase = true)) Video else null
    }
}

object VideoFormats {
    val SUPPORTED_EXTENSIONS: Set<String> = setOf(
        "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "asf", "flv", "f4v",
        "mpg", "mpeg", "mpe", "mpv", "m2v", "ts", "m2ts", "mts", "vob", "ogv",
        "ogg", "3gp", "3g2", "rm", "rmvb", "divx", "xvid", "wtv", "mxf", "nut",
        "y4m", "bik", "drc", "gifv", "nsv", "roq", "svi", "amv", "iso",
    )

    val BLOCKED_IMAGE_EXTENSIONS: Set<String> = setOf(
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "heic", "heif",
        "svg", "ico", "avif",
    )

    private val SUPPORTED_CONTAINER_MIMES: Set<String> = setOf(
        "application/x-matroska",
        "application/vnd.rn-realmedia",
        "application/vnd.rn-realmedia-vbr",
        "application/mxf",
        "application/ogg",
        "application/mp4",
        "application/x-iso9660-image",
        "application/x-shockwave-flash",
        "application/x-mpegurl",
    )

    private fun extractExtension(name: String): String {
        val dot = name.lastIndexOf('.')
        if (dot <= 0 || dot >= name.length - 1) return ""
        return name.substring(dot + 1).trim().lowercase(Locale.US)
    }

    fun isImageMime(mime: String?): Boolean =
        mime?.trim()?.lowercase(Locale.US)?.startsWith("image/") == true

    fun isSupportedVideoMime(mime: String?): Boolean {
        val essence = mime?.trim()?.lowercase(Locale.US)?.substringBefore(';')?.trim() ?: return false
        return essence.startsWith("video/") || essence in SUPPORTED_CONTAINER_MIMES
    }

    fun isSupportedShareCandidate(displayName: String, rawMime: String?): Boolean {
        if (isImageMime(rawMime)) return false
        val ext = extractExtension(displayName)
        if (ext in BLOCKED_IMAGE_EXTENSIONS) return false
        return ext in SUPPORTED_EXTENSIONS || isSupportedVideoMime(rawMime)
    }

    fun resolveMimeType(displayName: String, rawMime: String?): String {
        if (isSupportedVideoMime(rawMime)) {
            return rawMime!!.trim()
        }
        return when (extractExtension(displayName)) {
            "mp4", "m4v" -> "video/mp4"
            "mkv" -> "video/x-matroska"
            "webm" -> "video/webm"
            "mov" -> "video/quicktime"
            "avi", "divx", "xvid" -> "video/x-msvideo"
            "wmv" -> "video/x-ms-wmv"
            "asf", "wtv" -> "video/x-ms-asf"
            "flv", "f4v" -> "video/x-flv"
            "mpg", "mpeg", "mpe", "mpv", "m2v", "vob" -> "video/mpeg"
            "ts", "m2ts", "mts" -> "video/mp2t"
            "ogv", "ogg" -> "video/ogg"
            "3gp" -> "video/3gpp"
            "3g2" -> "video/3gpp2"
            "rm", "rmvb" -> "application/vnd.rn-realmedia"
            "mxf" -> "application/mxf"
            "iso" -> "application/x-iso9660-image"
            else -> "application/octet-stream"
        }
    }

    fun isValidCatalogItem(item: MediaItem): Boolean {
        if (isImageMime(item.mimeType)) return false
        val ext = extractExtension(item.title)
        if (ext in BLOCKED_IMAGE_EXTENSIONS) return false
        return ext in SUPPORTED_EXTENSIONS || isSupportedVideoMime(item.mimeType)
    }
}

data class MediaItem(
    val infohash: String,
    val title: String,
    val mediaType: MediaType,
    val sizeBytes: Long,
    val mimeType: String,
    val durationSecs: Long? = null,
) {
    fun toJson(): String = JSONObject().apply {
        put("infohash", infohash)
        put("title", title)
        put("media_type", mediaType.wireName)
        put("size_bytes", sizeBytes)
        put("mime_type", mimeType)
        if (durationSecs != null && durationSecs > 0L) {
            put("duration_secs", durationSecs)
        }
    }.toString()

    companion object {
        fun fromJsonObjectOrNull(obj: JSONObject): MediaItem? {
            val mt = MediaType.fromWireOrNull(obj.optString("media_type", "")) ?: return null
            val rawDur = if (obj.has("duration_secs") && !obj.isNull("duration_secs")) {
                obj.optLong("duration_secs", 0L).takeIf { it > 0L }
            } else {
                null
            }
            val item = MediaItem(
                infohash = obj.getString("infohash"),
                title = obj.getString("title"),
                mediaType = mt,
                sizeBytes = obj.getLong("size_bytes"),
                mimeType = obj.getString("mime_type"),
                durationSecs = rawDur,
            )
            return item.takeIf { VideoFormats.isValidCatalogItem(it) }
        }

        fun fromJson(raw: String): MediaItem =
            fromJsonObjectOrNull(JSONObject(raw))
                ?: throw IllegalArgumentException("Unsupported non-video MediaItem")

        fun listFromJson(raw: String): List<MediaItem> {
            val arr = JSONArray(raw)
            val out = ArrayList<MediaItem>(arr.length())
            for (idx in 0 until arr.length()) {
                fromJsonObjectOrNull(arr.getJSONObject(idx))?.let { out.add(it) }
            }
            return out
        }
    }
}

data class PeerInfo(
    val nodeId: String,
    val deviceName: String,
    val host: String,
    val catalogPort: Int,
    val btPort: Int?,
    val lastSeenEpochMs: Long,
) {
    companion object {
        fun listFromJson(raw: String): List<PeerInfo> {
            val arr = JSONArray(raw)
            return List(arr.length()) { idx ->
                val obj = arr.getJSONObject(idx)
                PeerInfo(
                    nodeId = obj.getString("nodeId"),
                    deviceName = obj.getString("deviceName"),
                    host = obj.getString("host"),
                    catalogPort = obj.getInt("catalogPort"),
                    btPort = if (obj.isNull("btPort")) null else obj.getInt("btPort"),
                    lastSeenEpochMs = obj.getLong("lastSeenEpochMs"),
                )
            }
        }
    }
}

data class SwarmStats(
    val infohash: String,
    val downloadedBytes: Long,
    val uploadedBytes: Long,
    val ramCachedBytes: Long,
    val ramCapacityBytes: Long,
    val peerCount: Int,
    val isSeeding: Boolean,
) {
    companion object {
        fun fromJson(raw: String): SwarmStats {
            val obj = JSONObject(raw)
            return SwarmStats(
                infohash = obj.getString("infohash"),
                downloadedBytes = obj.getLong("downloadedBytes"),
                uploadedBytes = obj.getLong("uploadedBytes"),
                ramCachedBytes = obj.getLong("ramCachedBytes"),
                ramCapacityBytes = obj.getLong("ramCapacityBytes"),
                peerCount = obj.getInt("peerCount"),
                isSeeding = obj.getBoolean("isSeeding"),
            )
        }
    }
}

data class FeedEntry(
    val item: MediaItem,
    val peerNodeId: String?,
    val peerName: String,
)

fun formatBytes(bytes: Long): String {
    if (bytes < 1024L) return "$bytes B"
    val kb = bytes / 1024.0
    if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
    val mb = kb / 1024.0
    if (mb < 1024.0) return String.format(Locale.US, "%.1f MB", mb)
    val gb = mb / 1024.0
    return String.format(Locale.US, "%.2f GB", gb)
}

fun formatDuration(durationSecs: Long?): String? {
    val total = durationSecs ?: return null
    if (total <= 0L) return null
    val hours = total / 3600L
    val mins = (total % 3600L) / 60L
    val secs = total % 60L
    return if (hours > 0L) {
        String.format(Locale.US, "%d:%02d:%02d", hours, mins, secs)
    } else {
        String.format(Locale.US, "%02d:%02d", mins, secs)
    }
}
