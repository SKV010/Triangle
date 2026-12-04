package com.triangle.app.service

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.media.MediaMetadataRetriever
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Binder
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.provider.OpenableColumns
import android.util.Log
import android.util.Size
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import com.triangle.app.MainActivity
import com.triangle.app.duration.DurationManager
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.MediaItem
import com.triangle.app.ffi.MediaType
import com.triangle.app.ffi.NodeConfigDto
import com.triangle.app.ffi.NodeInfo
import com.triangle.app.ffi.PeerInfo
import com.triangle.app.ffi.TriangleNative
import com.triangle.app.ffi.VideoFormats
import com.triangle.app.library.LibraryFolder
import com.triangle.app.library.LibraryManager
import com.triangle.app.library.LibraryNodeBridge
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withTimeoutOrNull
import java.io.ByteArrayOutputStream
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import kotlin.math.roundToInt

data class ActiveStream(
    val item: MediaItem,
    val streamUrl: String,
    val peerName: String,
)

data class TriangleUiState(
    val isRunning: Boolean = false,
    val isBusy: Boolean = false,
    val isRefreshing: Boolean = false,
    val nodeInfo: NodeInfo? = null,
    val deviceName: String = "Android Node",
    val sharingEnabled: Boolean = true,
    val peers: List<PeerInfo> = emptyList(),
    val selectedPeerId: String? = null,
    val localCatalog: List<MediaItem> = emptyList(),
    val feedEntries: List<FeedEntry> = emptyList(),
    val activeStream: ActiveStream? = null,
    val ramCachedBytes: Long = 0L,
    val ramCapacityBytes: Long = 64L * 1024L * 1024L,
    val ramBufferMb: Int = 64,
    val playVideoInBackground: Boolean = false,
    val runInBackground: Boolean = false,
    val libraryFolders: List<LibraryFolder> = emptyList(),
)

class TriangleService : Service() {

    inner class LocalBinder : Binder() {
        fun getService(): TriangleService = this@TriangleService
    }

    private val binder = LocalBinder()
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val nodeRwLock = ReentrantReadWriteLock()
    private val nodeLifecycleMutex = Mutex()
    private val lockSync = Any()
    private val pollMutex = Mutex()
    private val shareMutex = Mutex()

    @Volatile
    private var nodeHandle: Long = 0L

    private var zeroPeerPolls: Int = 0
    private val peerCatalogGrace = ConcurrentHashMap<String, Pair<List<MediaItem>, Int>>()

    private val sharedFds = ConcurrentHashMap<String, ParcelFileDescriptor>()
    private var multicastLock: WifiManager.MulticastLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var pollJob: Job? = null
    private val pollWake = Channel<Unit>(
        capacity = 1,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    private lateinit var libraryManager: LibraryManager
    private val libraryBridge = object : LibraryNodeBridge {
        override fun isNodeRunning(): Boolean = nodeHandle != 0L

        override suspend fun localCatalogInfohashes(): Set<String> =
            withNodeRead { handle ->
                runCatching {
                    MediaItem.listFromJson(TriangleNative.nativeLocalCatalog(handle))
                        .map { it.infohash }
                        .toSet()
                }.getOrDefault(emptySet())
            } ?: emptySet()

        override suspend fun shareDocument(uri: Uri, displayName: String, mimeType: String): String? =
            shareMutex.withLock {
                withNodeRead { handle ->
                    shareUriWithMetadataLocked(handle, uri, displayName, mimeType)?.infohash
                }
            }

        override suspend fun unshareInfohash(infohash: String) {
            unshareMediaSync(infohash)
        }
    }
    private val telemetryForwarder = TelemetryForwarder {
        withNodeRead { handle ->
            TriangleNative.nativeDrainTelemetryEvents(handle)
        } ?: "[]"
    }
    @Volatile
    private var lastKnownPeerIds: Set<String> = emptySet()

    private val _uiState = MutableStateFlow(TriangleUiState())
    val uiState: StateFlow<TriangleUiState> = _uiState.asStateFlow()

    fun recordPlayerTelemetry(
        level: String,
        subsystem: String,
        message: String,
        details: Map<String, String> = emptyMap(),
    ) {
        telemetryForwarder.record(level, subsystem, message, details)
    }

    private inline fun <T> withNodeRead(block: (Long) -> T): T? =
        nodeRwLock.read {
            val handle = nodeHandle
            if (handle == 0L) null else block(handle)
        }

    override fun onBind(intent: Intent?): IBinder = binder

    private fun isRunInBackgroundEnabled(): Boolean =
        getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_RUN_IN_BG, false)

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        acquireLocks()
        registerWifiCallback()
        if (isRunInBackgroundEnabled()) {
            startForegroundCompat()
        }
        loadPersistedSettings()
        libraryManager = LibraryManager(applicationContext) { level, subsystem, message, details ->
            telemetryForwarder.record(level, subsystem, message, details)
        }
        _uiState.update { it.copy(libraryFolders = libraryManager.folders.value) }
        telemetryForwarder.start()
        serviceScope.launch {
            ensureNodeStartedAndPolling()
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopForegroundCompat()
            stopService(Intent(this, TriangleBackgroundService::class.java))
            stopSelf()
            return START_NOT_STICKY
        }
        val runInBg = isRunInBackgroundEnabled()
        if (runInBg) {
            startForegroundCompat()
        } else {
            stopForegroundCompat()
        }
        ensureLocksHeld()
        serviceScope.launch {
            ensureNodeStartedAndPolling()
        }
        return if (runInBg) START_STICKY else START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (!isRunInBackgroundEnabled()) {
            stopForegroundCompat()
            runCatching { stopService(Intent(this, TriangleBackgroundService::class.java)) }
            stopSelf()
        }
        super.onTaskRemoved(rootIntent)
    }

    private suspend fun ensureNodeStartedAndPolling() {
        var shouldSyncLibrary = false
        nodeLifecycleMutex.withLock {
            if (nodeHandle == 0L) {
                startNodeInternal()
                shouldSyncLibrary = nodeHandle != 0L
            }
            if (pollJob?.isActive != true) {
                startPolling()
            }
        }
        if (shouldSyncLibrary) {
            serviceScope.launch {
                syncLibraryInternal()
            }
        }
    }

    override fun onDestroy() {
        pollJob?.cancel()
        unregisterWifiCallback()
        telemetryForwarder.shutdown()
        nodeRwLock.write {
            val handleToClose = nodeHandle
            nodeHandle = 0L
            if (handleToClose != 0L) {
                runCatching { TriangleNative.nativeShutdown(handleToClose) }
            }
        }
        closeAllFds()
        releaseLocks()
        serviceScope.cancel()
        super.onDestroy()
    }

    fun setSharingEnabled(enabled: Boolean) {
        serviceScope.launch {
            val res = withNodeRead { handle ->
                runCatching {
                    TriangleNative.nativeSetSharingEnabled(handle, enabled)
                    NodeInfo.fromJson(TriangleNative.nativeNodeInfo(handle))
                }
            } ?: return@launch

            res.onSuccess { info ->
                _uiState.update {
                    it.copy(
                        nodeInfo = info,
                        sharingEnabled = info.sharingEnabled,
                    )
                }
            }.onFailure { err ->
                telemetryForwarder.record(
                    level = "error",
                    subsystem = "system",
                    message = "Failed to toggle sharing: ${err.message}",
                )
            }
        }
    }

    private fun loadPersistedSettings() {
        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val ramMb = prefs.getInt(KEY_RAM_BUFFER_MB, DEFAULT_RAM_BUFFER_MB).coerceAtLeast(MIN_RAM_BUFFER_MB)
        val playInBg = prefs.getBoolean(KEY_PLAY_VIDEO_IN_BG, false)
        val runInBg = prefs.getBoolean(KEY_RUN_IN_BG, false)
        val savedName = prefs.getString(KEY_DEVICE_NAME, null)?.takeIf { it.isNotBlank() }
        _uiState.update {
            it.copy(
                deviceName = savedName ?: it.deviceName,
                ramBufferMb = ramMb,
                ramCapacityBytes = ramMb.toLong() * 1024L * 1024L,
                playVideoInBackground = playInBg,
                runInBackground = runInBg,
            )
        }
        syncBackgroundService(runInBg)
    }

    private fun syncBackgroundService(enabled: Boolean) {
        val bgIntent = Intent(this, TriangleBackgroundService::class.java)
        val selfIntent = Intent(this, TriangleService::class.java)
        if (enabled) {
            runCatching {
                ContextCompat.startForegroundService(this, selfIntent)
                startForegroundCompat()
            }.onFailure { Log.w(TAG, "Unable to promote TriangleService foreground: ${it.message}") }
            runCatching { ContextCompat.startForegroundService(this, bgIntent) }
                .onFailure { Log.w(TAG, "Unable to start TriangleBackgroundService: ${it.message}") }
        } else {
            stopForegroundCompat()
            runCatching { stopService(bgIntent) }
                .onFailure { Log.w(TAG, "Unable to stop TriangleBackgroundService: ${it.message}") }
            stopSelf()
        }
    }

    fun saveSettings(
        deviceName: String,
        ramBufferMb: Int,
        playVideoInBackground: Boolean,
        runInBackground: Boolean,
    ) {
        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val trimmedName = deviceName.trim()
        val effectiveName = if (trimmedName.isNotEmpty()) trimmedName else _uiState.value.deviceName
        val clampedRamMb = ramBufferMb.coerceAtLeast(MIN_RAM_BUFFER_MB)
        val prevState = _uiState.value
        val needsNodeRestart = (effectiveName != prevState.deviceName) || (clampedRamMb != prevState.ramBufferMb)

        prefs.edit()
            .putString(KEY_DEVICE_NAME, effectiveName)
            .putInt(KEY_RAM_BUFFER_MB, clampedRamMb)
            .putBoolean(KEY_PLAY_VIDEO_IN_BG, playVideoInBackground)
            .putBoolean(KEY_RUN_IN_BG, runInBackground)
            .apply()

        _uiState.update {
            it.copy(
                deviceName = effectiveName,
                ramBufferMb = clampedRamMb,
                ramCapacityBytes = clampedRamMb.toLong() * 1024L * 1024L,
                playVideoInBackground = playVideoInBackground,
                runInBackground = runInBackground,
            )
        }

        syncBackgroundService(runInBackground)

        if (needsNodeRestart) {
            serviceScope.launch {
                nodeRwLock.write {
                    val oldHandle = nodeHandle
                    nodeHandle = 0L
                    if (oldHandle != 0L) {
                        runCatching { TriangleNative.nativeShutdown(oldHandle) }
                    }
                }
                closeAllFds()
                peerCatalogGrace.clear()
                _uiState.update {
                    it.copy(
                        isRunning = false,
                        localCatalog = emptyList(),
                        feedEntries = emptyList(),
                        activeStream = null,
                    )
                }
                startNodeInternal()
            }
        }
    }

    fun updateDeviceName(newName: String) {
        val current = _uiState.value
        saveSettings(
            deviceName = newName,
            ramBufferMb = current.ramBufferMb,
            playVideoInBackground = current.playVideoInBackground,
            runInBackground = current.runInBackground,
        )
    }

    fun selectPeerFilter(peerNodeId: String?) {
        _uiState.update { it.copy(selectedPeerId = peerNodeId) }
        refreshNow()
    }

    fun shareContentUris(uris: List<Uri>) {
        if (uris.isEmpty()) return
        serviceScope.launch {
            _uiState.update { it.copy(isBusy = true) }
            shareMutex.withLock {
                var nodeMissing = false
                val catalog = withNodeRead { handle ->
                    for (uri in uris) {
                        shareSingleUriLocked(handle, uri)
                    }
                    runCatching {
                        MediaItem.listFromJson(TriangleNative.nativeLocalCatalog(handle))
                    }.getOrDefault(emptyList())
                } ?: run {
                    nodeMissing = true
                    null
                }
                if (nodeMissing) {
                    telemetryForwarder.record(
                        level = "error",
                        subsystem = "share",
                        message = "Cannot share files: TriangleNode is not running",
                        details = mapOf("count" to uris.size.toString()),
                    )
                    _uiState.update { it.copy(isBusy = false) }
                } else {
                    _uiState.update { it.copy(isBusy = false, localCatalog = catalog.orEmpty()) }
                }
            }
        }
    }

    private fun shareSingleUriLocked(handle: Long, uri: Uri) {
        val (displayName, rawMime) = resolveUriMetadata(uri)
        shareUriWithMetadataLocked(handle, uri, displayName, rawMime)
    }

    private fun shareUriWithMetadataLocked(
        handle: Long,
        uri: Uri,
        displayName: String,
        rawMime: String?,
    ): MediaItem? {
        if (!VideoFormats.isSupportedShareCandidate(displayName, rawMime)) {
            val ext = displayName.substringAfterLast('.', "").lowercase()
            telemetryForwarder.record(
                level = "error",
                subsystem = "share",
                message = "Rejected unsupported file share: $displayName",
                details = mapOf(
                    "filename" to displayName,
                    "extension" to ext,
                    "mime" to (rawMime ?: ""),
                    "reason" to "unsupported_video_format",
                ),
            )
            return null
        }
        val mimeType = VideoFormats.resolveMimeType(displayName, rawMime)

        val pfd = try {
            contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            telemetryForwarder.record(
                level = "error",
                subsystem = "share",
                message = "Cannot open file $displayName: ${e.message}",
                details = mapOf("filename" to displayName, "uri" to uri.toString()),
            )
            return null
        }

        if (pfd == null) {
            telemetryForwarder.record(
                level = "error",
                subsystem = "share",
                message = "Cannot open file descriptor for $displayName",
                details = mapOf("filename" to displayName, "uri" to uri.toString()),
            )
            return null
        }

        return try {
            val fdPath = "/proc/self/fd/${pfd.fd}"
            Log.i(TAG, "Sharing uri=$uri fdPath=$fdPath title=$displayName mime=$mimeType")
            val itemJson = TriangleNative.nativeShareLocalFile(
                handle = handle,
                filePath = fdPath,
                title = displayName,
                mediaType = MediaType.Video.wireName,
                mimeType = mimeType,
            )
            val item = MediaItem.fromJson(itemJson)
            val previous = sharedFds.put(item.infohash.lowercase(), pfd)
            if (previous != null && previous !== pfd) {
                runCatching { previous.close() }
            }
            serviceScope.launch {
                DurationManager.resolve(applicationContext, item, uri, null) { hash, secs ->
                    serviceScope.launch {
                        updateLocalMediaDuration(hash, secs)
                    }
                }
            }
            item
        } catch (e: Exception) {
            Log.e(TAG, "Share failed for $uri", e)
            runCatching { pfd.close() }
            telemetryForwarder.record(
                level = "error",
                subsystem = "share",
                message = "Share failed for $displayName: ${e.message}",
                details = mapOf("filename" to displayName, "mime" to mimeType),
            )
            null
        }
    }

    private suspend fun updateLocalMediaDuration(infohash: String, durationSecs: Long) {
        if (durationSecs <= 0L) return
        withNodeRead { handle ->
            runCatching {
                TriangleNative.nativeSetMediaDuration(handle, infohash, durationSecs)
            }
        }
        _uiState.update { cur ->
            val updated = cur.localCatalog.map { item ->
                if (item.infohash.equals(infohash, ignoreCase = true)) {
                    item.copy(durationSecs = durationSecs)
                } else {
                    item
                }
            }
            cur.copy(localCatalog = updated)
        }
    }

    fun unshareMedia(infohash: String) {
        serviceScope.launch {
            unshareMediaSync(infohash)
        }
    }

    private suspend fun unshareMediaSync(infohash: String) {
        shareMutex.withLock {
            withNodeRead { handle ->
                runCatching {
                    TriangleNative.nativeUnshareMedia(handle, infohash)
                }.onFailure { err ->
                    telemetryForwarder.record(
                        level = "error",
                        subsystem = "share",
                        message = "Unshare failed for $infohash: ${err.message}",
                        details = mapOf("infohash" to infohash),
                    )
                }
                sharedFds.remove(infohash.lowercase())?.let { pfd ->
                    runCatching { pfd.close() }
                }
                val catalog = runCatching {
                    MediaItem.listFromJson(TriangleNative.nativeLocalCatalog(handle))
                }.getOrDefault(emptyList())
                _uiState.update { it.copy(localCatalog = catalog) }
            }
        }
    }

    fun addLibraryFolder(treeUri: Uri) {
        serviceScope.launch {
            _uiState.update { it.copy(isBusy = true) }
            try {
                libraryManager.addFolder(treeUri, libraryBridge)
                refreshCatalogAndLibraryUiState()
            } finally {
                _uiState.update { it.copy(isBusy = false) }
            }
        }
    }

    fun removeLibraryFolder(treeUri: String) {
        serviceScope.launch {
            _uiState.update { it.copy(isBusy = true) }
            try {
                libraryManager.removeFolder(treeUri, libraryBridge)
                refreshCatalogAndLibraryUiState()
            } finally {
                _uiState.update { it.copy(isBusy = false) }
            }
        }
    }

    private suspend fun syncLibraryInternal() {
        libraryManager.syncLibrary(libraryBridge)
        refreshCatalogAndLibraryUiState()
    }

    private fun refreshCatalogAndLibraryUiState() {
        val folders = libraryManager.folders.value
        val catalog = withNodeRead { handle ->
            runCatching {
                MediaItem.listFromJson(TriangleNative.nativeLocalCatalog(handle))
            }.getOrDefault(emptyList())
        }
        _uiState.update { state ->
            state.copy(
                libraryFolders = folders,
                localCatalog = catalog ?: state.localCatalog,
            )
        }
    }

    fun openStream(entry: FeedEntry) {
        serviceScope.launch {
            _uiState.update { it.copy(isBusy = true) }
            val result = withNodeRead { handle ->
                runCatching {
                    TriangleNative.nativePrepareStream(
                        handle = handle,
                        mediaItemJson = entry.item.toJson(),
                        peerNodeId = entry.peerNodeId,
                    )
                }
            }
            if (result == null) {
                telemetryForwarder.record(
                    level = "error",
                    subsystem = "stream",
                    message = "Cannot open stream: TriangleNode is not running",
                    details = mapOf(
                        "infohash" to entry.item.infohash,
                        "title" to entry.item.title,
                    ),
                )
                _uiState.update { it.copy(isBusy = false) }
                return@launch
            }
            result.onSuccess { url ->
                telemetryForwarder.record(
                    level = "info",
                    subsystem = "stream",
                    message = "Prepared direct LAN playback stream",
                    details = mapOf(
                        "infohash" to entry.item.infohash,
                        "title" to entry.item.title,
                        "peer" to entry.peerName,
                        "url" to url,
                    ),
                )
                _uiState.update {
                    it.copy(
                        isBusy = false,
                        activeStream = ActiveStream(
                            item = entry.item,
                            streamUrl = url,
                            peerName = entry.peerName,
                        ),
                    )
                }
            }.onFailure { err ->
                telemetryForwarder.record(
                    level = "error",
                    subsystem = "stream",
                    message = "Stream preparation failed: ${err.message}",
                    details = mapOf(
                        "infohash" to entry.item.infohash,
                        "title" to entry.item.title,
                        "peer" to entry.peerName,
                    ),
                )
                _uiState.update {
                    it.copy(
                        isBusy = false,
                    )
                }
            }
        }
    }

    fun closeStream() {
        val prev = _uiState.value.activeStream
        _uiState.update { it.copy(activeStream = null) }
        pollWake.trySend(Unit)
        val infohash = prev?.item?.infohash ?: return
        telemetryForwarder.record(
            level = "info",
            subsystem = "stream",
            message = "Closed video player stream",
            details = mapOf(
                "infohash" to infohash,
                "title" to prev.item.title,
                "peer" to prev.peerName,
            ),
        )
        serviceScope.launch {
            withNodeRead { handle ->
                runCatching {
                    TriangleNative.nativeStopStream(handle, infohash)
                }.onFailure { err ->
                    Log.w(TAG, "nativeStopStream failed for $infohash: ${err.message}")
                    telemetryForwarder.record(
                        level = "error",
                        subsystem = "stream",
                        message = "Failed to stop stream $infohash: ${err.message}",
                        details = mapOf("infohash" to infohash),
                    )
                }
            }
        }
    }

    fun refreshNow() {
        pollWake.trySend(Unit)
        serviceScope.launch {
            _uiState.update { it.copy(isRefreshing = true) }
            try {
                syncLibraryInternal()
                withNodeRead { handle ->
                    runCatching { TriangleNative.nativeRefreshDiscovery(handle) }
                }
                pollOnce()
            } finally {
                _uiState.update { it.copy(isRefreshing = false) }
            }
        }
    }

    private fun startNodeInternal() {
        nodeRwLock.write {
            if (nodeHandle != 0L) return
            val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            val nodeId = prefs.getString(KEY_NODE_ID, null)?.takeIf { it.isNotBlank() }
                ?: UUID.randomUUID().toString().also {
                    prefs.edit().putString(KEY_NODE_ID, it).apply()
                }
            val deviceName = prefs.getString(KEY_DEVICE_NAME, null)?.takeIf { it.isNotBlank() }
                ?: Build.MODEL.ifBlank { "Android Node" }.also {
                    prefs.edit().putString(KEY_DEVICE_NAME, it).apply()
                }
            val ramBufferMb = prefs.getInt(KEY_RAM_BUFFER_MB, DEFAULT_RAM_BUFFER_MB)
                .coerceAtLeast(MIN_RAM_BUFFER_MB)
            val ramCapacityBytes = ramBufferMb.toLong() * 1024L * 1024L

            val config = NodeConfigDto(
                nodeId = nodeId,
                deviceName = deviceName,
                maxRamBufferBytes = ramCapacityBytes,
                sharingEnabled = _uiState.value.sharingEnabled,
            )

            runCatching {
                val handle = TriangleNative.nativeStart(config.toJson())
                nodeHandle = handle
                val info = NodeInfo.fromJson(TriangleNative.nativeNodeInfo(handle))
                telemetryForwarder.updateIdentity(info.nodeId, info.deviceName)
                telemetryForwarder.record(
                    level = "info",
                    subsystem = "system",
                    message = "Android node started",
                    details = mapOf(
                        "catalog_port" to info.catalogPort.toString(),
                        "bt_port" to info.btListenPort.toString(),
                        "sharing" to info.sharingEnabled.toString(),
                    ),
                )
                _uiState.update {
                    it.copy(
                        isRunning = true,
                        nodeInfo = info,
                        deviceName = info.deviceName,
                        sharingEnabled = info.sharingEnabled,
                        ramBufferMb = ramBufferMb,
                        ramCapacityBytes = ramCapacityBytes,
                    )
                }
            }.onFailure { err ->
                telemetryForwarder.record(
                    level = "error",
                    subsystem = "system",
                    message = "Failed to start Android TriangleNode: ${err.message}",
                )
                _uiState.update {
                    it.copy(
                        isRunning = false,
                    )
                }
            }
        }
    }

    private fun startPolling() {
        pollJob?.cancel()
        pollJob = serviceScope.launch {
            while (isActive) {
                pollOnce()
                withTimeoutOrNull(POLL_INTERVAL_MS) {
                    pollWake.receive()
                }
            }
        }
    }

    private suspend fun pollOnce() {
        if (!pollMutex.tryLock()) return
        try {
            ensureLocksHeld()

            val peersAndCatalog = withNodeRead { handle ->
                val peers = runCatching {
                    PeerInfo.listFromJson(TriangleNative.nativeDiscoveredPeers(handle))
                }.getOrDefault(emptyList())
                val localCatalog = runCatching {
                    MediaItem.listFromJson(TriangleNative.nativeLocalCatalog(handle))
                }.getOrDefault(emptyList())
                val hqUrls = runCatching {
                    val arr = org.json.JSONArray(TriangleNative.nativeHqTelemetryUrls(handle))
                    List(arr.length()) { idx -> arr.getString(idx) }
                }.getOrDefault(emptyList())
                Triple(peers, localCatalog, hqUrls)
            } ?: return

            val (peers, localCatalog, hqUrls) = peersAndCatalog
            telemetryForwarder.updateHqEndpoints(hqUrls)
            val currentPeerIds = peers.map { it.nodeId }.toSet()
            val prevPeerIds = lastKnownPeerIds
            if (currentPeerIds != prevPeerIds) {
                for (peer in peers) {
                    if (peer.nodeId !in prevPeerIds) {
                        telemetryForwarder.record(
                            level = "info",
                            subsystem = "peer",
                            message = "Discovered LAN peer ${peer.deviceName}",
                            details = mapOf(
                                "peer_node_id" to peer.nodeId,
                                "peer_name" to peer.deviceName,
                                "peer_ip" to peer.host,
                                "catalog_port" to peer.catalogPort.toString(),
                            ),
                        )
                    }
                }
                for (goneId in prevPeerIds) {
                    if (goneId !in currentPeerIds) {
                        telemetryForwarder.record(
                            level = "info",
                            subsystem = "peer",
                            message = "Peer disconnected from LAN view",
                            details = mapOf("peer_node_id" to goneId),
                        )
                    }
                }
                lastKnownPeerIds = currentPeerIds
            }
            val activeStream = _uiState.value.activeStream
            val isPlayingStream = activeStream != null

            if (peers.isEmpty() && !isPlayingStream) {
                zeroPeerPolls += 1
                if (zeroPeerPolls == 1 || zeroPeerPolls % 3 == 0) {
                    withNodeRead { handle ->
                        runCatching { TriangleNative.nativeRefreshDiscovery(handle) }
                    }
                }
            } else if (peers.isNotEmpty()) {
                zeroPeerPolls = 0
            }

            val activeIds = peers.map { it.nodeId }.toSet()
            peerCatalogGrace.keys.retainAll { it in activeIds }

            val feed: List<FeedEntry>? = if (isPlayingStream) {
                // Pause background /catalog HTTP polling while VideoPlayerSheet is open.
                null
            } else {
                val selectedPeerId = _uiState.value.selectedPeerId
                val targetPeers = if (selectedPeerId != null) {
                    peers.filter { it.nodeId == selectedPeerId }
                } else {
                    peers
                }

                val peerCatalogResults = coroutineScope {
                    targetPeers.map { peer ->
                        async(Dispatchers.IO) {
                            val fetched = withNodeRead { handle ->
                                runCatching {
                                    MediaItem.listFromJson(
                                        TriangleNative.nativeFetchPeerCatalog(handle, peer.nodeId),
                                    )
                                }
                            }?.getOrNull()
                            peer to fetched
                        }
                    }.awaitAll()
                }

                val built = mutableListOf<FeedEntry>()
                for ((peer, fetchedItems) in peerCatalogResults) {
                    val items = if (fetchedItems != null) {
                        peerCatalogGrace[peer.nodeId] = fetchedItems to 0
                        fetchedItems
                    } else {
                        val prev = peerCatalogGrace[peer.nodeId]
                        if (prev != null && prev.second < 2) {
                            peerCatalogGrace[peer.nodeId] = prev.first to (prev.second + 1)
                            prev.first
                        } else {
                            peerCatalogGrace.remove(peer.nodeId)
                            emptyList()
                        }
                    }
                    for (item in items) {
                        built.add(
                            FeedEntry(
                                item = item,
                                peerNodeId = peer.nodeId,
                                peerName = peer.deviceName,
                            ),
                        )
                    }
                }
                built
            }

            val activeInfohash = activeStream?.item?.infohash
            var cachedBytes = 0L
            var capacityBytes = _uiState.value.ramCapacityBytes
            if (activeInfohash != null) {
                withNodeRead { handle ->
                    runCatching {
                        val stats = com.triangle.app.ffi.SwarmStats.fromJson(
                            TriangleNative.nativeSwarmStats(handle, activeInfohash),
                        )
                        cachedBytes = stats.ramCachedBytes
                        capacityBytes = stats.ramCapacityBytes
                    }
                }
            }

            _uiState.update {
                it.copy(
                    peers = peers,
                    localCatalog = localCatalog,
                    feedEntries = feed ?: it.feedEntries,
                    ramCachedBytes = cachedBytes,
                    ramCapacityBytes = capacityBytes,
                )
            }
        } finally {
            pollMutex.unlock()
        }
    }

    private fun resolveUriMetadata(uri: Uri): Pair<String, String?> {
        var displayName = uri.lastPathSegment ?: "media"
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) {
                    val name = cursor.getString(idx)
                    if (!name.isNullOrBlank()) {
                        displayName = name
                    }
                }
            }
        }
        val mime = contentResolver.getType(uri)
        return displayName to mime
    }

    private fun closeAllFds() {
        for ((_, pfd) in sharedFds) {
            runCatching { pfd.close() }
        }
        sharedFds.clear()
    }

    @SuppressLint("WakelockTimeout")
    @Suppress("DEPRECATION")
    private fun acquireLocks() {
        synchronized(lockSync) {
            runCatching {
                val pm = applicationContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
                if (wakeLock == null) {
                    wakeLock = pm?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Triangle:ServerWakeLock")?.apply {
                        setReferenceCounted(false)
                    }
                }
                wakeLock?.let { lock ->
                    if (!lock.isHeld) {
                        lock.acquire()
                    }
                }
            }

            runCatching {
                val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                if (multicastLock == null) {
                    multicastLock = wifi?.createMulticastLock("TriangleMulticastLock")?.apply {
                        setReferenceCounted(false)
                    }
                }
                multicastLock?.let { lock ->
                    if (!lock.isHeld) {
                        lock.acquire()
                    }
                }

                if (wifiLock == null) {
                    val wifiMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                    } else {
                        WifiManager.WIFI_MODE_FULL_HIGH_PERF
                    }
                    wifiLock = wifi?.createWifiLock(wifiMode, "Triangle:WifiLock")?.apply {
                        setReferenceCounted(false)
                    }
                }
                wifiLock?.let { lock ->
                    if (!lock.isHeld) {
                        lock.acquire()
                    }
                }
            }
        }
    }

    private fun ensureLocksHeld() {
        synchronized(lockSync) {
            if (wakeLock?.isHeld != true || wifiLock?.isHeld != true || multicastLock?.isHeld != true) {
                acquireLocks()
            }
        }
    }

    private fun releaseLocks() {
        synchronized(lockSync) {
            runCatching {
                multicastLock?.let { lock ->
                    if (lock.isHeld) {
                        lock.release()
                    }
                }
                multicastLock = null
            }
            runCatching {
                wifiLock?.let { lock ->
                    if (lock.isHeld) {
                        lock.release()
                    }
                }
                wifiLock = null
            }
            runCatching {
                wakeLock?.let { lock ->
                    if (lock.isHeld) {
                        lock.release()
                    }
                }
                wakeLock = null
            }
        }
    }

    private fun registerWifiCallback() {
        runCatching {
            val cm = applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
                ?: return
            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .build()
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    ensureLocksHeld()
                    telemetryForwarder.record("info", "net", "Wi-Fi network connected")
                    serviceScope.launch {
                        ensureNodeStartedAndPolling()
                    }
                    refreshNow()
                }

                override fun onLinkPropertiesChanged(
                    network: Network,
                    linkProperties: android.net.LinkProperties,
                ) {
                    ensureLocksHeld()
                    refreshNow()
                }

                override fun onCapabilitiesChanged(
                    network: Network,
                    networkCapabilities: NetworkCapabilities,
                ) {
                    if (networkCapabilities.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
                        ensureLocksHeld()
                    }
                }

                override fun onLost(network: Network) {
                    // Keep TriangleNode and locks active through transient screen-off Wi-Fi hiccups.
                    ensureLocksHeld()
                    telemetryForwarder.record("warn", "net", "Wi-Fi network lost; keeping node active")
                    Log.i(TAG, "Wi-Fi momentarily lost; retaining node and power/Wi-Fi locks")
                }
            }
            cm.registerNetworkCallback(request, callback)
            networkCallback = callback
        }.onFailure { err ->
            Log.w(TAG, "Failed to register Wi-Fi NetworkCallback: ${err.message}")
        }
    }

    private fun unregisterWifiCallback() {
        runCatching {
            val cm = applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
                ?: return
            networkCallback?.let { cb ->
                cm.unregisterNetworkCallback(cb)
            }
            networkCallback = null
        }
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val manager = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Triangle LAN Mesh",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "Keeps Triangle LAN discovery and RAM-only P2P streaming active"
            }
            manager?.createNotificationChannel(channel)
        }
    }

    private fun startForegroundCompat() {
        val launchIntent = Intent(this, MainActivity::class.java)
        val pendingIntent = PendingIntent.getActivity(
            this,
            0,
            launchIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val stopIntent = Intent(this, TriangleService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPendingIntent = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val notification: Notification = NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("Triangle Mesh Active")
            .setContentText("LAN-only P2P discovery & RAM-only streaming")
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentIntent(pendingIntent)
            .addAction(
                android.R.drawable.ic_menu_close_clear_cancel,
                "Stop",
                stopPendingIntent,
            )
            .setOngoing(true)
            .build()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun stopForegroundCompat() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        } else {
            @Suppress("DEPRECATION")
            stopForeground(true)
        }
    }

    companion object {
        private const val TAG = "TriangleService"
        private const val CHANNEL_ID = "triangle_mesh_channel"
        private const val NOTIFICATION_ID = 1001
        private const val PREFS_NAME = "triangle_prefs"
        private const val KEY_NODE_ID = "node_id"
        private const val KEY_DEVICE_NAME = "device_name"
        private const val KEY_RAM_BUFFER_MB = "ram_buffer_mb"
        private const val KEY_PLAY_VIDEO_IN_BG = "play_video_in_background"
        private const val KEY_RUN_IN_BG = "run_in_background"
        private const val DEFAULT_RAM_BUFFER_MB = 64
        private const val MIN_RAM_BUFFER_MB = 8
        private const val POLL_INTERVAL_MS = 10_000L
        const val ACTION_STOP = "com.triangle.app.ACTION_STOP"
    }
}
