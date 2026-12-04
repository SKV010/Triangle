package com.triangle.app.duration

import android.content.Context
import android.media.MediaMetadataRetriever
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import com.triangle.app.ffi.MediaItem
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Standalone, single-purpose video duration resolver with `durations.json` disk persistence.
 */
object DurationManager {
    private const val CACHE_FILE_NAME = "durations.json"

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val ioDispatcher = Dispatchers.IO.limitedParallelism(6)
    private val scope = CoroutineScope(SupervisorJob() + ioDispatcher)

    private val cache = ConcurrentHashMap<String, Long>()
    private val inFlight = ConcurrentHashMap<String, Deferred<Long?>>()
    private val diskLock = Any()

    @Volatile
    private var diskLoaded = false

    var version by mutableIntStateOf(0)
        private set

    fun getCached(context: Context, infohash: String): Long? {
        val key = normalizeKey(infohash)
        if (key.isEmpty()) return null
        ensureLoaded(context.applicationContext)
        return cache[key]?.takeIf { it > 0L }
    }

    suspend fun resolve(
        context: Context,
        item: MediaItem,
        localUri: Uri?,
        remoteRawUrl: String?,
        onLocalDurationResolved: ((String, Long) -> Unit)? = null,
    ): Long? {
        val key = normalizeKey(item.infohash)
        if (key.isEmpty()) return null
        val appContext = context.applicationContext

        // 1. Catalog-provided duration (0 ms, zero network I/O)
        val catalogDur = item.durationSecs?.takeIf { it > 0L }
        if (catalogDur != null) {
            if (cache[key] != catalogDur) {
                cache[key] = catalogDur
                withContext(ioDispatcher) { persistDiskCache(appContext) }
                version++
            }
            return catalogDur
        }

        // 2. In-memory / durations.json disk cache
        withContext(ioDispatcher) { ensureLoaded(appContext) }
        cache[key]?.takeIf { it > 0L }?.let { return it }

        if (localUri == null && remoteRawUrl.isNullOrBlank()) return null

        // 3 & 4. MediaMetadataRetriever probe with ConcurrentHashMap in-flight deduplication
        val deferred = inFlight.computeIfAbsent(key) {
            scope.async {
                try {
                    val secs = extractDurationSecs(appContext, localUri, remoteRawUrl)
                    if (secs != null && secs > 0L) {
                        cache[key] = secs
                        persistDiskCache(appContext)
                        version++
                        if (localUri != null) {
                            onLocalDurationResolved?.invoke(item.infohash, secs)
                        }
                        secs
                    } else {
                        null
                    }
                } finally {
                    inFlight.remove(key)
                }
            }
        }
        return deferred.await()
    }

    private fun extractDurationSecs(
        context: Context,
        localUri: Uri?,
        remoteRawUrl: String?,
    ): Long? {
        val retriever = MediaMetadataRetriever()
        return try {
            if (localUri != null) {
                retriever.setDataSource(context, localUri)
            } else {
                val url = remoteRawUrl?.takeIf { it.isNotBlank() } ?: return null
                retriever.setDataSource(url, emptyMap())
            }
            val rawMs = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
                ?.trim()
                ?.toLongOrNull()
                ?: return null
            if (rawMs <= 0L) return null
            val rounded = (rawMs + 500L) / 1000L
            rounded.coerceAtLeast(1L)
        } catch (_: Throwable) {
            null
        } finally {
            runCatching { retriever.release() }
        }
    }

    private fun ensureLoaded(appContext: Context) {
        if (diskLoaded) return
        synchronized(diskLock) {
            if (diskLoaded) return
            val file = File(appContext.filesDir, CACHE_FILE_NAME)
            if (file.isFile) {
                runCatching {
                    val obj = JSONObject(file.readText())
                    val keys = obj.keys()
                    while (keys.hasNext()) {
                        val k = normalizeKey(keys.next())
                        val v = obj.optLong(k, 0L)
                        if (k.isNotEmpty() && v > 0L) {
                            cache[k] = v
                        }
                    }
                }
            }
            diskLoaded = true
        }
    }

    private fun persistDiskCache(appContext: Context) {
        synchronized(diskLock) {
            runCatching {
                val obj = JSONObject()
                for ((k, v) in cache) {
                    if (v > 0L) {
                        obj.put(k, v)
                    }
                }
                val target = File(appContext.filesDir, CACHE_FILE_NAME)
                val tmp = File(appContext.filesDir, "$CACHE_FILE_NAME.tmp")
                tmp.writeText(obj.toString())
                if (!tmp.renameTo(target)) {
                    target.writeText(obj.toString())
                    tmp.delete()
                }
            }
        }
    }

    private fun normalizeKey(infohash: String): String =
        infohash.trim().lowercase(Locale.US)
}
