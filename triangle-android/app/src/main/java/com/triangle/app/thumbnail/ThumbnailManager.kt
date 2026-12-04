package com.triangle.app.thumbnail

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.util.LruCache
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

object ThumbnailManager {
    private const val MAX_CACHE_BYTES = 32 * 1024 * 1024
    private const val TARGET_WIDTH = 360
    private const val TARGET_HEIGHT = 202
    private const val JPEG_QUALITY = 80
    private const val DISK_CACHE_DIR = "thumbnails"

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val ioDispatcher = Dispatchers.IO.limitedParallelism(6)

    private val scope = CoroutineScope(SupervisorJob() + ioDispatcher)

    private val cache = object : LruCache<String, Bitmap>(MAX_CACHE_BYTES) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            value.allocationByteCount.coerceAtLeast(1)
    }

    private val inFlight = ConcurrentHashMap<String, Deferred<Bitmap?>>()
    private val waiterCounts = ConcurrentHashMap<String, AtomicInteger>()

    var retryVersion by mutableIntStateOf(0)
        private set

    fun getCached(infohash: String): Bitmap? {
        val key = normalizeKey(infohash)
        if (key.isEmpty()) return null
        return cache.get(key)?.takeUnless { it.isRecycled }
    }

    suspend fun load(
        context: Context,
        infohash: String,
        localUri: Uri?,
        remoteRawUrl: String?,
    ): Bitmap? {
        val key = normalizeKey(infohash)
        if (key.isEmpty()) return null

        // 1. Memory LruCache (0 ms)
        getCached(key)?.let { return it }

        val appContext = context.applicationContext

        // 2. Persistent disk cache (<5 ms, zero network I/O)
        val diskHit = withContext(ioDispatcher) {
            readDiskCache(appContext, key)
        }
        if (diskHit != null) {
            cache.put(key, diskHit)
            return diskHit
        }

        if (localUri == null && remoteRawUrl.isNullOrBlank()) return null

        // 3. MediaMetadataRetriever extraction with in-flight deduplication + visible-first cancellation
        val waiters = waiterCounts.computeIfAbsent(key) { AtomicInteger(0) }
        waiters.incrementAndGet()
        val deferred = inFlight.computeIfAbsent(key) {
            scope.async {
                try {
                    extractFrame(appContext, localUri, remoteRawUrl)?.also { bmp ->
                        writeDiskCache(appContext, key, bmp)
                        cache.put(key, bmp)
                    }
                } finally {
                    inFlight.remove(key)
                }
            }
        }
        return try {
            deferred.await()
        } finally {
            if (waiters.decrementAndGet() <= 0) {
                waiterCounts.remove(key, waiters)
                if (inFlight.remove(key, deferred) && !deferred.isCompleted) {
                    deferred.cancel()
                }
            }
        }
    }

    fun refreshFailed() {
        retryVersion++
    }

    fun clear(context: Context? = null) {
        cache.evictAll()
        context?.applicationContext?.let { appCtx ->
            val dir = File(appCtx.cacheDir, DISK_CACHE_DIR)
            if (dir.exists()) {
                dir.listFiles()?.forEach { runCatching { it.delete() } }
            }
        }
        retryVersion++
    }

    private fun normalizeKey(infohash: String): String = infohash.trim().lowercase()

    private fun diskFile(context: Context, key: String): File {
        val dir = File(context.cacheDir, DISK_CACHE_DIR)
        if (!dir.exists()) {
            dir.mkdirs()
        }
        return File(dir, "$key.jpg")
    }

    private fun readDiskCache(context: Context, key: String): Bitmap? {
        val file = File(File(context.cacheDir, DISK_CACHE_DIR), "$key.jpg")
        if (!file.isFile || file.length() <= 0L) return null
        return try {
            BitmapFactory.decodeFile(file.absolutePath)?.also { bmp ->
                if (bmp.isRecycled) return null
            } ?: run {
                runCatching { file.delete() }
                null
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun writeDiskCache(context: Context, key: String, bitmap: Bitmap) {
        if (bitmap.isRecycled) return
        runCatching {
            val target = diskFile(context, key)
            val tmp = File(target.parentFile, "$key.jpg.tmp")
            FileOutputStream(tmp).use { out ->
                if (bitmap.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, out)) {
                    out.flush()
                } else {
                    tmp.delete()
                    return
                }
            }
            if (target.exists()) {
                target.delete()
            }
            if (!tmp.renameTo(target)) {
                tmp.delete()
            }
        }
    }

    private fun extractFrame(
        context: Context,
        localUri: Uri?,
        remoteRawUrl: String?,
    ): Bitmap? {
        if (localUri != null) {
            val retriever = MediaMetadataRetriever()
            return try {
                if (localUri.scheme == "file" || localUri.scheme.isNullOrEmpty()) {
                    val path = localUri.path ?: return null
                    retriever.setDataSource(path)
                } else {
                    retriever.setDataSource(context, localUri)
                }
                extractScaledFrame(retriever)
            } catch (_: Exception) {
                null
            } finally {
                runCatching { retriever.release() }
            }
        }

        val url = remoteRawUrl?.takeIf { it.isNotBlank() } ?: return null
        val retriever = MediaMetadataRetriever()
        return try {
            retriever.setDataSource(url, emptyMap())
            extractScaledFrame(retriever)
        } catch (_: Exception) {
            null
        } finally {
            runCatching { retriever.release() }
        }
    }

    private fun extractScaledFrame(retriever: MediaMetadataRetriever): Bitmap? {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            retriever.getScaledFrameAtTime(
                0L,
                MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
                TARGET_WIDTH,
                TARGET_HEIGHT,
            ) ?: retriever.getScaledFrameAtTime(
                -1L,
                MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
                TARGET_WIDTH,
                TARGET_HEIGHT,
            )
        } else {
            retriever.getFrameAtTime(
                0L,
                MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
            ) ?: retriever.getFrameAtTime(
                -1L,
                MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
            )
        }
    }
}
