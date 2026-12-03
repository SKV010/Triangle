package com.triangle.tv

import android.app.AlertDialog
import android.os.Bundle
import android.view.KeyEvent
import android.view.LayoutInflater
import android.view.View
import android.view.WindowManager
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.media3.ui.PlayerView
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import com.triangle.app.ffi.DEFAULT_TV_RAM_BYTES
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.MAX_TV_RAM_BYTES
import com.triangle.app.ffi.MediaType
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {

    private lateinit var engine: TriangleTvEngine
    private lateinit var playerController: TvPlayerController

    private lateinit var homeRoot: LinearLayout
    private lateinit var peerCountText: TextView
    private lateinit var peerStatusDot: View
    private lateinit var ramCapBadge: TextView
    private lateinit var btnRefresh: TextView
    private lateinit var btnSettings: TextView
    private lateinit var peerRecycler: RecyclerView
    private lateinit var mediaRecycler: RecyclerView
    private lateinit var emptyStateLayout: LinearLayout
    private lateinit var statusBanner: TextView

    private lateinit var peerAdapter: PeerAdapter
    private lateinit var mediaAdapter: MediaCardAdapter

    private var latestState: TvUiState = TvUiState()
    private var lastFocusedMediaKey: String? = null
    private var pendingFocusRestoreKey: String? = null
    private var initialHomeFocusDone = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        engine = TriangleTvEngine(applicationContext)

        homeRoot = findViewById(R.id.homeRoot)
        peerCountText = findViewById(R.id.peerCountText)
        peerStatusDot = findViewById(R.id.peerStatusDot)
        ramCapBadge = findViewById(R.id.ramCapBadge)
        btnRefresh = findViewById(R.id.btnRefresh)
        btnSettings = findViewById(R.id.btnSettings)
        peerRecycler = findViewById(R.id.peerRecycler)
        mediaRecycler = findViewById(R.id.mediaRecycler)
        emptyStateLayout = findViewById(R.id.emptyStateLayout)
        statusBanner = findViewById(R.id.statusBanner)

        btnRefresh.attachTvFocusScale()
        btnSettings.attachTvFocusScale()
        btnRefresh.setOnClickListener { engine.refreshNow() }
        btnSettings.setOnClickListener { showSettingsDialog() }

        peerAdapter = PeerAdapter { peerId -> engine.selectPeerFilter(peerId) }
        peerRecycler.apply {
            layoutManager = LinearLayoutManager(this@MainActivity)
            adapter = peerAdapter
            itemAnimator = null
        }

        mediaAdapter = MediaCardAdapter(
            onPlayItem = { entry -> startMediaPlayback(entry) },
            onFocusItem = { entry -> lastFocusedMediaKey = entry.stableKey },
        )
        mediaRecycler.apply {
            layoutManager = GridLayoutManager(this@MainActivity, 2)
            adapter = mediaAdapter
            itemAnimator = null
        }

        val playerRoot: View = findViewById(R.id.playerRoot)
        val playerView: PlayerView = findViewById(R.id.playerView)
        val imageView: ImageView = findViewById(R.id.imageView)
        val hudTop: LinearLayout = findViewById(R.id.playerHudTop)
        val hudBottom: LinearLayout = findViewById(R.id.playerHudBottom)
        val titleText: TextView = findViewById(R.id.playerTitleText)
        val subtitleText: TextView = findViewById(R.id.playerSubtitleText)
        val actionBadge: TextView = findViewById(R.id.playerActionBadge)
        val timeText: TextView = findViewById(R.id.playerTimeText)
        val seekProgress: ProgressBar = findViewById(R.id.playerSeekProgress)
        val loadingOverlay: LinearLayout = findViewById(R.id.playerLoadingOverlay)
        val loadingRamText: TextView = findViewById(R.id.playerLoadingRamText)
        val errorText: TextView = findViewById(R.id.playerErrorText)

        playerController = TvPlayerController(
            context = this,
            scope = lifecycleScope,
            playerRoot = playerRoot,
            playerView = playerView,
            imageView = imageView,
            hudTop = hudTop,
            hudBottom = hudBottom,
            titleText = titleText,
            subtitleText = subtitleText,
            actionBadge = actionBadge,
            timeText = timeText,
            seekProgress = seekProgress,
            loadingOverlay = loadingOverlay,
            loadingRamText = loadingRamText,
            errorText = errorText,
        )

        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                engine.uiState.collect { renderState(it) }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        engine.onForegroundStart()
    }

    override fun onStop() {
        playerController.close()
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        engine.onForegroundStop()
        super.onStop()
    }

    override fun onDestroy() {
        playerController.close()
        engine.destroy()
        super.onDestroy()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) {
            if (playerController.isActive) {
                if (handlePlayerKeyDown(event.keyCode)) {
                    return true
                }
            } else {
                if (handleHomeKeyDown(event.keyCode)) {
                    return true
                }
            }
        }
        return super.dispatchKeyEvent(event)
    }

    private fun handleHomeKeyDown(keyCode: Int): Boolean {
        when (keyCode) {
            KeyEvent.KEYCODE_MENU,
            KeyEvent.KEYCODE_INFO,
            -> {
                showSettingsDialog()
                return true
            }

            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
            KeyEvent.KEYCODE_MEDIA_PLAY,
            -> {
                val focusedEntry = latestState.feedEntries.firstOrNull { it.stableKey == lastFocusedMediaKey }
                    ?: latestState.feedEntries.firstOrNull()
                if (focusedEntry != null) {
                    startMediaPlayback(focusedEntry)
                    return true
                }
            }

            KeyEvent.KEYCODE_BACK -> {
                if (latestState.selectedPeerId != null) {
                    engine.selectPeerFilter(null)
                    return true
                }
                finish()
                return true
            }
        }
        return false
    }

    private fun handlePlayerKeyDown(keyCode: Int): Boolean {
        if (playerController.isVideoMode) {
            when (keyCode) {
                KeyEvent.KEYCODE_BACK -> {
                    if (playerController.isTransportScrubberVisible) {
                        playerController.hideTransportScrubber()
                    } else {
                        exitPlayer()
                    }
                    return true
                }

                KeyEvent.KEYCODE_MEDIA_STOP -> {
                    exitPlayer()
                    return true
                }

                KeyEvent.KEYCODE_DPAD_UP,
                KeyEvent.KEYCODE_DPAD_DOWN,
                -> {
                    playerController.toggleTransportScrubber()
                    return true
                }

                KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> {
                    playerController.togglePlayPause()
                    return true
                }

                KeyEvent.KEYCODE_MEDIA_PLAY -> {
                    playerController.togglePlayPause(explicitPlay = true)
                    return true
                }

                KeyEvent.KEYCODE_MEDIA_PAUSE -> {
                    playerController.togglePlayPause(explicitPlay = false)
                    return true
                }

                KeyEvent.KEYCODE_MEDIA_REWIND -> {
                    playerController.seekRelativeMs(-10_000L)
                    return true
                }

                KeyEvent.KEYCODE_MEDIA_FAST_FORWARD -> {
                    playerController.seekRelativeMs(10_000L)
                    return true
                }

                KeyEvent.KEYCODE_DPAD_LEFT -> {
                    if (!playerController.isTransportScrubberVisible) {
                        playerController.seekRelativeMs(-10_000L)
                        return true
                    }
                }

                KeyEvent.KEYCODE_DPAD_RIGHT -> {
                    if (!playerController.isTransportScrubberVisible) {
                        playerController.seekRelativeMs(10_000L)
                        return true
                    }
                }

                KeyEvent.KEYCODE_DPAD_CENTER,
                KeyEvent.KEYCODE_ENTER,
                -> {
                    if (!playerController.isTransportScrubberVisible) {
                        playerController.togglePlayPause()
                        return true
                    }
                }

                KeyEvent.KEYCODE_CHANNEL_UP,
                KeyEvent.KEYCODE_PAGE_UP,
                -> {
                    stepPlayback(delta = 1, imagesOnly = false)
                    return true
                }

                KeyEvent.KEYCODE_CHANNEL_DOWN,
                KeyEvent.KEYCODE_PAGE_DOWN,
                -> {
                    stepPlayback(delta = -1, imagesOnly = false)
                    return true
                }
            }
            return false
        }

        if (playerController.isImageMode) {
            when (keyCode) {
                KeyEvent.KEYCODE_BACK,
                KeyEvent.KEYCODE_MEDIA_STOP,
                -> {
                    exitPlayer()
                    return true
                }

                KeyEvent.KEYCODE_DPAD_CENTER,
                KeyEvent.KEYCODE_ENTER,
                -> {
                    playerController.toggleImageHud()
                    return true
                }

                KeyEvent.KEYCODE_DPAD_LEFT,
                KeyEvent.KEYCODE_CHANNEL_DOWN,
                KeyEvent.KEYCODE_PAGE_DOWN,
                -> {
                    stepPlayback(delta = -1, imagesOnly = true)
                    return true
                }

                KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_CHANNEL_UP,
                KeyEvent.KEYCODE_PAGE_UP,
                -> {
                    stepPlayback(delta = 1, imagesOnly = true)
                    return true
                }
            }
        }
        return false
    }

    private fun startMediaPlayback(entry: FeedEntry) {
        lastFocusedMediaKey = entry.stableKey
        pendingFocusRestoreKey = entry.stableKey
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        engine.openStream(entry)
    }

    private fun stepPlayback(delta: Int, imagesOnly: Boolean) {
        val active = latestState.activeStream ?: return
        val list = if (imagesOnly) {
            latestState.feedEntries.filter { it.item.mediaType == MediaType.Image }
        } else {
            latestState.feedEntries
        }
        if (list.size <= 1) return

        val idx = list.indexOfFirst { it.stableKey == active.entry.stableKey }
        if (idx < 0) return
        val nextIdx = (idx + delta + list.size) % list.size
        startMediaPlayback(list[nextIdx])
    }

    private fun exitPlayer() {
        playerController.close()
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        engine.closeStream()
        homeRoot.visibility = View.VISIBLE
        restoreHomeFocus()
    }

    private fun renderState(state: TvUiState) {
        latestState = state

        val peerCount = state.peers.size
        peerCountText.text = when (peerCount) {
            0 -> "0 peers"
            1 -> "1 peer online"
            else -> "$peerCount peers online"
        }
        peerStatusDot.alpha = if (peerCount > 0) 1.0f else 0.35f

        val ramMib = state.ramCapBytes / (1024L * 1024L)
        ramCapBadge.text = "RAM: $ramMib MiB"

        val peerRows = buildList {
            add(
                PeerRowItem(
                    nodeId = null,
                    title = getString(R.string.all_peers),
                    subtitle = "$peerCount LAN node(s)",
                    selected = state.selectedPeerId == null,
                ),
            )
            for (peer in state.peers) {
                add(
                    PeerRowItem(
                        nodeId = peer.nodeId,
                        title = peer.deviceName,
                        subtitle = peer.host,
                        selected = state.selectedPeerId == peer.nodeId,
                    ),
                )
            }
        }
        peerAdapter.submitList(peerRows)
        mediaAdapter.submitList(state.feedEntries) {
            if (!initialHomeFocusDone && state.feedEntries.isNotEmpty() && !playerController.isActive) {
                initialHomeFocusDone = true
                mediaRecycler.post {
                    mediaRecycler.findViewHolderForAdapterPosition(0)?.itemView?.requestFocus()
                }
            }
        }

        emptyStateLayout.visibility = if (state.feedEntries.isEmpty()) View.VISIBLE else View.GONE

        if (!state.statusMessage.isNullOrBlank()) {
            statusBanner.text = state.statusMessage
            statusBanner.visibility = View.VISIBLE
        } else {
            statusBanner.visibility = View.GONE
        }

        val stream = state.activeStream
        if (stream != null) {
            homeRoot.visibility = View.GONE
            playerController.open(stream, state.ramCachedBytes, state.ramCapacityBytes)
            playerController.updateRamStats(state.ramCachedBytes, state.ramCapacityBytes)
        } else if (playerController.isActive && !state.isPreparingStream) {
            playerController.close()
            homeRoot.visibility = View.VISIBLE
            restoreHomeFocus()
        } else if (state.isPreparingStream) {
            statusBanner.text = getString(R.string.connecting_peer)
            statusBanner.visibility = View.VISIBLE
        }
    }

    private fun restoreHomeFocus() {
        val key = pendingFocusRestoreKey ?: lastFocusedMediaKey
        val targetPos = if (key != null) {
            latestState.feedEntries.indexOfFirst { it.stableKey == key }.takeIf { it >= 0 } ?: 0
        } else {
            0
        }
        mediaRecycler.post {
            if (latestState.feedEntries.isNotEmpty()) {
                val vh = mediaRecycler.findViewHolderForAdapterPosition(targetPos)
                if (vh != null) {
                    vh.itemView.requestFocus()
                } else {
                    mediaRecycler.scrollToPosition(targetPos)
                    mediaRecycler.post {
                        mediaRecycler.findViewHolderForAdapterPosition(targetPos)?.itemView?.requestFocus()
                            ?: btnRefresh.requestFocus()
                    }
                }
            } else {
                btnRefresh.requestFocus()
            }
        }
    }

    private fun showSettingsDialog() {
        val view = LayoutInflater.from(this).inflate(R.layout.dialog_settings, null)
        val btn16: TextView = view.findViewById(R.id.btnRam16)
        val btn20: TextView = view.findViewById(R.id.btnRam20)
        val btn24: TextView = view.findViewById(R.id.btnRam24)
        val editName: EditText = view.findViewById(R.id.editDeviceName)
        val diagText: TextView = view.findViewById(R.id.settingsDiagText)
        val btnCancel: TextView = view.findViewById(R.id.btnSettingsCancel)
        val btnApply: TextView = view.findViewById(R.id.btnSettingsApply)

        listOf(btn16, btn20, btn24, btnCancel, btnApply).forEach { it.attachTvFocusScale(1.02f) }

        var chosenRamBytes = latestState.ramCapBytes.coerceIn(DEFAULT_TV_RAM_BYTES, MAX_TV_RAM_BYTES)
        fun refreshRamChips() {
            btn16.isSelected = chosenRamBytes == 16L * 1024L * 1024L
            btn20.isSelected = chosenRamBytes == 20L * 1024L * 1024L
            btn24.isSelected = chosenRamBytes == 24L * 1024L * 1024L
        }
        refreshRamChips()

        btn16.setOnClickListener {
            chosenRamBytes = 16L * 1024L * 1024L
            refreshRamChips()
        }
        btn20.setOnClickListener {
            chosenRamBytes = 20L * 1024L * 1024L
            refreshRamChips()
        }
        btn24.setOnClickListener {
            chosenRamBytes = 24L * 1024L * 1024L
            refreshRamChips()
        }

        editName.setText(latestState.deviceName)
        val info = latestState.nodeInfo
        diagText.text = buildString {
            appendLine("Mode: Leech-Only (Sharing Permanently Disabled)")
            appendLine("Discovery: LAN mDNS Only (No DHT / No Trackers)")
            if (info != null) {
                append("Node: ${info.nodeId.take(8)}…  •  HTTP Bridge: 127.0.0.1:${info.bridgePort}")
            } else {
                append("Node: Starting…")
            }
        }

        val dialog = AlertDialog.Builder(this)
            .setView(view)
            .setCancelable(true)
            .create()

        dialog.window?.setBackgroundDrawableResource(android.R.color.transparent)
        btnCancel.setOnClickListener { dialog.dismiss() }
        btnApply.setOnClickListener {
            engine.updateSettings(editName.text.toString(), chosenRamBytes)
            dialog.dismiss()
        }
        dialog.show()
        btn16.requestFocus()
    }
}
