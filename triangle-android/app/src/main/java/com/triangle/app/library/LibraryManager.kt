package com.triangle.app.library

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import com.triangle.app.ffi.VideoFormats
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.Locale

data class LibraryFolder(
    val treeUri: String,
    val displayName: String,
    val addedAtMs: Long,
    val videoCount: Int = 0,
)

data class LibrarySyncSummary(
    val activeAssets: Int,
    val folders: Int,
    val latencyMs: Long,
    val sharedAdded: Int,
    val unshared: Int,
)

interface LibraryNodeBridge {
    fun isNodeRunning(): Boolean
    suspend fun localCatalogInfohashes(): Set<String>
    suspend fun shareDocument(uri: Uri, displayName: String, mimeType: String): String?
    suspend fun unshareInfohash(infohash: String)
}

private data class TrackedLibraryItem(
    val documentUri: String,
    val treeUri: String,
    val infohash: String,
    val displayName: String,
    val mimeType: String,
    val size: Long,
    val lastModified: Long,
)

private data class DiscoveredFile(
    val documentUri: String,
    val treeUri: String,
    val displayName: String,
    val mimeType: String,
    val size: Long,
    val lastModified: Long,
)

private data class LibraryStoreState(
    val folders: MutableList<LibraryFolder> = mutableListOf(),
    val items: MutableList<TrackedLibraryItem> = mutableListOf(),
)

class LibraryManager(
    private val context: Context,
    private val onTelemetry: (level: String, subsystem: String, message: String, details: Map<String, String>) -> Unit,
) {
    private val syncMutex = Mutex()
    private val storeFile = File(context.filesDir, STORE_FILE_NAME)
    private var storeState = LibraryStoreState()

    private val _folders = MutableStateFlow<List<LibraryFolder>>(emptyList())
    val folders: StateFlow<List<LibraryFolder>> = _folders.asStateFlow()

    init {
        loadFromDisk()
    }

    suspend fun addFolder(treeUri: Uri, bridge: LibraryNodeBridge): LibrarySyncSummary? {
        try {
            context.contentResolver.takePersistableUriPermission(
                treeUri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION,
            )
        } catch (e: SecurityException) {
            onTelemetry(
                "warn",
                "library",
                "Failed to persist read permission for library folder: ${e.message}",
                mapOf("tree_uri" to treeUri.toString()),
            )
        } catch (e: Exception) {
            onTelemetry(
                "warn",
                "library",
                "Unexpected error taking folder permission: ${e.message}",
                mapOf("tree_uri" to treeUri.toString()),
            )
        }

        val treeUriStr = treeUri.toString()
        val displayName = resolveFolderDisplayName(treeUri)

        syncMutex.withLock {
            if (storeState.folders.none { it.treeUri == treeUriStr }) {
                storeState.folders.add(
                    LibraryFolder(
                        treeUri = treeUriStr,
                        displayName = displayName,
                        addedAtMs = System.currentTimeMillis(),
                        videoCount = 0,
                    ),
                )
                saveToDiskLocked()
                _folders.value = storeState.folders.toList()
            }
        }

        return syncLibrary(bridge)
    }

    suspend fun removeFolder(treeUriStr: String, bridge: LibraryNodeBridge) {
        val infohashesToUnshare = mutableListOf<String>()
        var removedName: String? = null

        syncMutex.withLock {
            val folderIdx = storeState.folders.indexOfFirst { it.treeUri == treeUriStr }
            if (folderIdx < 0) return

            removedName = storeState.folders[folderIdx].displayName
            storeState.folders.removeAt(folderIdx)

            val removedItems = storeState.items.filter { it.treeUri == treeUriStr }
            storeState.items.removeAll { it.treeUri == treeUriStr }

            val remainingInfohashes = storeState.items
                .mapTo(HashSet()) { it.infohash.lowercase(Locale.US) }

            for (item in removedItems) {
                val hash = item.infohash.lowercase(Locale.US)
                if (hash !in remainingInfohashes && hash !in infohashesToUnshare) {
                    infohashesToUnshare.add(hash)
                }
            }

            recomputeFolderCountsLocked()
            saveToDiskLocked()
            _folders.value = storeState.folders.toList()

            if (storeState.folders.none { it.treeUri == treeUriStr }) {
                runCatching {
                    context.contentResolver.releasePersistableUriPermission(
                        Uri.parse(treeUriStr),
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                }
            }
        }

        if (bridge.isNodeRunning()) {
            for (hash in infohashesToUnshare) {
                bridge.unshareInfohash(hash)
            }
        }

        onTelemetry(
            "info",
            "library",
            "Unmounted library folder",
            mapOf(
                "folder" to (removedName ?: treeUriStr),
                "unshared" to infohashesToUnshare.size.toString(),
            ),
        )
    }

    suspend fun syncLibrary(bridge: LibraryNodeBridge): LibrarySyncSummary? {
        return syncMutex.withLock {
            if (!bridge.isNodeRunning()) return@withLock null

            val startMs = SystemClock.elapsedRealtime()
            val foldersSnapshot = storeState.folders.toList()
            val activeInfohashes = bridge.localCatalogInfohashes()
                .mapTo(HashSet()) { it.lowercase(Locale.US) }

            val discoveredFiles = mutableListOf<DiscoveredFile>()
            val discoveredByKey = LinkedHashMap<Pair<String, String>, DiscoveredFile>()

            for (folder in foldersSnapshot) {
                val scanned = scanFolderTree(folder)
                for (file in scanned) {
                    val key = file.documentUri to file.treeUri
                    if (discoveredByKey.putIfAbsent(key, file) == null) {
                        discoveredFiles.add(file)
                    }
                }
            }

            val existingByKey = storeState.items.associateBy { it.documentUri to it.treeUri }
            val nextItems = mutableListOf<TrackedLibraryItem>()
            val candidateUnshares = LinkedHashSet<String>()

            // Keep unchanged items that are still active in TriangleNode
            for (existing in storeState.items) {
                val key = existing.documentUri to existing.treeUri
                val current = discoveredByKey[key]
                val hashLower = existing.infohash.lowercase(Locale.US)
                val unchanged = current != null &&
                    current.size == existing.size &&
                    current.lastModified == existing.lastModified &&
                    hashLower in activeInfohashes

                if (unchanged) {
                    nextItems.add(existing)
                } else {
                    candidateUnshares.add(hashLower)
                }
            }

            val keptKeys = nextItems.mapTo(HashSet()) { it.documentUri to it.treeUri }
            var sharedAdded = 0

            for (file in discoveredFiles) {
                val key = file.documentUri to file.treeUri
                if (key in keptKeys) continue

                val existingHash = existingByKey[key]?.infohash?.lowercase(Locale.US)
                val infohash = bridge.shareDocument(
                    Uri.parse(file.documentUri),
                    file.displayName,
                    file.mimeType,
                )
                if (!infohash.isNullOrBlank()) {
                    val normHash = infohash.lowercase(Locale.US)
                    nextItems.add(
                        TrackedLibraryItem(
                            documentUri = file.documentUri,
                            treeUri = file.treeUri,
                            infohash = normHash,
                            displayName = file.displayName,
                            mimeType = file.mimeType,
                            size = file.size,
                            lastModified = file.lastModified,
                        ),
                    )
                    keptKeys.add(key)
                    if (existingHash != normHash) {
                        sharedAdded++
                    }
                }
            }

            val activeNextHashes = nextItems.mapTo(HashSet()) { it.infohash.lowercase(Locale.US) }
            var unsharedCount = 0
            for (hash in candidateUnshares) {
                if (hash !in activeNextHashes && hash in activeInfohashes) {
                    bridge.unshareInfohash(hash)
                    unsharedCount++
                }
            }

            storeState.items.clear()
            storeState.items.addAll(nextItems)
            recomputeFolderCountsLocked()
            saveToDiskLocked()
            _folders.value = storeState.folders.toList()

            val latencyMs = (SystemClock.elapsedRealtime() - startMs).coerceAtLeast(0L)
            val summary = LibrarySyncSummary(
                activeAssets = nextItems.size,
                folders = storeState.folders.size,
                latencyMs = latencyMs,
                sharedAdded = sharedAdded,
                unshared = unsharedCount,
            )

            onTelemetry(
                "info",
                "library",
                "library folder sync completed",
                mapOf(
                    "active_assets" to summary.activeAssets.toString(),
                    "folders" to summary.folders.toString(),
                    "latency_ms" to summary.latencyMs.toString(),
                    "shared_added" to summary.sharedAdded.toString(),
                    "unshared" to summary.unshared.toString(),
                ),
            )

            summary
        }
    }

    private fun scanFolderTree(folder: LibraryFolder): List<DiscoveredFile> {
        val treeUri = runCatching { Uri.parse(folder.treeUri) }.getOrNull() ?: return emptyList()
        val rootDocId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull()
        if (rootDocId.isNullOrBlank()) {
            onTelemetry(
                "warn",
                "library",
                "Invalid library folder tree URI",
                mapOf("folder" to folder.displayName, "tree_uri" to folder.treeUri),
            )
            return emptyList()
        }

        val discovered = mutableListOf<DiscoveredFile>()
        val queue = ArrayDeque<String>()
        val visitedDirs = HashSet<String>()
        queue.addLast(rootDocId)
        visitedDirs.add(rootDocId)

        while (queue.isNotEmpty()) {
            val currentDocId = queue.removeFirst()
            val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, currentDocId)
            try {
                context.contentResolver.query(childrenUri, SCAN_PROJECTION, null, null, null)?.use { cursor ->
                    val idIdx = cursor.getColumnIndex(Document.COLUMN_DOCUMENT_ID)
                    val nameIdx = cursor.getColumnIndex(Document.COLUMN_DISPLAY_NAME)
                    val mimeIdx = cursor.getColumnIndex(Document.COLUMN_MIME_TYPE)
                    val sizeIdx = cursor.getColumnIndex(Document.COLUMN_SIZE)
                    val modIdx = cursor.getColumnIndex(Document.COLUMN_LAST_MODIFIED)

                    while (cursor.moveToNext()) {
                        val docId = if (idIdx >= 0) cursor.getString(idIdx) else null
                        if (docId.isNullOrBlank()) continue
                        val displayName = if (nameIdx >= 0) cursor.getString(nameIdx) ?: "" else ""
                        val rawMime = if (mimeIdx >= 0) cursor.getString(mimeIdx) else null

                        if (rawMime == Document.MIME_TYPE_DIR) {
                            if (visitedDirs.add(docId)) {
                                queue.addLast(docId)
                            }
                            continue
                        }

                        if (!isStrictSupportedVideo(displayName, rawMime)) continue

                        val size = if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) cursor.getLong(sizeIdx) else -1L
                        val lastModified = if (modIdx >= 0 && !cursor.isNull(modIdx)) cursor.getLong(modIdx) else 0L
                        val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
                        val resolvedMime = VideoFormats.resolveMimeType(displayName, rawMime)

                        discovered.add(
                            DiscoveredFile(
                                documentUri = docUri.toString(),
                                treeUri = folder.treeUri,
                                displayName = displayName,
                                mimeType = resolvedMime,
                                size = size,
                                lastModified = lastModified,
                            ),
                        )
                    }
                }
            } catch (e: SecurityException) {
                onTelemetry(
                    "warn",
                    "library",
                    "Library folder permission revoked or unreadable: ${folder.displayName}",
                    mapOf(
                        "folder" to folder.displayName,
                        "tree_uri" to folder.treeUri,
                        "doc_id" to currentDocId,
                        "error" to (e.message ?: "SecurityException"),
                    ),
                )
                if (currentDocId == rootDocId) {
                    return emptyList()
                }
            } catch (e: Exception) {
                onTelemetry(
                    "error",
                    "library",
                    "Failed scanning library folder ${folder.displayName}: ${e.message}",
                    mapOf(
                        "folder" to folder.displayName,
                        "tree_uri" to folder.treeUri,
                        "doc_id" to currentDocId,
                    ),
                )
                if (currentDocId == rootDocId) {
                    return emptyList()
                }
            }
        }

        return discovered
    }

    private fun isStrictSupportedVideo(displayName: String, rawMime: String?): Boolean {
        val ext = displayName.substringAfterLast('.', "").trim().lowercase(Locale.US)
        if (ext.isEmpty() || ext !in VideoFormats.SUPPORTED_EXTENSIONS) return false
        return VideoFormats.isSupportedShareCandidate(displayName, rawMime)
    }

    private fun resolveFolderDisplayName(treeUri: Uri): String {
        runCatching {
            val rootDocId = DocumentsContract.getTreeDocumentId(treeUri)
            val rootDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, rootDocId)
            context.contentResolver.query(
                rootDocUri,
                arrayOf(Document.COLUMN_DISPLAY_NAME),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(Document.COLUMN_DISPLAY_NAME)
                    if (idx >= 0) {
                        val name = cursor.getString(idx)
                        if (!name.isNullOrBlank()) return name
                    }
                }
            }
        }
        val segment = treeUri.lastPathSegment ?: return "Folder"
        val afterColon = segment.substringAfterLast(':')
        val leaf = afterColon.substringAfterLast('/').trim()
        return leaf.ifBlank { "Folder" }
    }

    private fun recomputeFolderCountsLocked() {
        val countsByTree = HashMap<String, Int>()
        for (item in storeState.items) {
            countsByTree[item.treeUri] = (countsByTree[item.treeUri] ?: 0) + 1
        }
        for (i in storeState.folders.indices) {
            val folder = storeState.folders[i]
            storeState.folders[i] = folder.copy(videoCount = countsByTree[folder.treeUri] ?: 0)
        }
    }

    private fun loadFromDisk() {
        if (!storeFile.exists()) return
        runCatching {
            val json = JSONObject(storeFile.readText())
            val foldersArr = json.optJSONArray("folders") ?: JSONArray()
            val loadedFolders = mutableListOf<LibraryFolder>()
            for (i in 0 until foldersArr.length()) {
                val obj = foldersArr.optJSONObject(i) ?: continue
                val treeUri = obj.optString("treeUri")
                if (treeUri.isBlank()) continue
                loadedFolders.add(
                    LibraryFolder(
                        treeUri = treeUri,
                        displayName = obj.optString("displayName", "Folder"),
                        addedAtMs = obj.optLong("addedAtMs", 0L),
                        videoCount = obj.optInt("videoCount", 0),
                    ),
                )
            }

            val itemsArr = json.optJSONArray("items") ?: JSONArray()
            val loadedItems = mutableListOf<TrackedLibraryItem>()
            for (i in 0 until itemsArr.length()) {
                val obj = itemsArr.optJSONObject(i) ?: continue
                val docUri = obj.optString("documentUri")
                val treeUri = obj.optString("treeUri")
                val infohash = obj.optString("infohash")
                if (docUri.isBlank() || treeUri.isBlank() || infohash.isBlank()) continue
                loadedItems.add(
                    TrackedLibraryItem(
                        documentUri = docUri,
                        treeUri = treeUri,
                        infohash = infohash,
                        displayName = obj.optString("displayName", "media"),
                        mimeType = obj.optString("mimeType", "video/mp4"),
                        size = obj.optLong("size", -1L),
                        lastModified = obj.optLong("lastModified", 0L),
                    ),
                )
            }

            storeState = LibraryStoreState(folders = loadedFolders, items = loadedItems)
            recomputeFolderCountsLocked()
            _folders.value = storeState.folders.toList()
        }.onFailure { err ->
            onTelemetry(
                "error",
                "library",
                "Failed to load library.json: ${err.message}",
                emptyMap(),
            )
        }
    }

    private fun saveToDiskLocked() {
        runCatching {
            val root = JSONObject()
            val foldersArr = JSONArray()
            for (folder in storeState.folders) {
                foldersArr.put(
                    JSONObject().apply {
                        put("treeUri", folder.treeUri)
                        put("displayName", folder.displayName)
                        put("addedAtMs", folder.addedAtMs)
                        put("videoCount", folder.videoCount)
                    },
                )
            }
            val itemsArr = JSONArray()
            for (item in storeState.items) {
                itemsArr.put(
                    JSONObject().apply {
                        put("documentUri", item.documentUri)
                        put("treeUri", item.treeUri)
                        put("infohash", item.infohash)
                        put("displayName", item.displayName)
                        put("mimeType", item.mimeType)
                        put("size", item.size)
                        put("lastModified", item.lastModified)
                    },
                )
            }
            root.put("folders", foldersArr)
            root.put("items", itemsArr)

            val tmpFile = File(context.filesDir, "$STORE_FILE_NAME.tmp")
            tmpFile.writeText(root.toString())
            if (!tmpFile.renameTo(storeFile)) {
                storeFile.writeText(root.toString())
                runCatching { tmpFile.delete() }
            }
        }.onFailure { err ->
            onTelemetry(
                "error",
                "library",
                "Failed to persist library.json: ${err.message}",
                emptyMap(),
            )
        }
    }

    companion object {
        private const val STORE_FILE_NAME = "library.json"

        private val SCAN_PROJECTION = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_SIZE,
            Document.COLUMN_LAST_MODIFIED,
        )
    }
}
