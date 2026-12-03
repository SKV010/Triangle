package com.triangle.app.ffi

object TriangleNative {
    init {
        System.loadLibrary("triangle_ffi")
    }

    external fun nativeStart(configJson: String): Long

    external fun nativeShutdown(handle: Long)

    external fun nativeNodeInfo(handle: Long): String

    external fun nativeSetSharingEnabled(handle: Long, enabled: Boolean)

    external fun nativeShareLocalFile(
        handle: Long,
        filePath: String,
        title: String?,
        mediaType: String,
        mimeType: String?,
    ): String

    external fun nativeUnshareMedia(handle: Long, infohash: String)

    external fun nativeSetThumbnail(handle: Long, infohash: String, jpegBytes: ByteArray)

    external fun nativeSetMediaDuration(handle: Long, infohash: String, durationSecs: Long)

    external fun nativeLocalCatalog(handle: Long): String

    external fun nativeDiscoveredPeers(handle: Long): String

    external fun nativeRefreshDiscovery(handle: Long)

    external fun nativeFetchPeerCatalog(handle: Long, nodeId: String): String

    external fun nativeFetchPeerThumbnail(
        handle: Long,
        nodeId: String,
        infohash: String,
    ): ByteArray?

    external fun nativePrepareStream(
        handle: Long,
        mediaItemJson: String,
        peerNodeId: String?,
    ): String

    external fun nativeStopStream(handle: Long, infohash: String)

    external fun nativeSwarmStats(handle: Long, infohash: String): String

    external fun nativeHqTelemetryUrls(handle: Long): String

    external fun nativeDrainTelemetryEvents(handle: Long): String
}
