package com.triangle.app.ffi

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

const val DEFAULT_TV_RAM_BYTES: Long = 16L * 1024L * 1024L
const val MAX_TV_RAM_BYTES: Long = 24L * 1024L * 1024L

data class NodeConfigDto(
    val nodeId: String = "",
    val deviceName: String = "Triangle TV",
    val maxRamBufferBytes: Long = DEFAULT_TV_RAM_BYTES,
    val btListenPort: Int = 0,
    val catalogPort: Int = 0,
    val bridgePort: Int = 0,
    val sharingEnabled: Boolean = false,
) {
    fun toJson(): String = JSONObject().apply {
        put("nodeId", nodeId)
        put("deviceName", deviceName)
        put("maxRamBufferBytes", maxRamBufferBytes.coerceIn(DEFAULT_TV_RAM_BYTES, MAX_TV_RAM_BYTES))
        put("btListenPort", btListenPort)
        put("catalogPort", catalogPort)
        put("bridgePort", bridgePort)
        // Strict leech-only invariant for TV clients.
        put("sharingEnabled", false)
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
    Video("Video"),
    Image("Image");

    companion object {
        fun fromWire(value: String): MediaType =
            if (value.equals("Image", ignoreCase = true)) Image else Video
    }
}

data class MediaItem(
    val infohash: String,
    val title: String,
    val mediaType: MediaType,
    val sizeBytes: Long,
    val mimeType: String,
) {
    fun toJson(): String = JSONObject().apply {
        put("infohash", infohash)
        put("title", title)
        put("media_type", mediaType.wireName)
        put("size_bytes", sizeBytes)
        put("mime_type", mimeType)
    }.toString()

    companion object {
        fun fromJsonObject(obj: JSONObject): MediaItem = MediaItem(
            infohash = obj.getString("infohash"),
            title = obj.getString("title"),
            mediaType = MediaType.fromWire(obj.getString("media_type")),
            sizeBytes = obj.getLong("size_bytes"),
            mimeType = obj.getString("mime_type"),
        )

        fun listFromJson(raw: String): List<MediaItem> {
            val arr = JSONArray(raw)
            return List(arr.length()) { idx -> fromJsonObject(arr.getJSONObject(idx)) }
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
) {
    val stableKey: String
        get() = "${peerNodeId ?: ""}:${item.infohash.lowercase(Locale.US)}"
}

fun formatBytes(bytes: Long): String {
    if (bytes < 1024L) return "$bytes B"
    val kib = bytes / 1024.0
    if (kib < 1024.0) return String.format(Locale.US, "%.1f KiB", kib)
    val mib = kib / 1024.0
    if (mib < 1024.0) return String.format(Locale.US, "%.1f MiB", mib)
    val gib = mib / 1024.0
    return String.format(Locale.US, "%.2f GiB", gib)
}

private val KNOWN_EXTENSIONS = setOf(
    "mp4", "m4v", "mkv", "webm", "mov", "ts", "ogv", "ogg", "3gp", "3g2",
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "avif",
)

fun cleanMediaTitle(rawTitle: String): String {
    val trimmed = rawTitle.trim()
    val dot = trimmed.lastIndexOf('.')
    if (dot > 0 && dot < trimmed.length - 1) {
        val ext = trimmed.substring(dot + 1).lowercase(Locale.US)
        if (ext in KNOWN_EXTENSIONS) {
            return trimmed.substring(0, dot)
        }
    }
    return trimmed
}

fun extractFormatLabel(item: MediaItem): String {
    val dot = item.title.lastIndexOf('.')
    if (dot > 0 && dot < item.title.length - 1) {
        val ext = item.title.substring(dot + 1).trim()
        if (ext.length in 2..5) {
            return ext.uppercase(Locale.US)
        }
    }
    val slash = item.mimeType.indexOf('/')
    if (slash >= 0 && slash < item.mimeType.length - 1) {
        return item.mimeType.substring(slash + 1).uppercase(Locale.US)
    }
    return if (item.mediaType == MediaType.Image) "IMAGE" else "VIDEO"
}
