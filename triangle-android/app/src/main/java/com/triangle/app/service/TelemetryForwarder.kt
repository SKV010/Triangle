package com.triangle.app.service

import android.os.Build
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.ConnectionPool
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

/**
 * Non-blocking, bounded background telemetry batcher that ships structured Android
 * events to PC HQ's `POST /api/telemetry/logs` endpoint every ~1.5s (or immediately
 * on error), dropping silently if HQ is unreachable so media playback is never impacted.
 */
class TelemetryForwarder(
    private val nativeDrainProvider: () -> String = { "[]" },
) {

    private data class QueuedEvent(
        val timestampMs: Long,
        val level: String,
        val subsystem: String,
        val message: String,
        val details: Map<String, String>,
    )

    private val queue = Channel<QueuedEvent>(
        capacity = MAX_QUEUE_CAPACITY,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )
    private val flushWake = Channel<Unit>(
        capacity = 1,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )

    private val nodeIdRef = AtomicReference("")
    private val nodeNameRef = AtomicReference(Build.MODEL.ifBlank { "Android Node" })
    private val hqEndpointsRef = AtomicReference<List<String>>(emptyList())

    private val client: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(1_500, TimeUnit.MILLISECONDS)
        .writeTimeout(2_000, TimeUnit.MILLISECONDS)
        .readTimeout(2_000, TimeUnit.MILLISECONDS)
        .callTimeout(2_500, TimeUnit.MILLISECONDS)
        .connectionPool(ConnectionPool(2, 30, TimeUnit.SECONDS))
        .retryOnConnectionFailure(false)
        .build()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var flushJob: Job? = null

    fun start() {
        if (flushJob?.isActive == true) return
        flushJob = scope.launch {
            var lastFlushAt = System.currentTimeMillis()
            while (isActive) {
                val now = System.currentTimeMillis()
                val remainingMs = (FLUSH_INTERVAL_MS - (now - lastFlushAt)).coerceAtLeast(50L)
                withTimeoutOrNull(remainingMs) {
                    flushWake.receive()
                }
                lastFlushAt = System.currentTimeMillis()
                runCatching { flushPendingBatch() }
            }
        }
    }

    fun updateIdentity(nodeId: String, nodeName: String) {
        if (nodeId.isNotBlank()) {
            nodeIdRef.set(nodeId)
        }
        if (nodeName.isNotBlank()) {
            nodeNameRef.set(nodeName)
        }
    }

    fun updateHqEndpoints(urls: List<String>) {
        hqEndpointsRef.set(urls.distinct())
    }

    fun record(
        level: String,
        subsystem: String,
        message: String,
        details: Map<String, String> = emptyMap(),
    ) {
        val normLevel = level.trim().lowercase().ifEmpty { "info" }
        val event = QueuedEvent(
            timestampMs = System.currentTimeMillis(),
            level = normLevel,
            subsystem = subsystem.trim().lowercase().ifEmpty { "system" },
            message = message,
            details = details,
        )
        queue.trySend(event)
        if (normLevel == "error") {
            flushWake.trySend(Unit)
        }
    }

    private fun flushPendingBatch() {
        val endpoints = hqEndpointsRef.get()
        if (endpoints.isEmpty()) {
            // Drain queue silently when no PC HQ is present on LAN to avoid stale buildup.
            while (queue.tryReceive().isSuccess) {
                // drop
            }
            runCatching { nativeDrainProvider() }
            return
        }

        val batch = ArrayList<QueuedEvent>(MAX_BATCH_SIZE)
        while (batch.size < MAX_BATCH_SIZE) {
            val item = queue.tryReceive().getOrNull() ?: break
            batch.add(item)
        }
        val nativeRawJson = runCatching { nativeDrainProvider() }.getOrDefault("[]")
        val nativeEvents = runCatching { JSONArray(nativeRawJson) }.getOrNull()
        val nativeCount = nativeEvents?.length() ?: 0
        if (batch.isEmpty() && nativeCount == 0) return

        val nodeId = nodeIdRef.get()
        val nodeName = nodeNameRef.get()
        val arr = JSONArray()
        for (ev in batch) {
            val obj = JSONObject().apply {
                put("id", 0)
                put("timestamp_ms", ev.timestampMs)
                put("node_id", nodeId)
                put("node_name", nodeName)
                put("platform", "android")
                put("level", ev.level)
                put("subsystem", ev.subsystem)
                put("message", ev.message)
                val detailsObj = JSONObject()
                for ((k, v) in ev.details) {
                    detailsObj.put(k, v)
                }
                put("details", detailsObj)
            }
            arr.put(obj)
        }
        if (nativeEvents != null) {
            for (i in 0 until nativeEvents.length()) {
                nativeEvents.optJSONObject(i)?.let { arr.put(it) }
            }
        }

        val payload = arr.toString().toRequestBody(JSON_MEDIA_TYPE)
        for (baseUrl in endpoints) {
            val trimmed = baseUrl.trimEnd('/')
            if (trimmed.isEmpty()) continue
            val req = Request.Builder()
                .url("$trimmed/api/telemetry/logs")
                .post(payload)
                .build()
            runCatching {
                client.newCall(req).execute().use { resp ->
                    if (resp.isSuccessful) {
                        return
                    }
                }
            }
        }
    }

    fun shutdown() {
        flushJob?.cancel()
        scope.cancel()
        runCatching {
            client.dispatcher.executorService.shutdown()
            client.connectionPool.evictAll()
        }
    }

    companion object {
        private const val MAX_QUEUE_CAPACITY = 512
        private const val MAX_BATCH_SIZE = 128
        private const val FLUSH_INTERVAL_MS = 1_500L
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}
