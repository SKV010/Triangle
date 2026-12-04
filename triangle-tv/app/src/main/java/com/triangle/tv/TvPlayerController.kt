package com.triangle.tv

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem as ExoMediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.exoplayer.upstream.DefaultAllocator
import androidx.media3.ui.PlayerView
import com.triangle.app.ffi.cleanMediaTitle
import com.triangle.app.ffi.formatBytes
import kotlinx.coroutines.CoroutineScope
import java.util.Locale

@OptIn(UnstableApi::class)
class TvPlayerController(
    private val context: Context,
    private val scope: CoroutineScope,
    private val playerRoot: View,
    private val playerView: PlayerView,
    private val imageView: ImageView,
    private val hudTop: LinearLayout,
    private val hudBottom: LinearLayout,
    private val titleText: TextView,
    private val subtitleText: TextView,
    private val actionBadge: TextView,
    private val timeText: TextView,
    private val seekProgress: ProgressBar,
    private val loadingOverlay: LinearLayout,
    private val loadingRamText: TextView,
    private val errorText: TextView,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var exoPlayer: ExoPlayer? = null
    private var currentStream: ActiveStream? = null
    private var lastRamCachedBytes = 0L
    private var lastRamCapacityBytes = 16L * 1024L * 1024L

    private val hideHudRunnable = Runnable {
        val player = exoPlayer ?: return@Runnable
        if (player.isPlaying) {
            hudTop.visibility = View.GONE
            hudBottom.visibility = View.GONE
        }
    }

    private val progressTickRunnable = object : Runnable {
        override fun run() {
            updateVideoProgress()
            if (exoPlayer != null && playerRoot.visibility == View.VISIBLE) {
                mainHandler.postDelayed(this, 500L)
            }
        }
    }

    val isActive: Boolean
        get() = playerRoot.visibility == View.VISIBLE

    val isVideoMode: Boolean
        get() = currentStream != null

    val isTransportScrubberVisible: Boolean
        get() = isVideoMode && playerView.isControllerFullyVisible

    fun open(stream: ActiveStream, ramCachedBytes: Long, ramCapacityBytes: Long) {
        val sameUrl = currentStream?.streamUrl == stream.streamUrl && isActive
        if (sameUrl) {
            updateRamStats(ramCachedBytes, ramCapacityBytes)
            return
        }

        releaseMediaOnly()
        currentStream = stream
        lastRamCachedBytes = ramCachedBytes
        lastRamCapacityBytes = ramCapacityBytes

        playerRoot.visibility = View.VISIBLE
        errorText.visibility = View.GONE
        titleText.text = cleanMediaTitle(stream.entry.item.title)
        updateRamStats(ramCachedBytes, ramCapacityBytes)

        openVideo(stream)
    }

    fun updateRamStats(ramCachedBytes: Long, ramCapacityBytes: Long) {
        lastRamCachedBytes = ramCachedBytes
        lastRamCapacityBytes = ramCapacityBytes
        val stream = currentStream ?: return
        val ramLabel = "RAM: ${formatBytes(ramCachedBytes)} / ${formatBytes(ramCapacityBytes)}"
        loadingRamText.text = ramLabel
        subtitleText.text = "From ${stream.entry.peerName} • $ramLabel"
    }

    fun hideTransportScrubber() {
        if (isVideoMode) {
            playerView.hideController()
            playerView.isFocusable = false
        }
    }

    fun toggleTransportScrubber() {
        if (!isVideoMode) return
        if (playerView.isControllerFullyVisible) {
            hideTransportScrubber()
        } else {
            hudTop.visibility = View.GONE
            hudBottom.visibility = View.GONE
            playerView.isFocusable = true
            playerView.showController()
            playerView.requestFocus()
        }
    }

    fun seekRelativeMs(deltaMs: Long) {
        val player = exoPlayer ?: return
        val duration = player.duration
        val target = (player.currentPosition + deltaMs).let { pos ->
            if (duration > 0L) pos.coerceIn(0L, duration) else pos.coerceAtLeast(0L)
        }
        player.seekTo(target)
        val badge = if (deltaMs < 0) "-10s" else "+10s"
        showVideoHudTransient(badge)
    }

    fun togglePlayPause(explicitPlay: Boolean? = null) {
        val player = exoPlayer ?: return
        val nextPlay = explicitPlay ?: !player.playWhenReady
        player.playWhenReady = nextPlay
        showVideoHudTransient(if (nextPlay) "PLAYING" else "PAUSED")
    }

    fun close() {
        releaseMediaOnly()
        currentStream = null
        playerRoot.visibility = View.GONE
    }

    private fun openVideo(stream: ActiveStream) {
        imageView.visibility = View.GONE
        playerView.visibility = View.VISIBLE
        playerView.isFocusable = false
        playerView.controllerAutoShow = false
        playerView.controllerShowTimeoutMs = 3_000
        playerView.hideController()

        hudBottom.visibility = View.VISIBLE
        hudTop.visibility = View.VISIBLE
        loadingOverlay.visibility = View.VISIBLE
        actionBadge.text = "CONNECTING"

        // Strictly RAM-only HTTP Range data source (zero disk cache).
        val httpFactory = DefaultHttpDataSource.Factory()
            .setAllowCrossProtocolRedirects(false)
            .setConnectTimeoutMs(10_000)
            .setReadTimeoutMs(15_000)

        val mediaSourceFactory = ProgressiveMediaSource.Factory(httpFactory)
        val loadControl = DefaultLoadControl.Builder()
            .setAllocator(DefaultAllocator(true, 32 * 1024))
            .setBufferDurationsMs(2_500, 8_000, 1_000, 2_000)
            .setTargetBufferBytes(12 * 1024 * 1024)
            .setPrioritizeTimeOverSizeThresholds(false)
            .setBackBuffer(0, false)
            .build()

        val renderersFactory = DefaultRenderersFactory(context)
            .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_OFF)
            .setEnableDecoderFallback(true)

        val audioAttributes = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
            .build()

        val player = ExoPlayer.Builder(context, renderersFactory)
            .setMediaSourceFactory(mediaSourceFactory)
            .setLoadControl(loadControl)
            .setAudioAttributes(audioAttributes, true)
            .build()

        player.addListener(object : Player.Listener {
            override fun onPlaybackStateChanged(playbackState: Int) {
                when (playbackState) {
                    Player.STATE_BUFFERING -> {
                        loadingOverlay.visibility = View.VISIBLE
                        showVideoHudTransient("BUFFERING")
                    }
                    Player.STATE_READY -> {
                        loadingOverlay.visibility = View.GONE
                        val badge = if (player.playWhenReady) "PLAYING" else "PAUSED"
                        showVideoHudTransient(badge)
                    }
                    Player.STATE_ENDED -> {
                        loadingOverlay.visibility = View.GONE
                        showVideoHudTransient("ENDED")
                    }
                    Player.STATE_IDLE -> Unit
                }
            }

            override fun onIsPlayingChanged(isPlaying: Boolean) {
                if (isPlaying) {
                    scheduleHudAutoHide()
                } else if (player.playbackState == Player.STATE_READY) {
                    mainHandler.removeCallbacks(hideHudRunnable)
                    hudTop.visibility = View.VISIBLE
                    hudBottom.visibility = View.VISIBLE
                    actionBadge.text = "PAUSED"
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                loadingOverlay.visibility = View.GONE
                errorText.text = "Playback error: ${error.localizedMessage ?: error.errorCodeName}"
                errorText.visibility = View.VISIBLE
            }
        })

        exoPlayer = player
        playerView.player = player
        player.setMediaItem(ExoMediaItem.fromUri(stream.streamUrl))
        player.prepare()
        player.playWhenReady = true

        mainHandler.removeCallbacks(progressTickRunnable)
        mainHandler.post(progressTickRunnable)
    }

    private fun showVideoHudTransient(badgeText: String) {
        if (!isVideoMode || playerView.isControllerFullyVisible) return
        actionBadge.text = badgeText
        hudTop.visibility = View.VISIBLE
        hudBottom.visibility = View.VISIBLE
        updateVideoProgress()
        scheduleHudAutoHide()
    }

    private fun scheduleHudAutoHide() {
        mainHandler.removeCallbacks(hideHudRunnable)
        if (exoPlayer?.isPlaying == true) {
            mainHandler.postDelayed(hideHudRunnable, 3_000L)
        }
    }

    private fun updateVideoProgress() {
        val player = exoPlayer ?: return
        val pos = player.currentPosition.coerceAtLeast(0L)
        val dur = player.duration.takeIf { it > 0L } ?: 0L
        timeText.text = if (dur > 0L) {
            "${formatDuration(pos)} / ${formatDuration(dur)}"
        } else {
            formatDuration(pos)
        }
        seekProgress.progress = if (dur > 0L) {
            ((pos * 1000L) / dur).toInt().coerceIn(0, 1000)
        } else {
            0
        }
    }

    private fun releaseMediaOnly() {
        mainHandler.removeCallbacks(hideHudRunnable)
        mainHandler.removeCallbacks(progressTickRunnable)

        playerView.player = null
        exoPlayer?.release()
        exoPlayer = null

        imageView.setImageDrawable(null)
        loadingOverlay.visibility = View.GONE
        errorText.visibility = View.GONE
    }

    private fun formatDuration(ms: Long): String {
        val totalSeconds = ms / 1000L
        val hours = totalSeconds / 3600L
        val minutes = (totalSeconds % 3600L) / 60L
        val seconds = totalSeconds % 60L
        return if (hours > 0L) {
            String.format(Locale.US, "%d:%02d:%02d", hours, minutes, seconds)
        } else {
            String.format(Locale.US, "%02d:%02d", minutes, seconds)
        }
    }
}
