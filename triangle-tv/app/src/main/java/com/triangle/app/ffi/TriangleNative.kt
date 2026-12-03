package com.triangle.app.ffi

/**
 * Reuses the exact JNI symbols exported by `triangle-ffi` (`libtriangle_ffi.so`).
 * Exposes strictly the leech-only subset for the 1GB RAM Android TV client.
 */
object TriangleNative {
    init {
        System.loadLibrary("triangle_ffi")
    }

    external fun nativeStart(configJson: String): Long

    external fun nativeShutdown(handle: Long)

    external fun nativeNodeInfo(handle: Long): String

    external fun nativeDiscoveredPeers(handle: Long): String

    external fun nativeFetchPeerCatalog(handle: Long, nodeId: String): String

    external fun nativePrepareStream(
        handle: Long,
        mediaItemJson: String,
        peerNodeId: String?,
    ): String

    external fun nativeStopStream(handle: Long, infohash: String)

    external fun nativeSwarmStats(handle: Long, infohash: String): String
}
