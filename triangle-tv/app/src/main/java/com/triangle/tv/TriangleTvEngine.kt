package com.triangle.tv

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Build
import android.util.Log
import com.triangle.app.ffi.DEFAULT_TV_RAM_BYTES
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.MAX_TV_RAM_BYTES
import com.triangle.app.ffi.MediaItem
import com.triangle.app.ffi.NodeConfigDto
import com.triangle.app.ffi.NodeInfo
import com.triangle.app.ffi.PeerInfo
import com.triangle.app.ffi.SwarmStats
import com.triangle.app.ffi.TriangleNative
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.util.UUID

data class ActiveStream(
    val entry: FeedEntry,
    val streamUrl: String,
)

data class TvUiState(
    val isRunning: Boolean = false,
    val isPreparingStream: Boolean = false,
    val nodeInfo: NodeInfo? = null,
    val deviceName: String = "Triangle TV",
    val ramCapBytes: Long = DEFAULT_TV_RAM_BYTES,
    val peers: List<PeerInfo> = emptyList(),
    val selectedPeerId: String? = null,
    val feedEntries: List<FeedEntry> = emptyList(),
    val activeStream: ActiveStream? = null,
    val ramCachedBytes: Long = 0L,
    val ramCapacityBytes: Long = DEFAULT_TV_RAM_BYTES,
    val statusMessage: String? = null,
)

/**
 * Foreground-only leech controller for `TriangleNode`.
 * Never runs a background service, never persists streamed media, and never enables seeding.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class TriangleTvEngine(context: Context) {

    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val engineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val nativeDispatcher = Dispatchers.IO.limitedParallelism(1)
    private val nodeMutex = Mutex()

    @Volatile
    private var nodeHandle: Long = 0L

    private var multicastLock: WifiManager.MulticastLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var pollJob: Job? = null

    private val _uiState = MutableStateFlow(
        TvUiState(
            deviceName = loadDeviceName(),
            ramCapBytes = loadRamCapBytes(),
            ramCapacityBytes = loadRamCapBytes(),
        ),
    )
    val uiState: StateFlow<TvUiState> = _uiState.asStateFlow()

    fun onForegroundStart() {
        acquireNetworkLocks()
        registerWifiCallback()
        engineScope.launch {
            startNodeInternal()
            startPolling()
        }
    }

    fun onForegroundStop() {
        pollJob?.cancel()
        pollJob = null
        unregisterWifiCallback()

        val prevStream = _uiState.value.activeStream
        _uiState.update {
            it.copy(
                activeStream = null,
                isPreparingStream = false,
                isRunning = false,
                ramCachedBytes = 0L,
            )
        }

        engineScope.launch {
            withContext(NonCancellable + nativeDispatcher) {
                nodeMutex.withLock {
                    val handle = nodeHandle
                    nodeHandle = 0L
                    if (handle != 0L) {
                        if (prevStream != null) {
                            runCatching {
                                TriangleNative.nativeStopStream(handle, prevStream.entry.item.infohash)
                            }
                        }
                        runCatching {
                            TriangleNative.nativeShutdown(handle)
                        }.onFailure { err ->
                            Log.w(TAG, "nativeShutdown error: ${err.message}")
                        }
                    }
                }
            }
            releaseNetworkLocks()
        }
    }

    fun destroy() {
        onForegroundStop()
        engineScope.cancel()
    }

    fun selectPeerFilter(peerNodeId: String?) {
        _uiState.update { it.copy(selectedPeerId = peerNodeId) }
        refreshNow()
    }

    fun refreshNow() {
        engineScope.launch {
            pollOnce()
        }
    }

    fun openStream(entry: FeedEntry) {
        engineScope.launch {
            _uiState.update { it.copy(isPreparingStream = true, statusMessage = null) }
            val result = withContext(nativeDispatcher) {
                nodeMutex.withLock {
                    val handle = nodeHandle
                    if (handle == 0L) {
                        Result.failure(IllegalStateException("Triangle node is not running"))
                    } else {
                        runCatching {
                            TriangleNative.nativePrepareStream(
                                handle = handle,
                                mediaItemJson = entry.item.toJson(),
                                peerNodeId = entry.peerNodeId,
                            )
                        }
                    }
                }
            }

            result.onSuccess { url ->
                _uiState.update {
                    it.copy(
                        isPreparingStream = false,
                        activeStream = ActiveStream(entry = entry, streamUrl = url),
                        ramCachedBytes = 0L,
                        ramCapacityBytes = it.ramCapBytes,
                        statusMessage = null,
                    )
                }
            }.onFailure { err ->
                _uiState.update {
                    it.copy(
                        isPreparingStream = false,
                        statusMessage = "Stream failed: ${err.message ?: "unknown error"}",
                    )
                }
            }
        }
    }

    fun closeStream() {
        val prev = _uiState.value.activeStream
        _uiState.update {
            it.copy(
                activeStream = null,
                isPreparingStream = false,
                ramCachedBytes = 0L,
            )
        }
        val infohash = prev?.entry?.item?.infohash ?: return
        engineScope.launch(nativeDispatcher) {
            nodeMutex.withLock {
                val handle = nodeHandle
                if (handle != 0L) {
                    runCatching {
                        TriangleNative.nativeStopStream(handle, infohash)
                    }.onFailure { err ->
                        Log.w(TAG, "nativeStopStream failed for $infohash: ${err.message}")
                    }
                }
            }
        }
    }

    fun updateSettings(newDeviceName: String, newRamCapBytes: Long) {
        val cleanName = newDeviceName.trim().ifEmpty { loadDeviceName() }
        val clampedRam = newRamCapBytes.coerceIn(DEFAULT_TV_RAM_BYTES, MAX_TV_RAM_BYTES)

        val current = _uiState.value
        if (cleanName == current.deviceName && clampedRam == current.ramCapBytes) {
            return
        }

        prefs.edit()
            .putString(KEY_DEVICE_NAME, cleanName)
            .putLong(KEY_RAM_CAP_BYTES, clampedRam)
            .apply()

        _uiState.update {
            it.copy(
                deviceName = cleanName,
                ramCapBytes = clampedRam,
                ramCapacityBytes = clampedRam,
                activeStream = null,
                feedEntries = emptyList(),
                isRunning = false,
                statusMessage = null,
            )
        }

        engineScope.launch {
            withContext(nativeDispatcher) {
                nodeMutex.withLock {
                    val old = nodeHandle
                    nodeHandle = 0L
                    if (old != 0L) {
                        runCatching { TriangleNative.nativeShutdown(old) }
                    }
                }
            }
            startNodeInternal()
            pollOnce()
        }
    }

    fun clearStatusMessage() {
        _uiState.update { it.copy(statusMessage = null) }
    }

    private suspend fun startNodeInternal() {
        withContext(nativeDispatcher) {
            nodeMutex.withLock {
                if (nodeHandle != 0L) return@withLock

                val nodeId = prefs.getString(KEY_NODE_ID, null)?.takeIf { it.isNotBlank() }
                    ?: UUID.randomUUID().toString().also {
                        prefs.edit().putString(KEY_NODE_ID, it).apply()
                    }
                val deviceName = loadDeviceName()
                val ramCap = loadRamCapBytes()

                val config = NodeConfigDto(
                    nodeId = nodeId,
                    deviceName = deviceName,
                    maxRamBufferBytes = ramCap,
                    sharingEnabled = false,
                )

                runCatching {
                    val handle = TriangleNative.nativeStart(config.toJson())
                    nodeHandle = handle
                    val info = NodeInfo.fromJson(TriangleNative.nativeNodeInfo(handle))
                    _uiState.update {
                        it.copy(
                            isRunning = true,
                            nodeInfo = info,
                            deviceName = info.deviceName,
                            ramCapBytes = ramCap,
                            ramCapacityBytes = ramCap,
                            statusMessage = null,
                        )
                    }
                }.onFailure { err ->
                    _uiState.update {
                        it.copy(
                            isRunning = false,
                            statusMessage = "Failed to start Triangle node: ${err.message}",
                        )
                    }
                }
            }
        }
    }

    private fun startPolling() {
        pollJob?.cancel()
        pollJob = engineScope.launch {
            while (isActive) {
                pollOnce()
                delay(1500L)
            }
        }
    }

    private suspend fun pollOnce() {
        withContext(nativeDispatcher) {
            nodeMutex.withLock {
                val handle = nodeHandle
                if (handle == 0L) return@withLock

                val peers = runCatching {
                    PeerInfo.listFromJson(TriangleNative.nativeDiscoveredPeers(handle))
                }.getOrDefault(emptyList())

                val selectedPeerId = _uiState.value.selectedPeerId
                val validSelectedId = if (selectedPeerId != null && peers.any { it.nodeId == selectedPeerId }) {
                    selectedPeerId
                } else {
                    null
                }

                val targetPeers = if (validSelectedId != null) {
                    peers.filter { it.nodeId == validSelectedId }
                } else {
                    peers
                }

                val feed = mutableListOf<FeedEntry>()
                for (peer in targetPeers) {
                    val items = runCatching {
                        MediaItem.listFromJson(TriangleNative.nativeFetchPeerCatalog(handle, peer.nodeId))
                    }.getOrDefault(emptyList())
                    for (item in items) {
                        feed.add(
                            FeedEntry(
                                item = item,
                                peerNodeId = peer.nodeId,
                                peerName = peer.deviceName,
                            ),
                        )
                    }
                }

                val activeInfohash = _uiState.value.activeStream?.entry?.item?.infohash
                var cachedBytes = 0L
                var capacityBytes = _uiState.value.ramCapBytes
                if (activeInfohash != null) {
                    runCatching {
                        val stats = SwarmStats.fromJson(
                            TriangleNative.nativeSwarmStats(handle, activeInfohash),
                        )
                        cachedBytes = stats.ramCachedBytes
                        capacityBytes = stats.ramCapacityBytes
                    }
                }

                _uiState.update {
                    it.copy(
                        peers = peers,
                        selectedPeerId = validSelectedId,
                        feedEntries = feed,
                        ramCachedBytes = cachedBytes,
                        ramCapacityBytes = capacityBytes,
                    )
                }
            }
        }
    }

    private fun loadDeviceName(): String {
        val saved = prefs.getString(KEY_DEVICE_NAME, null)?.trim()
        if (!saved.isNullOrEmpty()) return saved
        val fallback = Build.MODEL.takeIf { it.isNotBlank() } ?: "Triangle TV"
        prefs.edit().putString(KEY_DEVICE_NAME, fallback).apply()
        return fallback
    }

    private fun loadRamCapBytes(): Long {
        val saved = prefs.getLong(KEY_RAM_CAP_BYTES, DEFAULT_TV_RAM_BYTES)
        return saved.coerceIn(DEFAULT_TV_RAM_BYTES, MAX_TV_RAM_BYTES)
    }

    @Suppress("DEPRECATION")
    private fun acquireNetworkLocks() {
        runCatching {
            val wifi = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager ?: return
            if (multicastLock == null) {
                multicastLock = wifi.createMulticastLock("TriangleTvMulticastLock")?.apply {
                    setReferenceCounted(false)
                }
            }
            multicastLock?.let { lock -> if (!lock.isHeld) lock.acquire() }

            if (wifiLock == null) {
                val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                } else {
                    WifiManager.WIFI_MODE_FULL_HIGH_PERF
                }
                wifiLock = wifi.createWifiLock(mode, "TriangleTvWifiLock")?.apply {
                    setReferenceCounted(false)
                }
            }
            wifiLock?.let { lock -> if (!lock.isHeld) lock.acquire() }
        }
    }

    private fun releaseNetworkLocks() {
        runCatching {
            multicastLock?.let { if (it.isHeld) it.release() }
            multicastLock = null
        }
        runCatching {
            wifiLock?.let { if (it.isHeld) it.release() }
            wifiLock = null
        }
    }

    private fun registerWifiCallback() {
        runCatching {
            val cm = appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
                ?: return
            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .build()
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    acquireNetworkLocks()
                    refreshNow()
                }
            }
            cm.registerNetworkCallback(request, callback)
            networkCallback = callback
        }
    }

    private fun unregisterWifiCallback() {
        runCatching {
            val cm = appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
                ?: return
            networkCallback?.let { cm.unregisterNetworkCallback(it) }
            networkCallback = null
        }
    }

    companion object {
        private const val TAG = "TriangleTvEngine"
        private const val PREFS_NAME = "triangle_tv_prefs"
        private const val KEY_NODE_ID = "node_id"
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_RAM_CAP_BYTES = "ram_cap_bytes"
    }
}
