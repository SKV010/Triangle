package com.triangle.app.ui

import android.app.Activity
import android.content.Context
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.media.AudioManager
import android.os.SystemClock
import android.provider.Settings
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.annotation.OptIn
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.displayCutoutPadding
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.PlaylistPlay
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.automirrored.rounded.VolumeOff
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.filled.AspectRatio
import androidx.compose.material.icons.filled.BrightnessHigh
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ChevronLeft
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.LockOpen
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material.icons.filled.RepeatOne
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.ScreenRotation
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material.icons.filled.Speed
import androidx.compose.material.icons.filled.Subtitles
import androidx.compose.material.icons.filled.Update
import androidx.compose.material.icons.outlined.Alarm
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.LockOpen
import androidx.compose.material.icons.outlined.WbSunny
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ScreenRotationAlt
import androidx.compose.material.icons.rounded.WbSunny
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.VerticalDivider
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem as ExoMediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.SeekParameters
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.formatBytes
import com.triangle.app.ffi.formatDuration
import com.triangle.app.service.ActiveStream
import kotlinx.coroutines.delay
import okhttp3.ConnectionPool
import okhttp3.OkHttpClient
import java.util.Locale
import java.util.concurrent.TimeUnit

private val TriangleStreamingOkHttpClient: OkHttpClient by lazy {
    OkHttpClient.Builder()
        .connectTimeout(5, TimeUnit.SECONDS)
        .readTimeout(15, TimeUnit.SECONDS)
        .connectionPool(ConnectionPool(4, 30, TimeUnit.SECONDS))
        .retryOnConnectionFailure(true)
        .build()
}

private val VlcOrange = Color(0xFFFF6D00)
private val VlcSheetBg = Color(0xEB0F0F0F)
private val VlcSubtleBorder = Color(0x24FFFFFF)

private enum class VlcAspectMode(val label: String, val resizeMode: Int) {
    FIT_SCREEN("Fit screen", AspectRatioFrameLayout.RESIZE_MODE_FIT),
    FILL("Fill", AspectRatioFrameLayout.RESIZE_MODE_ZOOM),
    RATIO_16_9("16:9", AspectRatioFrameLayout.RESIZE_MODE_FILL),
    RATIO_4_3("4:3", AspectRatioFrameLayout.RESIZE_MODE_FILL),
    CENTER("Center", AspectRatioFrameLayout.RESIZE_MODE_FIT),
}

private enum class VlcRepeatMode(val label: String) {
    OFF("Repeat: Off"),
    ONE("Repeat: One"),
    ALL("Repeat: All"),
}

private enum class VlcOverlay {
    NONE,
    AUDIO_SUBTITLES,
    MORE_OPTIONS,
    ASPECT_PICKER,
    SLEEP_TIMER,
    PLAYBACK_SPEED,
    QUEUE_SHEET,
    JUMP_TO_TIME,
    VIDEO_INFO,
}

private data class TrackOption(
    val groupIndex: Int,
    val trackIndex: Int,
    val label: String,
    val isSelected: Boolean,
)

@kotlin.OptIn(ExperimentalFoundationApi::class)
@OptIn(UnstableApi::class)
@Composable
fun VideoPlayerSheet(
    stream: ActiveStream,
    queue: List<FeedEntry>,
    ramCachedBytes: Long,
    ramCapacityBytes: Long,
    ramBufferMb: Int = 64,
    playVideoInBackground: Boolean = false,
    onSelectQueueItem: (FeedEntry) -> Unit,
    onClose: () -> Unit,
    onTelemetry: (level: String, subsystem: String, message: String, details: Map<String, String>) -> Unit = { _, _, _, _ -> },
) {
    val context = LocalContext.current
    val activity = context as? Activity
    val audioManager = remember(context) {
        context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
    }

    var aspectMode by remember { mutableStateOf(VlcAspectMode.FIT_SCREEN) }
    var isLandscape by remember { mutableStateOf(true) }
    var playbackSpeed by remember { mutableFloatStateOf(1.0f) }
    var repeatMode by remember { mutableStateOf(VlcRepeatMode.OFF) }
    var sleepRemainingSeconds by remember { mutableIntStateOf(0) }
    var sleepEndOfVideo by remember { mutableStateOf(false) }

    var hudVisible by remember { mutableStateOf(true) }
    var isLocked by remember { mutableStateOf(false) }
    var showUnlockPill by remember { mutableStateOf(false) }
    var lockIndicatorNonce by remember { mutableIntStateOf(0) }
    var activeOverlay by remember { mutableStateOf(VlcOverlay.NONE) }
    var showRemainingTime by remember { mutableStateOf(false) }

    var isPlaying by remember { mutableStateOf(true) }
    var isBuffering by remember { mutableStateOf(true) }
    var playerError by remember(stream.streamUrl) { mutableStateOf<String?>(null) }
    var currentPosMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var bufferedPosMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var durationMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var isScrubbing by remember { mutableStateOf(false) }
    var scrubPosMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var pendingSeekTargetMs by remember(stream.streamUrl) { mutableStateOf<Long?>(null) }
    var pendingSeekRequestedAtMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var pendingSeekTelemetryTargetMs by remember(stream.streamUrl) { mutableStateOf<Long?>(null) }
    var seekRequestId by remember(stream.streamUrl) { mutableIntStateOf(0) }
    var seekDiscontinuitySeen by remember(stream.streamUrl) { mutableStateOf(false) }

    var currentTracks by remember(stream.streamUrl) { mutableStateOf(Tracks.EMPTY) }
    var videoSize by remember(stream.streamUrl) { mutableStateOf(VideoSize.UNKNOWN) }

    // Transient OSD states
    var seekOsdText by remember { mutableStateOf<String?>(null) }
    var seekOsdIsLeft by remember { mutableStateOf(false) }
    var seekOsdNonce by remember { mutableIntStateOf(0) }
    var seekOsdAccumulatedSecs by remember { mutableIntStateOf(0) }
    var lastSeekTapAtMs by remember { mutableLongStateOf(0L) }

    val playerPrefs = remember(context) {
        context.getSharedPreferences("triangle_prefs", Context.MODE_PRIVATE)
    }
    var autoplayEnabled by remember(playerPrefs) {
        mutableStateOf(playerPrefs.getBoolean("autoplay_enabled", true))
    }
    val latestAutoplayEnabled by rememberUpdatedState(autoplayEnabled)

    var aspectOsdTitle by remember { mutableStateOf<String?>(null) }
    var aspectOsdNonce by remember { mutableIntStateOf(0) }
    var aspectFlashNonce by remember { mutableIntStateOf(0) }
    var aspectButtonHighlighted by remember { mutableStateOf(false) }

    var brightnessLevel by remember {
        val current = activity?.window?.attributes?.screenBrightness ?: -1f
        val initial = if (current in 0f..1f) {
            current
        } else {
            runCatching {
                Settings.System.getInt(context.contentResolver, Settings.System.SCREEN_BRIGHTNESS) / 255f
            }.getOrDefault(0.5f).coerceIn(0.05f, 1f)
        }
        mutableFloatStateOf(initial)
    }
    var showBrightnessHud by remember { mutableStateOf(false) }
    var isDraggingBrightness by remember { mutableStateOf(false) }
    var brightnessOsdNonce by remember { mutableIntStateOf(0) }

    var volumeLevel by remember {
        val maxVol = (audioManager?.getStreamMaxVolume(AudioManager.STREAM_MUSIC) ?: 15).coerceAtLeast(1)
        val curVol = audioManager?.getStreamVolume(AudioManager.STREAM_MUSIC) ?: 0
        mutableFloatStateOf((curVol.toFloat() / maxVol.toFloat()).coerceIn(0f, 1f))
    }
    var showVolumeHud by remember { mutableStateOf(false) }
    var isDraggingVolume by remember { mutableStateOf(false) }
    var volumeOsdNonce by remember { mutableIntStateOf(0) }

    var isGestureSeeking by remember { mutableStateOf(false) }
    var showHorizontalSeekHud by remember { mutableStateOf(false) }
    var gestureSeekTargetMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var gestureSeekDeltaMs by remember(stream.streamUrl) { mutableLongStateOf(0L) }
    var horizontalSeekOsdNonce by remember { mutableIntStateOf(0) }

    val ramBufferBytes = remember(ramBufferMb) { ramBufferMb.coerceAtLeast(8) * 1024 * 1024 }
    val exoPlayer = remember(stream.streamUrl, ramBufferBytes) {
        // Strictly RAM-only HTTP streaming via shared OkHttp pool (zero disk cache).
        val httpFactory = OkHttpDataSource.Factory(TriangleStreamingOkHttpClient)

        val extractorsFactory = DefaultExtractorsFactory()
            .setConstantBitrateSeekingEnabled(true)
        val mediaSourceFactory = ProgressiveMediaSource.Factory(httpFactory, extractorsFactory)
        val loadControl = DefaultLoadControl.Builder()
            .setBufferDurationsMs(
                5_000,
                20_000,
                1_000,
                1_500,
            )
            .setTargetBufferBytes(ramBufferBytes)
            .setBackBuffer(2_000, false)
            .setPrioritizeTimeOverSizeThresholds(true)
            .build()

        val renderersFactory = DefaultRenderersFactory(context)
            .forceEnableMediaCodecAsynchronousQueueing()
            .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_PREFER)
            .setEnableDecoderFallback(true)

        val audioAttributes = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
            .build()

        ExoPlayer.Builder(context, renderersFactory)
            .setMediaSourceFactory(mediaSourceFactory)
            .setLoadControl(loadControl)
            .setAudioAttributes(audioAttributes, true)
            .build()
            .apply {
                setMediaItem(ExoMediaItem.fromUri(stream.streamUrl))
                setSeekParameters(SeekParameters.CLOSEST_SYNC)
                setPlaybackSpeed(playbackSpeed)
                this.repeatMode = when (repeatMode) {
                    VlcRepeatMode.ONE -> Player.REPEAT_MODE_ONE
                    else -> Player.REPEAT_MODE_OFF
                }
                prepare()
                playWhenReady = true
            }
    }

    val currentQueueIndex = remember(queue, stream.item.infohash) {
        queue.indexOfFirst { it.item.infohash == stream.item.infohash }
    }

    // True fullscreen immersive system bars + restore on exit
    DisposableEffect(activity?.window) {
        val window = activity?.window
        val controller = window?.let { WindowCompat.getInsetsController(it, it.decorView) }
        controller?.let {
            it.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            it.hide(WindowInsetsCompat.Type.systemBars())
        }
        activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        onDispose {
            controller?.show(WindowInsetsCompat.Type.systemBars())
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            window?.let { w ->
                val lp = w.attributes
                lp.screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
                w.attributes = lp
            }
        }
    }

    var hasReachedReady by remember(exoPlayer) { mutableStateOf(false) }
    var loggedInitialBuffering by remember(exoPlayer) { mutableStateOf(false) }

    fun emitBufferingTelemetry(phase: String?) {
        val actualPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
        val details = LinkedHashMap<String, String>().apply {
            put("infohash", stream.item.infohash)
            put("state", "BUFFERING")
            if (phase != null) {
                put("phase", phase)
            }
            put("position_ms", actualPosMs.toString())
            put("buffered_ms", exoPlayer.bufferedPosition.coerceAtLeast(0L).toString())
            put("buffer_pct", "${exoPlayer.bufferedPercentage}%")
        }
        onTelemetry(
            "info",
            "player",
            "ExoPlayer BUFFERING",
            details,
        )
    }

    // Player listener & disposal
    DisposableEffect(exoPlayer, repeatMode, currentQueueIndex, queue) {
        val listener = object : Player.Listener {
            override fun onIsPlayingChanged(playing: Boolean) {
                isPlaying = playing
            }

            override fun onPositionDiscontinuity(
                oldPosition: Player.PositionInfo,
                newPosition: Player.PositionInfo,
                reason: Int,
            ) {
                if (reason == Player.DISCONTINUITY_REASON_SEEK) {
                    val oldMs = oldPosition.positionMs.coerceAtLeast(0L)
                    val landedMs = newPosition.positionMs.coerceAtLeast(0L)
                    val requestedMs = pendingSeekTargetMs ?: landedMs
                    onTelemetry(
                        "info",
                        "player",
                        "DISCONTINUITY_REASON_SEEK",
                        mapOf(
                            "infohash" to stream.item.infohash,
                            "title" to stream.item.title,
                            "requested_ms" to requestedMs.toString(),
                            "seek_ms" to landedMs.toString(),
                            "old_pos_ms" to oldMs.toString(),
                            "seek_delta_ms" to (landedMs - oldMs).toString(),
                        ),
                    )
                }
                if (reason == Player.DISCONTINUITY_REASON_SEEK && pendingSeekTargetMs != null) {
                    seekDiscontinuitySeen = true
                    if (exoPlayer.playbackState == Player.STATE_READY) {
                        pendingSeekTargetMs = null
                        currentPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
                    }
                }
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
                isBuffering = playbackState == Player.STATE_BUFFERING
                when (playbackState) {
                    Player.STATE_BUFFERING -> {
                        if (!hasReachedReady) {
                            if (!loggedInitialBuffering) {
                                loggedInitialBuffering = true
                                emitBufferingTelemetry("initial")
                            }
                        } else {
                            emitBufferingTelemetry(null)
                        }
                    }
                    Player.STATE_READY, Player.STATE_ENDED -> {
                        val stateLabel = if (playbackState == Player.STATE_READY) "READY" else "ENDED"
                        val actualPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
                        val details = LinkedHashMap<String, String>().apply {
                            put("infohash", stream.item.infohash)
                            put("state", stateLabel)
                            put("position_ms", actualPosMs.toString())
                            put("buffered_ms", exoPlayer.bufferedPosition.coerceAtLeast(0L).toString())
                            put("buffer_pct", "${exoPlayer.bufferedPercentage}%")
                            if (playbackState == Player.STATE_READY) {
                                val seekTarget = pendingSeekTelemetryTargetMs
                                if (seekTarget != null) {
                                    val nowMs = System.nanoTime() / 1_000_000L
                                    put(
                                        "seek_latency_ms",
                                        (nowMs - pendingSeekRequestedAtMs).coerceAtLeast(0L).toString(),
                                    )
                                    put("keyframe_snap_ms", (actualPosMs - seekTarget).toString())
                                    pendingSeekTelemetryTargetMs = null
                                }
                            }
                        }
                        onTelemetry(
                            "info",
                            "player",
                            "ExoPlayer $stateLabel",
                            details,
                        )
                    }
                }
                if (playbackState == Player.STATE_READY) {
                    hasReachedReady = true
                    playerError = null
                    durationMs = exoPlayer.duration.coerceAtLeast(0L)
                    if (pendingSeekTargetMs != null && seekDiscontinuitySeen) {
                        pendingSeekTargetMs = null
                        currentPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
                    }
                }
                if (playbackState == Player.STATE_ENDED) {
                    if (sleepEndOfVideo) {
                        sleepEndOfVideo = false
                        exoPlayer.pause()
                        isPlaying = false
                    } else if (latestAutoplayEnabled && currentQueueIndex in 0 until queue.lastIndex) {
                        onSelectQueueItem(queue[currentQueueIndex + 1])
                    } else if (latestAutoplayEnabled && repeatMode == VlcRepeatMode.ALL && queue.isNotEmpty()) {
                        onSelectQueueItem(queue[0])
                    } else {
                        exoPlayer.playWhenReady = false
                        isPlaying = false
                    }
                }
            }

            override fun onTracksChanged(tracks: Tracks) {
                currentTracks = tracks
                val codecs = buildList {
                    for (group in tracks.groups) {
                        if (!group.isSelected) continue
                        val typeLabel = when (group.type) {
                            C.TRACK_TYPE_VIDEO -> "video"
                            C.TRACK_TYPE_AUDIO -> "audio"
                            else -> continue
                        }
                        for (i in 0 until group.length) {
                            if (group.isTrackSelected(i)) {
                                val fmt = group.getTrackFormat(i)
                                val mime = fmt.sampleMimeType ?: fmt.codecs ?: "unknown"
                                add("$typeLabel=$mime")
                            }
                        }
                    }
                }
                if (codecs.isNotEmpty()) {
                    onTelemetry(
                        "debug",
                        "player",
                        "Tracks changed",
                        mapOf(
                            "infohash" to stream.item.infohash,
                            "codec" to codecs.joinToString(", "),
                        ),
                    )
                }
            }

            override fun onVideoSizeChanged(size: VideoSize) {
                videoSize = size
                if (size.width > 0 && size.height > 0) {
                    onTelemetry(
                        "debug",
                        "player",
                        "Video output ${size.width}x${size.height}",
                        mapOf(
                            "infohash" to stream.item.infohash,
                            "resolution" to "${size.width}x${size.height}",
                        ),
                    )
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                isBuffering = false
                val technicalMsg = error.localizedMessage ?: "Playback failed (${error.errorCodeName})"
                val userMsg = when (error.errorCode) {
                    PlaybackException.ERROR_CODE_DECODER_INIT_FAILED,
                    PlaybackException.ERROR_CODE_DECODER_QUERY_FAILED ->
                        "This video codec exceeds your device's hardware decoder limits."
                    PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED ->
                        "Unsupported video container format on Android."
                    else -> technicalMsg
                }
                playerError = userMsg
                val isHttpErr = error.errorCodeName.contains("IO_") ||
                    error.errorCodeName.contains("HTTP") ||
                    (error.cause?.javaClass?.name?.contains("Http") == true)
                onTelemetry(
                    "error",
                    if (isHttpErr) "http" else "player",
                    "Playback error: $technicalMsg",
                    mapOf(
                        "infohash" to stream.item.infohash,
                        "title" to stream.item.title,
                        "error_code" to error.errorCodeName,
                        "url" to stream.streamUrl,
                    ),
                )
                onClose()
            }
        }
        exoPlayer.addListener(listener)
        if (exoPlayer.playbackState == Player.STATE_BUFFERING && !hasReachedReady && !loggedInitialBuffering) {
            isBuffering = true
            loggedInitialBuffering = true
            emitBufferingTelemetry("initial")
        }
        onDispose {
            exoPlayer.removeListener(listener)
        }
    }

    DisposableEffect(exoPlayer) {
        onDispose {
            exoPlayer.release()
        }
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    var pausedByLifecycle by remember { mutableStateOf(false) }
    DisposableEffect(lifecycleOwner, exoPlayer, playVideoInBackground) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_STOP -> {
                    if (!playVideoInBackground && exoPlayer.isPlaying) {
                        pausedByLifecycle = true
                        exoPlayer.pause()
                    }
                }
                Lifecycle.Event.ON_START -> {
                    if (!playVideoInBackground && pausedByLifecycle) {
                        pausedByLifecycle = false
                        exoPlayer.play()
                    }
                }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    // Back handler closes overlays first, or exits player
    BackHandler {
        when {
            activeOverlay != VlcOverlay.NONE -> activeOverlay = VlcOverlay.NONE
            isLocked -> {
                showUnlockPill = true
                lockIndicatorNonce++
            }
            else -> onClose()
        }
    }

    // Smooth 60fps position polling while HUD is visible; strictly holds pendingSeekTargetMs until settled
    LaunchedEffect(exoPlayer, hudVisible) {
        while (true) {
            if (hudVisible) {
                withFrameNanos { }
            } else {
                delay(250L)
            }
            if (!isScrubbing && pendingSeekTargetMs == null) {
                currentPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
            }
            bufferedPosMs = exoPlayer.bufferedPosition.coerceAtLeast(0L)
            val dur = exoPlayer.duration
            if (dur > 0L) durationMs = dur
            isPlaying = exoPlayer.isPlaying
        }
    }

    // 2000ms safety timeout fallback for pendingSeekTargetMs
    LaunchedEffect(seekRequestId) {
        if (seekRequestId == 0) return@LaunchedEffect
        val capturedId = seekRequestId
        delay(2_000L)
        if (seekRequestId == capturedId && pendingSeekTargetMs != null) {
            pendingSeekTargetMs = null
            pendingSeekTelemetryTargetMs = null
            seekDiscontinuitySeen = false
            currentPosMs = exoPlayer.currentPosition.coerceAtLeast(0L)
        }
    }

    // Live sleep timer countdown
    LaunchedEffect(sleepRemainingSeconds > 0) {
        while (sleepRemainingSeconds > 0) {
            delay(1_000L)
            sleepRemainingSeconds = (sleepRemainingSeconds - 1).coerceAtLeast(0)
            if (sleepRemainingSeconds == 0) {
                exoPlayer.pause()
                isPlaying = false
            }
        }
    }

    // Auto-hide HUD after 3s during active playback
    LaunchedEffect(hudVisible, isPlaying, isScrubbing, activeOverlay, isLocked) {
        if (hudVisible && isPlaying && !isScrubbing && activeOverlay == VlcOverlay.NONE && !isLocked) {
            delay(3_000L)
            hudVisible = false
        }
    }

    LaunchedEffect(lockIndicatorNonce) {
        if (lockIndicatorNonce > 0) {
            delay(2_500L)
            showUnlockPill = false
        }
    }

    LaunchedEffect(horizontalSeekOsdNonce) {
        if (horizontalSeekOsdNonce > 0) {
            delay(500L)
            if (!isGestureSeeking) {
                showHorizontalSeekHud = false
            }
        }
    }

    LaunchedEffect(seekOsdNonce) {
        if (seekOsdNonce > 0) {
            delay(750L)
            seekOsdText = null
            seekOsdAccumulatedSecs = 0
        }
    }

    LaunchedEffect(aspectOsdNonce) {
        if (aspectOsdNonce > 0) {
            delay(1_600L)
            aspectOsdTitle = null
        }
    }

    LaunchedEffect(aspectFlashNonce) {
        if (aspectFlashNonce > 0) {
            aspectButtonHighlighted = true
            delay(320L)
            aspectButtonHighlighted = false
        }
    }

    LaunchedEffect(brightnessOsdNonce) {
        if (brightnessOsdNonce > 0) {
            delay(800L)
            if (!isDraggingBrightness) {
                showBrightnessHud = false
            }
        }
    }

    LaunchedEffect(volumeOsdNonce) {
        if (volumeOsdNonce > 0) {
            delay(800L)
            if (!isDraggingVolume) {
                showVolumeHud = false
            }
        }
    }

    fun performSeek(targetMs: Long) {
        if (playerError != null || durationMs <= 0L) return
        seekRequestId++
        seekDiscontinuitySeen = false
        pendingSeekTargetMs = targetMs
        pendingSeekRequestedAtMs = System.nanoTime() / 1_000_000L
        pendingSeekTelemetryTargetMs = targetMs
        exoPlayer.seekTo(targetMs)
        currentPosMs = targetMs
    }

    fun seekBy(deltaMs: Long, displaySecs: Int = 10) {
        if (playerError != null || durationMs <= 0L) return
        val dur = exoPlayer.duration.coerceAtLeast(0L)
        val base = when {
            isScrubbing -> scrubPosMs
            pendingSeekTargetMs != null -> pendingSeekTargetMs ?: exoPlayer.currentPosition.coerceAtLeast(0L)
            else -> exoPlayer.currentPosition.coerceAtLeast(0L)
        }
        val target = if (dur > 0L) (base + deltaMs).coerceIn(0L, dur) else (base + deltaMs).coerceAtLeast(0L)
        performSeek(target)
        seekOsdIsLeft = deltaMs < 0L
        seekOsdText = if (deltaMs < 0L) "-${displaySecs}s" else "+${displaySecs}s"
        seekOsdNonce++
    }

    fun triggerDoubleTapSeek(isForward: Boolean) {
        val nowMs = SystemClock.elapsedRealtime()
        val sameDirection = (seekOsdIsLeft == !isForward) &&
            (nowMs - lastSeekTapAtMs) <= 800L &&
            seekOsdAccumulatedSecs > 0
        val nextSecs = if (sameDirection) seekOsdAccumulatedSecs + 10 else 10
        lastSeekTapAtMs = nowMs
        seekOsdIsLeft = !isForward
        seekOsdAccumulatedSecs = nextSecs
        seekBy(if (isForward) 10_000L else -10_000L, displaySecs = nextSecs)
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black),
    ) {
        // 1. Video surface (Media3 built-in controller disabled)
        val videoContainerModifier = when (aspectMode) {
            VlcAspectMode.RATIO_16_9 -> Modifier
                .align(Alignment.Center)
                .aspectRatio(16f / 9f)
            VlcAspectMode.RATIO_4_3 -> Modifier
                .align(Alignment.Center)
                .aspectRatio(4f / 3f)
            VlcAspectMode.CENTER -> Modifier
                .align(Alignment.Center)
                .fillMaxSize(0.84f)
            else -> Modifier.fillMaxSize()
        }

        Box(modifier = videoContainerModifier) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    PlayerView(ctx).apply {
                        player = exoPlayer
                        useController = false
                        resizeMode = aspectMode.resizeMode
                        layoutParams = ViewGroup.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT,
                            ViewGroup.LayoutParams.MATCH_PARENT,
                        )
                    }
                },
                update = { view ->
                    view.player = exoPlayer
                    view.resizeMode = aspectMode.resizeMode
                },
            )
        }

        // 2. Touch gesture layer (tap, double-tap seek, horizontal seek, left brightness, right volume)
        val latestDurationMs by rememberUpdatedState(durationMs)
        val gestureDensity = LocalDensity.current
        Box(
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(isLocked) {
                    if (isLocked) {
                        detectTapGestures(
                            onTap = {
                                showUnlockPill = true
                                lockIndicatorNonce++
                            },
                        )
                    } else {
                        detectTapGestures(
                            onTap = { offset ->
                                if (activeOverlay != VlcOverlay.NONE) {
                                    activeOverlay = VlcOverlay.NONE
                                } else {
                                    val nowMs = SystemClock.elapsedRealtime()
                                    val ratio = offset.x / size.width.toFloat().coerceAtLeast(1f)
                                    val inRapidSeekWindow = seekOsdText != null &&
                                        (nowMs - lastSeekTapAtMs) <= 800L &&
                                        (ratio < 0.35f || ratio > 0.65f)
                                    if (inRapidSeekWindow) {
                                        triggerDoubleTapSeek(isForward = ratio > 0.65f)
                                    } else {
                                        hudVisible = !hudVisible
                                    }
                                }
                            },
                            onDoubleTap = { offset ->
                                if (activeOverlay != VlcOverlay.NONE) return@detectTapGestures
                                val ratio = offset.x / size.width.toFloat().coerceAtLeast(1f)
                                when {
                                    ratio < 0.35f -> triggerDoubleTapSeek(isForward = false)
                                    ratio > 0.65f -> triggerDoubleTapSeek(isForward = true)
                                }
                            },
                        )
                    }
                }
                .pointerInput(isLocked, hudVisible, activeOverlay, playerError) {
                    if (isLocked || hudVisible || activeOverlay != VlcOverlay.NONE || playerError != null) return@pointerInput
                    val touchSlopPx = with(gestureDensity) { 16.dp.toPx() }
                    val bottomSafeZonePx = with(gestureDensity) { 96.dp.toPx() }
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        if (down.position.y >= size.height - bottomSafeZonePx) return@awaitEachGesture
                        var axisLocked = 0 // 0 = undecided, 1 = horizontal seek, 2 = vertical brightness/volume
                        var totalDx = 0f
                        var totalDy = 0f
                        val dragIsLeft = down.position.x < size.width / 2f
                        var startSeekPosMs = 0L

                        while (true) {
                            val event = awaitPointerEvent()
                            val change = event.changes.firstOrNull { it.id == down.id } ?: break
                            if (!change.pressed) {
                                if (axisLocked == 1 && isGestureSeeking) {
                                    performSeek(scrubPosMs)
                                    isGestureSeeking = false
                                    isScrubbing = false
                                    horizontalSeekOsdNonce++
                                } else if (axisLocked == 2) {
                                    if (dragIsLeft) {
                                        isDraggingBrightness = false
                                        brightnessOsdNonce++
                                    } else {
                                        isDraggingVolume = false
                                        volumeOsdNonce++
                                    }
                                }
                                break
                            }

                            val stepDelta = change.positionChange()
                            totalDx += stepDelta.x
                            totalDy += stepDelta.y

                            if (axisLocked == 0) {
                                if (kotlin.math.abs(totalDx) > touchSlopPx || kotlin.math.abs(totalDy) > touchSlopPx) {
                                    if (kotlin.math.abs(totalDx) > kotlin.math.abs(totalDy)) {
                                        if (latestDurationMs > 0L) {
                                            axisLocked = 1
                                            hudVisible = false
                                            isDraggingBrightness = false
                                            showBrightnessHud = false
                                            isDraggingVolume = false
                                            showVolumeHud = false
                                            startSeekPosMs = when {
                                                pendingSeekTargetMs != null -> pendingSeekTargetMs ?: currentPosMs
                                                else -> currentPosMs
                                            }
                                            scrubPosMs = startSeekPosMs
                                            gestureSeekTargetMs = startSeekPosMs
                                            gestureSeekDeltaMs = 0L
                                            isGestureSeeking = true
                                            isScrubbing = true
                                            showHorizontalSeekHud = true
                                        } else {
                                            break
                                        }
                                    } else {
                                        axisLocked = 2
                                        hudVisible = false
                                        isGestureSeeking = false
                                        showHorizontalSeekHud = false
                                        if (dragIsLeft) {
                                            isDraggingVolume = false
                                            showVolumeHud = false
                                            isDraggingBrightness = true
                                            showBrightnessHud = true
                                        } else {
                                            isDraggingBrightness = false
                                            showBrightnessHud = false
                                            isDraggingVolume = true
                                            val maxVol = (audioManager?.getStreamMaxVolume(AudioManager.STREAM_MUSIC) ?: 15)
                                                .coerceAtLeast(1)
                                            val curVol = audioManager?.getStreamVolume(AudioManager.STREAM_MUSIC) ?: 0
                                            volumeLevel = (curVol.toFloat() / maxVol.toFloat()).coerceIn(0f, 1f)
                                            showVolumeHud = true
                                        }
                                    }
                                }
                            }

                            if (axisLocked == 1) {
                                change.consume()
                                val dur = latestDurationMs
                                if (dur > 0L) {
                                    val screenW = size.width.coerceAtLeast(1).toFloat()
                                    val rawDeltaMs = ((totalDx / screenW) * 90_000f).toLong()
                                    val targetMs = (startSeekPosMs + rawDeltaMs).coerceIn(0L, dur)
                                    scrubPosMs = targetMs
                                    gestureSeekTargetMs = targetMs
                                    gestureSeekDeltaMs = targetMs - startSeekPosMs
                                }
                            } else if (axisLocked == 2) {
                                change.consume()
                                val delta = -stepDelta.y / (size.height.coerceAtLeast(1) * 0.55f)
                                if (dragIsLeft) {
                                    val next = (brightnessLevel + delta).coerceIn(0.01f, 1f)
                                    brightnessLevel = next
                                    activity?.window?.let { w ->
                                        val lp = w.attributes
                                        lp.screenBrightness = next
                                        w.attributes = lp
                                    }
                                } else {
                                    val next = (volumeLevel + delta).coerceIn(0f, 1f)
                                    volumeLevel = next
                                    val maxVol = audioManager?.getStreamMaxVolume(AudioManager.STREAM_MUSIC) ?: 0
                                    if (maxVol > 0) {
                                        val targetStep = (next * maxVol).toInt().coerceIn(0, maxVol)
                                        audioManager?.setStreamVolume(AudioManager.STREAM_MUSIC, targetStep, 0)
                                    }
                                }
                            }
                        }
                    }
                },
        )

        // 3. Buffering spinner or error message
        if (isBuffering && playerError == null && (!hudVisible || isLocked)) {
            CircularProgressIndicator(
                color = Color.White,
                strokeWidth = 2.5.dp,
                modifier = Modifier
                    .align(Alignment.Center)
                    .size(44.dp),
            )
        }

        // 4. YouTube-style double-tap seek OSD (-10s / +10s with ripple arc & 3 chevrons)
        AnimatedVisibility(
            visible = seekOsdText != null,
            enter = fadeIn(tween(140)),
            exit = fadeOut(tween(220)),
            modifier = Modifier
                .align(if (seekOsdIsLeft) Alignment.CenterStart else Alignment.CenterEnd)
                .fillMaxHeight()
                .fillMaxWidth(0.38f),
        ) {
            YouTubeSeekOverlay(
                isLeft = seekOsdIsLeft,
                text = seekOsdText ?: "",
                nonce = seekOsdNonce,
                modifier = Modifier.fillMaxSize(),
            )
        }

        // 5. Aspect ratio centered OSD card ("Fit screen" + "Long tap for more options")
        AnimatedVisibility(
            visible = aspectOsdTitle != null,
            enter = fadeIn(tween(120)),
            exit = fadeOut(tween(220)),
            modifier = Modifier.align(Alignment.Center),
        ) {
            Column(
                modifier = Modifier
                    .clip(RoundedCornerShape(12.dp))
                    .background(Color(0xCC121212))
                    .border(1.dp, VlcSubtleBorder, RoundedCornerShape(12.dp))
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(
                    text = aspectOsdTitle ?: "",
                    color = Color.White,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Spacer(modifier = Modifier.height(2.dp))
                Text(
                    text = "Long tap for more options",
                    color = Color(0xFFB3B3B3),
                    fontSize = 11.5.sp,
                )
            }
        }

        val layoutDirection = LocalLayoutDirection.current
        val cutoutInsets = WindowInsets.displayCutout.asPaddingValues()
        val cutoutHorizontal = maxOf(
            cutoutInsets.calculateLeftPadding(layoutDirection),
            cutoutInsets.calculateRightPadding(layoutDirection),
        )
        val isLandscapeHud = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        val symmetricHudMargin = if (isLandscapeHud) {
            maxOf(cutoutHorizontal + 24.dp, 40.dp)
        } else {
            24.dp
        }
        val hudBottomPadding = if (isLandscapeHud) 26.dp else 18.dp

        // 6. Top-Center Horizontal Pill for Brightness, Volume, and Horizontal Seek Gesture OSD
        AnimatedVisibility(
            visible = showBrightnessHud || showVolumeHud || showHorizontalSeekHud,
            enter = fadeIn(tween(120)) + scaleIn(initialScale = 0.94f, animationSpec = tween(120)),
            exit = fadeOut(tween(180)) + scaleOut(targetScale = 0.96f, animationSpec = tween(180)),
            modifier = Modifier
                .align(Alignment.TopCenter)
                .padding(top = 48.dp),
        ) {
            when {
                showHorizontalSeekHud -> {
                    TopHorizontalSeekPill(
                        targetMs = gestureSeekTargetMs,
                        deltaMs = gestureSeekDeltaMs,
                        durationMs = durationMs,
                    )
                }
                else -> {
                    val isBrightness = showBrightnessHud
                    TopHorizontalGesturePill(
                        icon = when {
                            isBrightness -> Icons.Rounded.WbSunny
                            volumeLevel <= 0.01f -> Icons.AutoMirrored.Rounded.VolumeOff
                            else -> Icons.AutoMirrored.Rounded.VolumeUp
                        },
                        level = if (isBrightness) brightnessLevel else volumeLevel,
                    )
                }
            }
        }

        // 8. Minimalist Video Player HUD (1:1 Moonlit Lake Replica)
        AnimatedVisibility(
            visible = hudVisible && !isLocked,
            enter = fadeIn(tween(180)),
            exit = fadeOut(tween(180)),
            modifier = Modifier.fillMaxSize(),
        ) {
            val hudSlidePx = with(LocalDensity.current) { 10.dp.roundToPx() }
            Box(modifier = Modifier.fillMaxSize()) {
                // Top scrim + Back (<), Left-Aligned Title, and More (⋮)
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 88.dp)
                        .align(Alignment.TopCenter)
                        .animateEnterExit(
                            enter = slideInVertically(tween(180)) { -hudSlidePx },
                            exit = slideOutVertically(tween(180)) { -hudSlidePx },
                        )
                        .background(
                            Brush.verticalGradient(
                                listOf(
                                    Color(0x99000000),
                                    Color(0x3D000000),
                                    Color.Transparent,
                                ),
                            ),
                        )
                        .padding(
                            start = symmetricHudMargin,
                            end = symmetricHudMargin,
                            top = 16.dp,
                            bottom = 16.dp,
                        ),
                    contentAlignment = Alignment.TopCenter,
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        VlcHudIconButton(
                            onClick = onClose,
                            layoutWidth = 28.dp,
                            hitSize = 44.dp,
                        ) {
                            Canvas(modifier = Modifier.size(28.dp)) {
                                val stroke = 2.dp.toPx()
                                val path = Path().apply {
                                    moveTo(size.width * 0.64f, size.height * 0.22f)
                                    lineTo(size.width * 0.34f, size.height * 0.50f)
                                    lineTo(size.width * 0.64f, size.height * 0.78f)
                                }
                                drawPath(
                                    path = path,
                                    color = Color.White,
                                    style = Stroke(
                                        width = stroke,
                                        cap = StrokeCap.Round,
                                        join = StrokeJoin.Round,
                                    ),
                                )
                            }
                        }

                        Text(
                            text = stream.item.title,
                            modifier = Modifier
                                .weight(1f)
                                .padding(start = 12.dp, end = 16.dp),
                            color = Color.White,
                            fontSize = 16.sp,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )

                        VlcHudIconButton(
                            onClick = { activeOverlay = VlcOverlay.MORE_OPTIONS },
                            layoutWidth = 26.dp,
                            hitSize = 44.dp,
                        ) {
                            Icon(
                                imageVector = Icons.Default.MoreVert,
                                contentDescription = "More options",
                                tint = Color.White,
                                modifier = Modifier.size(26.dp),
                            )
                        }
                    }
                }

                // Center Controls: Previous (48.dp) | Play/Pause (72.dp) | Next (48.dp)
                Row(
                    modifier = Modifier.align(Alignment.Center),
                    horizontalArrangement = Arrangement.spacedBy(56.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TactileCenterPill(
                        size = 48.dp,
                        onClick = {
                            if (queue.isNotEmpty() && currentQueueIndex > 0) {
                                onSelectQueueItem(queue[currentQueueIndex - 1])
                            } else {
                                performSeek(0L)
                            }
                        },
                    ) {
                        Icon(
                            imageVector = Icons.Default.SkipPrevious,
                            contentDescription = "Previous",
                            tint = Color.White,
                            modifier = Modifier.size(22.dp),
                        )
                    }

                    TactileCenterPill(
                        size = 72.dp,
                        onClick = {
                            if (exoPlayer.isPlaying) {
                                exoPlayer.pause()
                            } else {
                                if (exoPlayer.playbackState == Player.STATE_ENDED) {
                                    exoPlayer.seekTo(0L)
                                }
                                exoPlayer.play()
                            }
                        },
                    ) {
                        if (isBuffering) {
                            CircularProgressIndicator(
                                color = Color.White,
                                strokeWidth = 2.5.dp,
                                modifier = Modifier.size(28.dp),
                            )
                        } else {
                            AnimatedContent(
                                targetState = isPlaying,
                                transitionSpec = {
                                    (fadeIn(tween(120)) + scaleIn(initialScale = 0.85f, animationSpec = tween(120)))
                                        .togetherWith(
                                            fadeOut(tween(100)) + scaleOut(targetScale = 0.85f, animationSpec = tween(100)),
                                        )
                                },
                                label = "play_pause_icon",
                            ) { playing ->
                                Icon(
                                    imageVector = if (playing) Icons.Default.Pause else Icons.Default.PlayArrow,
                                    contentDescription = if (playing) "Pause" else "Play",
                                    tint = Color.White,
                                    modifier = Modifier.size(32.dp),
                                )
                            }
                        }
                    }

                    TactileCenterPill(
                        size = 48.dp,
                        onClick = {
                            if (queue.isNotEmpty()) {
                                val nextIdx = if (currentQueueIndex in 0 until queue.lastIndex) {
                                    currentQueueIndex + 1
                                } else {
                                    0
                                }
                                onSelectQueueItem(queue[nextIdx])
                            }
                        },
                    ) {
                        Icon(
                            imageVector = Icons.Default.SkipNext,
                            contentDescription = "Next",
                            tint = Color.White,
                            modifier = Modifier.size(22.dp),
                        )
                    }
                }

                // Bottom scrim + Single-Row Inline Seekbar Bar
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 88.dp)
                        .align(Alignment.BottomCenter)
                        .animateEnterExit(
                            enter = slideInVertically(tween(180)) { hudSlidePx },
                            exit = slideOutVertically(tween(180)) { hudSlidePx },
                        )
                        .background(
                            Brush.verticalGradient(
                                listOf(
                                    Color.Transparent,
                                    Color(0x52000000),
                                    Color(0xB3000000),
                                ),
                            ),
                        )
                        .padding(
                            start = symmetricHudMargin,
                            end = symmetricHudMargin,
                            bottom = hudBottomPadding,
                        ),
                    contentAlignment = Alignment.BottomCenter,
                ) {
                    val displayPosMs = when {
                        isScrubbing -> scrubPosMs
                        pendingSeekTargetMs != null -> pendingSeekTargetMs ?: currentPosMs
                        else -> currentPosMs
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        // 1. Elapsed Time (flush left)
                        Text(
                            text = formatVlcTime(displayPosMs),
                            color = Color.White,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Normal,
                            maxLines = 1,
                            style = TextStyle(fontFeatureSettings = "tnum"),
                        )

                        Spacer(modifier = Modifier.width(12.dp))

                        // 2. Inline White Seekbar
                        VlcSeekBar(
                            positionMs = displayPosMs,
                            bufferedMs = bufferedPosMs,
                            durationMs = durationMs,
                            isScrubbing = isScrubbing,
                            enabled = playerError == null && durationMs > 0L,
                            onScrubStart = { pos ->
                                if (playerError != null || durationMs <= 0L) return@VlcSeekBar
                                isScrubbing = true
                                scrubPosMs = pos
                            },
                            onScrubMove = { pos ->
                                if (playerError != null || durationMs <= 0L) return@VlcSeekBar
                                scrubPosMs = pos
                            },
                            onScrubEnd = { pos ->
                                if (playerError != null || durationMs <= 0L) {
                                    isScrubbing = false
                                    return@VlcSeekBar
                                }
                                performSeek(pos)
                                isScrubbing = false
                            },
                            modifier = Modifier.weight(1f),
                        )

                        Spacer(modifier = Modifier.width(12.dp))

                        // 3. Total Duration / Remaining Time (tap to toggle)
                        val rightTimerText = when {
                            durationMs <= 0L -> "--:--"
                            showRemainingTime -> "-${formatVlcTime((durationMs - displayPosMs).coerceAtLeast(0L))}"
                            else -> formatVlcTime(durationMs)
                        }
                        Text(
                            text = rightTimerText,
                            color = Color.White,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Normal,
                            maxLines = 1,
                            style = TextStyle(fontFeatureSettings = "tnum"),
                            modifier = Modifier
                                .clip(RoundedCornerShape(4.dp))
                                .clickable { showRemainingTime = !showRemainingTime },
                        )

                        Spacer(modifier = Modifier.width(12.dp))

                        // 4. Far Right: Orientation / Rotate Icon
                        VlcHudIconButton(
                            onClick = {
                                isLandscape = !isLandscape
                                activity?.requestedOrientation = if (isLandscape) {
                                    ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                                } else {
                                    ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
                                }
                            },
                            layoutWidth = 22.dp,
                            hitSize = 40.dp,
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.ScreenRotationAlt,
                                contentDescription = "Rotate screen",
                                tint = Color.White,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                    }
                }
            }
        }

        // 9. Single Fixed 48.dp Center-Left Screen Lock / Unlock Slot (Zero Positional Shift)
        AnimatedVisibility(
            visible = (!isLocked && hudVisible) || (isLocked && showUnlockPill),
            enter = fadeIn(tween(180)),
            exit = fadeOut(tween(200)),
            modifier = Modifier
                .align(Alignment.CenterStart)
                .padding(start = symmetricHudMargin),
        ) {
            Box(
                modifier = Modifier
                    .size(48.dp)
                    .clip(CircleShape)
                    .background(if (isLocked) Color(0xCC0F0F0F) else Color.Transparent)
                    .clickable {
                        if (isLocked) {
                            isLocked = false
                            showUnlockPill = false
                            hudVisible = true
                        } else {
                            isLocked = true
                            hudVisible = false
                            showUnlockPill = true
                            lockIndicatorNonce++
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = if (isLocked) Icons.Outlined.Lock else Icons.Outlined.LockOpen,
                    contentDescription = if (isLocked) "Unlock screen" else "Lock screen",
                    tint = Color.White,
                    modifier = Modifier.size(24.dp),
                )
            }
        }

        // 10. Dual-Column Audio & Subtitles Bottom Sheet
        AnimatedVisibility(
            visible = activeOverlay == VlcOverlay.AUDIO_SUBTITLES,
            enter = fadeIn(animationSpec = tween(200)),
            exit = fadeOut(animationSpec = tween(200)),
            modifier = Modifier.fillMaxSize(),
        ) {
            val isLandscapeSheet =
                LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
            val sheetWidthModifier = if (isLandscapeSheet) {
                Modifier
                    .fillMaxWidth(0.56f)
                    .widthIn(max = 520.dp)
            } else {
                Modifier.fillMaxWidth()
            }
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color(0x80000000))
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                    ) { activeOverlay = VlcOverlay.NONE },
            ) {
                Surface(
                    color = Color(0xEB0F0F0F),
                    shape = RoundedCornerShape(topStart = 6.dp, topEnd = 6.dp),
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .then(sheetWidthModifier)
                        .heightIn(min = 190.dp, max = 280.dp)
                        .animateEnterExit(
                            enter = slideInVertically(
                                animationSpec = tween(200),
                                initialOffsetY = { it },
                            ) + fadeIn(animationSpec = tween(200)),
                            exit = slideOutVertically(
                                animationSpec = tween(200),
                                targetOffsetY = { it },
                            ) + fadeOut(animationSpec = tween(200)),
                        )
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                        ) {},
                ) {
                    DualColumnAudioSubtitlesSheet(
                        tracks = currentTracks,
                        isAudioDisabled = exoPlayer.trackSelectionParameters.disabledTrackTypes.contains(C.TRACK_TYPE_AUDIO),
                        isTextDisabled = exoPlayer.trackSelectionParameters.disabledTrackTypes.contains(C.TRACK_TYPE_TEXT),
                        onSelectAudio = { groupIndex, trackIndex ->
                            if (groupIndex < 0) {
                                exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                                    .buildUpon()
                                    .setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, true)
                                    .clearOverridesOfType(C.TRACK_TYPE_AUDIO)
                                    .build()
                            } else {
                                val group = currentTracks.groups.getOrNull(groupIndex)
                                    ?: return@DualColumnAudioSubtitlesSheet
                                exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                                    .buildUpon()
                                    .setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, false)
                                    .setOverrideForType(
                                        TrackSelectionOverride(group.mediaTrackGroup, trackIndex),
                                    )
                                    .build()
                            }
                        },
                        onSelectSubtitle = { groupIndex, trackIndex ->
                            if (groupIndex < 0) {
                                exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                                    .buildUpon()
                                    .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
                                    .clearOverridesOfType(C.TRACK_TYPE_TEXT)
                                    .build()
                            } else {
                                val group = currentTracks.groups.getOrNull(groupIndex)
                                    ?: return@DualColumnAudioSubtitlesSheet
                                exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                                    .buildUpon()
                                    .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, false)
                                    .setOverrideForType(
                                        TrackSelectionOverride(group.mediaTrackGroup, trackIndex),
                                    )
                                    .build()
                            }
                        },
                    )
                }
            }
        }

        // 11. Centered Quick Settings Overlay (Size, Speed + Scrollable Subtitles Menu)
        AnimatedVisibility(
            visible = activeOverlay == VlcOverlay.MORE_OPTIONS,
            enter = fadeIn(animationSpec = tween(180)),
            exit = fadeOut(animationSpec = tween(180)),
            modifier = Modifier.fillMaxSize(),
        ) {
            val isLandscapeOverlay =
                LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
            val isTextDisabled =
                exoPlayer.trackSelectionParameters.disabledTrackTypes.contains(C.TRACK_TYPE_TEXT)

            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color(0xD90F0F0F))
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                    ) { activeOverlay = VlcOverlay.NONE },
                contentAlignment = Alignment.Center,
            ) {
                QuickSettingsOverlay(
                    aspectMode = aspectMode,
                    playbackSpeed = playbackSpeed,
                    autoplayEnabled = autoplayEnabled,
                    tracks = currentTracks,
                    isTextDisabled = isTextDisabled,
                    isLandscape = isLandscapeOverlay,
                    onSelectAspectMode = { mode ->
                        aspectMode = mode
                    },
                    onSelectSpeed = { spd ->
                        playbackSpeed = spd
                        exoPlayer.setPlaybackSpeed(spd)
                    },
                    onSelectAutoplay = { enabled ->
                        autoplayEnabled = enabled
                        playerPrefs.edit().putBoolean("autoplay_enabled", enabled).apply()
                    },
                    onSelectSubtitle = { groupIndex, trackIndex ->
                        if (groupIndex < 0) {
                            exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                                .buildUpon()
                                .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
                                .clearOverridesOfType(C.TRACK_TYPE_TEXT)
                                .build()
                        } else {
                            val group = currentTracks.groups.getOrNull(groupIndex)
                                ?: return@QuickSettingsOverlay
                            exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                                .buildUpon()
                                .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, false)
                                .setOverrideForType(
                                    TrackSelectionOverride(group.mediaTrackGroup, trackIndex),
                                )
                                .build()
                        }
                    },
                    onSelectAudio = { groupIndex, trackIndex ->
                        val group = currentTracks.groups.getOrNull(groupIndex)
                            ?: return@QuickSettingsOverlay
                        exoPlayer.trackSelectionParameters = exoPlayer.trackSelectionParameters
                            .buildUpon()
                            .setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, false)
                            .clearOverridesOfType(C.TRACK_TYPE_AUDIO)
                            .setOverrideForType(
                                TrackSelectionOverride(group.mediaTrackGroup, trackIndex),
                            )
                            .build()
                    },
                    onTabChanged = { hudVisible = true },
                )
            }
        }

        // 12. Aspect Ratio Direct Picker Dialog (Long-tap on Aspect Ratio)
        if (activeOverlay == VlcOverlay.ASPECT_PICKER) {
            AlertDialog(
                onDismissRequest = { activeOverlay = VlcOverlay.NONE },
                containerColor = Color(0xFF181818),
                titleContentColor = Color.White,
                title = { Text("Aspect Ratio", fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        VlcAspectMode.entries.forEach { mode ->
                            val selected = mode == aspectMode
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(if (selected) Color(0xFF262626) else Color.Transparent)
                                    .clickable {
                                        aspectMode = mode
                                        activeOverlay = VlcOverlay.NONE
                                    }
                                    .padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = mode.label,
                                    color = if (selected) Color.White else Color(0xFFCCCCCC),
                                    fontSize = 14.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    modifier = Modifier.weight(1f),
                                )
                                if (selected) {
                                    Icon(
                                        imageVector = Icons.Default.Check,
                                        contentDescription = null,
                                        tint = VlcOrange,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { activeOverlay = VlcOverlay.NONE }) {
                        Text("Close", color = VlcOrange)
                    }
                },
            )
        }

        // 13. Queue / Playlist Overlay
        if (activeOverlay == VlcOverlay.QUEUE_SHEET) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color(0x88000000))
                    .clickable { activeOverlay = VlcOverlay.NONE },
            ) {
                Surface(
                    color = VlcSheetBg,
                    shape = RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp),
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .heightIn(max = 360.dp)
                        .border(1.dp, VlcSubtleBorder, RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp))
                        .clickable(enabled = false) {},
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .navigationBarsPadding()
                            .padding(horizontal = 16.dp, vertical = 14.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = "Queue • ${stream.peerName}",
                                color = Color.White,
                                fontSize = 16.sp,
                                fontWeight = FontWeight.SemiBold,
                            )
                            IconButton(
                                onClick = { activeOverlay = VlcOverlay.NONE },
                                modifier = Modifier.size(32.dp),
                            ) {
                                Icon(Icons.Default.Close, contentDescription = "Close", tint = Color.White)
                            }
                        }
                        Spacer(modifier = Modifier.height(8.dp))
                        if (queue.isEmpty()) {
                            Text(
                                text = "No queued videos",
                                color = TriangleColors.TextSecondary,
                                fontSize = 13.sp,
                                modifier = Modifier.padding(vertical = 12.dp),
                            )
                        } else {
                            LazyColumn(
                                contentPadding = PaddingValues(bottom = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                items(queue, key = { "${it.peerNodeId ?: "local"}_${it.item.infohash}" }) { entry ->
                                    val isCurrent = entry.item.infohash == stream.item.infohash
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clip(RoundedCornerShape(8.dp))
                                            .background(if (isCurrent) Color(0xFF262626) else Color(0xFF1A1A1A))
                                            .border(
                                                width = if (isCurrent) 1.dp else 0.dp,
                                                color = if (isCurrent) VlcOrange else Color.Transparent,
                                                shape = RoundedCornerShape(8.dp),
                                            )
                                            .clickable {
                                                activeOverlay = VlcOverlay.NONE
                                                if (!isCurrent) onSelectQueueItem(entry)
                                            }
                                            .padding(horizontal = 12.dp, vertical = 10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = entry.item.title,
                                                color = Color.White,
                                                fontSize = 13.5.sp,
                                                fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Normal,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            val dur = formatDuration(entry.item.durationSecs)
                                            val meta = if (dur != null) {
                                                "${formatBytes(entry.item.sizeBytes)} • $dur"
                                            } else {
                                                formatBytes(entry.item.sizeBytes)
                                            }
                                            Text(
                                                text = meta,
                                                color = TriangleColors.TextSecondary,
                                                fontSize = 11.5.sp,
                                                maxLines = 1,
                                            )
                                        }
                                        if (isCurrent) {
                                            Text(
                                                text = "Playing",
                                                color = VlcOrange,
                                                fontSize = 11.sp,
                                                fontWeight = FontWeight.SemiBold,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 14. Jump to Time Dialog
        if (activeOverlay == VlcOverlay.JUMP_TO_TIME) {
            var timeInput by remember { mutableStateOf(formatVlcTime(currentPosMs)) }
            AlertDialog(
                onDismissRequest = { activeOverlay = VlcOverlay.NONE },
                containerColor = Color(0xFF181818),
                titleContentColor = Color.White,
                title = { Text("Jump to Time", fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            text = "Enter timestamp (e.g. 12:30 or 1:05:00)",
                            color = TriangleColors.TextSecondary,
                            fontSize = 12.5.sp,
                        )
                        OutlinedTextField(
                            value = timeInput,
                            onValueChange = { timeInput = it },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                            colors = OutlinedTextFieldDefaults.colors(
                                focusedTextColor = Color.White,
                                unfocusedTextColor = Color.White,
                                focusedBorderColor = VlcOrange,
                                unfocusedBorderColor = VlcSubtleBorder,
                            ),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            val targetMs = parseJumpTimestampMs(timeInput)
                            if (targetMs != null) {
                                val clamped = if (durationMs > 0L) targetMs.coerceIn(0L, durationMs) else targetMs
                                performSeek(clamped)
                            }
                            activeOverlay = VlcOverlay.NONE
                        },
                    ) {
                        Text("Go", color = VlcOrange)
                    }
                },
                dismissButton = {
                    TextButton(onClick = { activeOverlay = VlcOverlay.NONE }) {
                        Text("Cancel", color = TriangleColors.TextSecondary)
                    }
                },
            )
        }

        // 15. Video Information Dialog
        if (activeOverlay == VlcOverlay.VIDEO_INFO) {
            val videoCodec = remember(currentTracks) { extractActiveCodec(currentTracks, C.TRACK_TYPE_VIDEO) }
            val audioCodec = remember(currentTracks) { extractActiveCodec(currentTracks, C.TRACK_TYPE_AUDIO) }
            val resText = if (videoSize.width > 0 && videoSize.height > 0) {
                "${videoSize.width} × ${videoSize.height}"
            } else {
                "Unknown"
            }
            AlertDialog(
                onDismissRequest = { activeOverlay = VlcOverlay.NONE },
                containerColor = Color(0xFF181818),
                titleContentColor = Color.White,
                title = { Text("Video Information", fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        InfoRow("Title", stream.item.title)
                        InfoRow("Source Peer", stream.peerName)
                        InfoRow("Resolution", resText)
                        InfoRow("Video Codec", videoCodec)
                        InfoRow("Audio Codec", audioCodec)
                        InfoRow("Duration", if (durationMs > 0L) formatVlcTime(durationMs) else "--:--")
                        InfoRow("File Size", formatBytes(stream.item.sizeBytes))
                        InfoRow("RAM Buffer", "${formatBytes(ramCachedBytes)} / ${formatBytes(ramCapacityBytes)}")
                    }
                },
                confirmButton = {
                    TextButton(onClick = { activeOverlay = VlcOverlay.NONE }) {
                        Text("Close", color = VlcOrange)
                    }
                },
            )
        }

        // 16. Sleep Timer Picker Dialog
        if (activeOverlay == VlcOverlay.SLEEP_TIMER) {
            val sleepOptions = listOf(
                "Off" to 0,
                "15 min" to 15 * 60,
                "30 min" to 30 * 60,
                "45 min" to 45 * 60,
                "60 min" to 60 * 60,
                "End of video" to -1,
            )
            AlertDialog(
                onDismissRequest = { activeOverlay = VlcOverlay.NONE },
                containerColor = Color(0xFF181818),
                titleContentColor = Color.White,
                title = { Text("Sleep timer", fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        sleepOptions.forEach { (label, seconds) ->
                            val selected = when (seconds) {
                                0 -> sleepRemainingSeconds == 0 && !sleepEndOfVideo
                                -1 -> sleepEndOfVideo
                                else -> !sleepEndOfVideo && sleepRemainingSeconds > 0 &&
                                    ((sleepRemainingSeconds + 59) / 60) == (seconds / 60)
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(if (selected) Color(0xFF262626) else Color.Transparent)
                                    .clickable {
                                        when (seconds) {
                                            0 -> {
                                                sleepRemainingSeconds = 0
                                                sleepEndOfVideo = false
                                            }
                                            -1 -> {
                                                sleepRemainingSeconds = 0
                                                sleepEndOfVideo = true
                                            }
                                            else -> {
                                                sleepEndOfVideo = false
                                                sleepRemainingSeconds = seconds
                                            }
                                        }
                                        activeOverlay = VlcOverlay.NONE
                                    }
                                    .padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = label,
                                    color = if (selected) Color.White else Color(0xFFCCCCCC),
                                    fontSize = 14.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    modifier = Modifier.weight(1f),
                                )
                                if (selected) {
                                    Icon(
                                        imageVector = Icons.Rounded.Check,
                                        contentDescription = null,
                                        tint = VlcOrange,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { activeOverlay = VlcOverlay.NONE }) {
                        Text("Close", color = VlcOrange)
                    }
                },
            )
        }

        // 17. Playback Speed Picker Dialog
        if (activeOverlay == VlcOverlay.PLAYBACK_SPEED) {
            val speeds = listOf(0.5f, 0.75f, 1.0f, 1.25f, 1.5f, 2.0f)
            AlertDialog(
                onDismissRequest = { activeOverlay = VlcOverlay.NONE },
                containerColor = Color(0xFF181818),
                titleContentColor = Color.White,
                title = { Text("Playback speed", fontSize = 17.sp, fontWeight = FontWeight.SemiBold) },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        speeds.forEach { spd ->
                            val selected = spd == playbackSpeed
                            val label = if (spd == 1.0f || spd == 2.0f) "${spd.toInt()}x" else "${spd}x"
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(if (selected) Color(0xFF262626) else Color.Transparent)
                                    .clickable {
                                        playbackSpeed = spd
                                        exoPlayer.setPlaybackSpeed(spd)
                                        activeOverlay = VlcOverlay.NONE
                                    }
                                    .padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = label,
                                    color = if (selected) Color.White else Color(0xFFCCCCCC),
                                    fontSize = 14.sp,
                                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                    modifier = Modifier.weight(1f),
                                )
                                if (selected) {
                                    Icon(
                                        imageVector = Icons.Rounded.Check,
                                        contentDescription = null,
                                        tint = VlcOrange,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = { activeOverlay = VlcOverlay.NONE }) {
                        Text("Close", color = VlcOrange)
                    }
                },
            )
        }
    }
}

@Composable
private fun VlcSeekBar(
    positionMs: Long,
    bufferedMs: Long,
    durationMs: Long,
    isScrubbing: Boolean,
    enabled: Boolean = true,
    onScrubStart: (Long) -> Unit,
    onScrubMove: (Long) -> Unit,
    onScrubEnd: (Long) -> Unit,
    modifier: Modifier = Modifier,
) {
    val thumbRadius by animateDpAsState(
        targetValue = if (isScrubbing) 8.dp else 6.dp,
        animationSpec = tween(150),
        label = "vlc_thumb_radius",
    )
    val trackHeight by animateDpAsState(
        targetValue = if (isScrubbing) 3.dp else 2.5.dp,
        animationSpec = tween(150),
        label = "vlc_track_height",
    )

    val safeDuration = durationMs.coerceAtLeast(1L)
    val progress = (positionMs.toFloat() / safeDuration.toFloat()).coerceIn(0f, 1f)
    val buffered = (bufferedMs.toFloat() / safeDuration.toFloat()).coerceIn(0f, 1f)

    fun xToPosition(x: Float, widthPx: Float): Long {
        if (durationMs <= 0L || widthPx <= 0f) return 0L
        val fraction = (x / widthPx).coerceIn(0f, 1f)
        return (fraction * durationMs.toFloat()).toLong()
    }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxWidth()
            .height(24.dp)
            .alpha(if (enabled) 1f else 0.35f)
            .pointerInput(durationMs, enabled) {
                if (!enabled || durationMs <= 0L) return@pointerInput
                detectTapGestures { offset ->
                    onScrubEnd(xToPosition(offset.x, size.width.toFloat()))
                }
            }
            .pointerInput(durationMs, enabled) {
                if (!enabled || durationMs <= 0L) return@pointerInput
                var latestPos = 0L
                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        latestPos = xToPosition(offset.x, size.width.toFloat())
                        onScrubStart(latestPos)
                    },
                    onHorizontalDrag = { change, _ ->
                        change.consume()
                        latestPos = xToPosition(change.position.x, size.width.toFloat())
                        onScrubMove(latestPos)
                    },
                    onDragEnd = { onScrubEnd(latestPos) },
                    onDragCancel = { onScrubEnd(latestPos) },
                )
            },
        contentAlignment = Alignment.Center,
    ) {
        val density = LocalDensity.current
        val barWidthPx = with(density) { maxWidth.toPx() }
        val pillHalfW = with(density) { 30.dp.toPx() }
        val pillOffsetY = with(density) { (-30).dp.toPx().toInt() }
        val thumbCenterX = (barWidthPx * progress).coerceIn(pillHalfW, (barWidthPx - pillHalfW).coerceAtLeast(pillHalfW))

        Canvas(modifier = Modifier.fillMaxSize()) {
            val cy = size.height / 2f
            val strokePx = trackHeight.toPx()
            val thumbPx = thumbRadius.toPx()
            val usableW = size.width

            drawLine(
                color = Color(0x4DFFFFFF),
                start = Offset(0f, cy),
                end = Offset(usableW, cy),
                strokeWidth = strokePx,
                cap = StrokeCap.Round,
            )

            if (buffered > 0f) {
                drawLine(
                    color = Color(0x73FFFFFF),
                    start = Offset(0f, cy),
                    end = Offset(usableW * buffered, cy),
                    strokeWidth = strokePx,
                    cap = StrokeCap.Round,
                )
            }

            val activeX = usableW * progress
            if (activeX > 0f) {
                drawLine(
                    color = Color.White,
                    start = Offset(0f, cy),
                    end = Offset(activeX, cy),
                    strokeWidth = strokePx,
                    cap = StrokeCap.Round,
                )
            }

            drawCircle(
                color = Color.White,
                radius = thumbPx,
                center = Offset(activeX.coerceIn(thumbPx, (usableW - thumbPx).coerceAtLeast(thumbPx)), cy),
            )
        }

        if (isScrubbing && durationMs > 0L) {
            Box(
                modifier = Modifier
                    .align(Alignment.CenterStart)
                    .offset {
                        IntOffset(
                            x = (thumbCenterX - pillHalfW).toInt(),
                            y = pillOffsetY,
                        )
                    }
                    .clip(RoundedCornerShape(6.dp))
                    .background(Color(0xE6181818))
                    .border(1.dp, VlcSubtleBorder, RoundedCornerShape(6.dp))
                    .padding(horizontal = 8.dp, vertical = 3.dp),
            ) {
                Text(
                    text = formatVlcTime(positionMs),
                    color = Color.White,
                    fontSize = 11.5.sp,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                    style = TextStyle(fontFeatureSettings = "tnum"),
                )
            }
        }
    }
}

/**
 * HUD icon wrapper with a 22.dp layout footprint (keeping outer icon edges flush
 * with the seekbar ends) and a centered 40.dp x 40.dp touch/ripple hit target.
 */
@kotlin.OptIn(ExperimentalFoundationApi::class)
@Composable
private fun VlcHudIconButton(
    onClick: () -> Unit,
    onLongClick: (() -> Unit)? = null,
    layoutWidth: Dp = 22.dp,
    hitSize: Dp = 40.dp,
    content: @Composable () -> Unit,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val baseModifier = Modifier
        .size(width = layoutWidth, height = hitSize)
        .layout { measurable, constraints ->
            val hitPx = hitSize.roundToPx()
            val layoutPx = layoutWidth.roundToPx()
            val placeable = measurable.measure(
                constraints.copy(minWidth = hitPx, maxWidth = hitPx),
            )
            layout(layoutPx, placeable.height) {
                placeable.placeRelative((layoutPx - hitPx) / 2, 0)
            }
        }
    val clickModifier = if (onLongClick != null) {
        baseModifier.combinedClickable(
            interactionSource = interactionSource,
            indication = ripple(bounded = false, radius = hitSize / 2f),
            onClick = onClick,
            onLongClick = onLongClick,
        )
    } else {
        baseModifier.clickable(
            interactionSource = interactionSource,
            indication = ripple(bounded = false, radius = hitSize / 2f),
            onClick = onClick,
        )
    }
    Box(
        modifier = clickModifier,
        contentAlignment = Alignment.Center,
    ) {
        content()
    }
}

@Composable
private fun VlcDiamondRotateIcon(
    tint: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        val w = size.width
        val h = size.height
        val strokePx = 2.dp.toPx()
        val stroke = Stroke(width = strokePx, cap = StrokeCap.Round, join = StrokeJoin.Round)

        // Top-right clockwise diamond arc: starts after a clear gap past the top arrowhead
        val topRightPath = Path().apply {
            moveTo(w * 0.62f, h * 0.26f)
            lineTo(w * 0.86f, h * 0.50f)
            lineTo(w * 0.50f, h * 0.86f)
        }
        drawPath(path = topRightPath, color = tint, style = stroke)

        // Bold arrowhead at bottom-center pointing down-left
        val bottomArrow = Path().apply {
            moveTo(w * 0.65f, h * 0.86f)
            lineTo(w * 0.50f, h * 0.86f)
            lineTo(w * 0.50f, h * 0.71f)
        }
        drawPath(path = bottomArrow, color = tint, style = stroke)

        // Bottom-left clockwise diamond arc: starts after a clear gap past the bottom arrowhead
        val bottomLeftPath = Path().apply {
            moveTo(w * 0.38f, h * 0.74f)
            lineTo(w * 0.14f, h * 0.50f)
            lineTo(w * 0.50f, h * 0.14f)
        }
        drawPath(path = bottomLeftPath, color = tint, style = stroke)

        // Bold arrowhead at top-center pointing up-right
        val topArrow = Path().apply {
            moveTo(w * 0.35f, h * 0.14f)
            lineTo(w * 0.50f, h * 0.14f)
            lineTo(w * 0.50f, h * 0.29f)
        }
        drawPath(path = topArrow, color = tint, style = stroke)
    }
}

@Composable
private fun TactileCenterPill(
    size: Dp,
    onClick: () -> Unit,
    content: @Composable () -> Unit,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val pressed by interactionSource.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.90f else 1.0f,
        animationSpec = spring(
            dampingRatio = 0.7f,
            stiffness = Spring.StiffnessMediumLow,
        ),
        label = "center_pill_scale",
    )
    Box(
        modifier = Modifier
            .size(size)
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
            }
            .clip(CircleShape)
            .background(Color(0x66000000))
            .clickable(
                interactionSource = interactionSource,
                indication = ripple(bounded = true),
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        content()
    }
}

@Composable
private fun TopHorizontalGesturePill(
    icon: ImageVector,
    level: Float,
) {
    val clamped by animateFloatAsState(
        targetValue = level.coerceIn(0f, 1f),
        animationSpec = tween(60),
        label = "gesture_osd_bar",
    )
    Row(
        modifier = Modifier
            .width(210.dp)
            .height(38.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(Color(0xCC0F0F0F))
            .padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = Color.White,
            modifier = Modifier.size(18.dp),
        )
        Box(
            modifier = Modifier
                .weight(1f)
                .height(3.dp)
                .clip(RoundedCornerShape(1.5.dp))
                .background(Color(0x40FFFFFF)),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(clamped)
                    .align(Alignment.CenterStart)
                    .background(Color.White),
            )
        }
    }
}

@Composable
private fun TopHorizontalSeekPill(
    targetMs: Long,
    deltaMs: Long,
    durationMs: Long,
) {
    val progressTarget = if (durationMs > 0L) {
        (targetMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
    } else {
        0f
    }
    val progress by animateFloatAsState(
        targetValue = progressTarget,
        animationSpec = tween(60),
        label = "seek_osd_bar",
    )
    val sign = if (deltaMs >= 0L) "+" else "-"
    val absDelta = kotlin.math.abs(deltaMs)
    val targetStr = formatVlcTime(targetMs)
    val deltaStr = "($sign${formatVlcTime(absDelta)})"

    Column(
        modifier = Modifier
            .clip(RoundedCornerShape(8.dp))
            .background(Color(0xCC0F0F0F))
            .padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = buildAnnotatedString {
                withStyle(SpanStyle(color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.Medium)) {
                    append(targetStr)
                }
                withStyle(SpanStyle(color = Color(0xFFB3B3B3), fontSize = 13.sp, fontWeight = FontWeight.Normal)) {
                    append("  $deltaStr")
                }
            },
            maxLines = 1,
            style = TextStyle(fontFeatureSettings = "tnum"),
        )
        Spacer(modifier = Modifier.height(6.dp))
        Box(
            modifier = Modifier
                .width(156.dp)
                .height(2.5.dp)
                .clip(RoundedCornerShape(1.5.dp))
                .background(Color(0x40FFFFFF)),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(progress)
                    .align(Alignment.CenterStart)
                    .background(Color.White),
            )
        }
    }
}

@Composable
private fun DualColumnAudioSubtitlesSheet(
    tracks: Tracks,
    isAudioDisabled: Boolean,
    isTextDisabled: Boolean,
    onSelectAudio: (groupIndex: Int, trackIndex: Int) -> Unit,
    onSelectSubtitle: (groupIndex: Int, trackIndex: Int) -> Unit,
) {
    val audioTracks = remember(tracks) { extractTrackOptions(tracks, C.TRACK_TYPE_AUDIO) }
    val subtitleTracks = remember(tracks) { extractTrackOptions(tracks, C.TRACK_TYPE_TEXT) }
    val audioOffSelected = isAudioDisabled || audioTracks.none { it.isSelected }
    val subOffSelected = isTextDisabled || subtitleTracks.none { it.isSelected }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 190.dp, max = 280.dp)
            .drawBehind {
                val dividerX = size.width / 2f
                drawLine(
                    color = Color(0xFF2A2A2A),
                    start = Offset(dividerX, 0f),
                    end = Offset(dividerX, size.height),
                    strokeWidth = 1.dp.toPx(),
                )
            },
    ) {
        // Left Column: Audio (50%)
        Column(
            modifier = Modifier
                .weight(1f)
                .defaultMinSize(minHeight = 190.dp),
        ) {
            VlcSheetColumnHeader(title = "Audio")
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f, fill = false),
                contentPadding = PaddingValues(bottom = 8.dp),
            ) {
                item(key = "audio_disable") {
                    SheetCheckRow(
                        label = "Disable track",
                        selected = isAudioDisabled,
                        onClick = { onSelectAudio(-1, -1) },
                    )
                }
                items(
                    items = audioTracks,
                    key = { "audio_${it.groupIndex}_${it.trackIndex}" },
                ) { opt ->
                    SheetCheckRow(
                        label = opt.label,
                        selected = !audioOffSelected && opt.isSelected,
                        onClick = { onSelectAudio(opt.groupIndex, opt.trackIndex) },
                    )
                }
            }
        }

        // Right Column: Subtitles (50%)
        Column(
            modifier = Modifier
                .weight(1f)
                .defaultMinSize(minHeight = 190.dp),
        ) {
            VlcSheetColumnHeader(title = "Subtitles")
            if (subtitleTracks.isEmpty()) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = "No track",
                        color = Color(0xFF888888),
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Normal,
                    )
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .weight(1f, fill = false),
                    contentPadding = PaddingValues(bottom = 8.dp),
                ) {
                    item(key = "sub_disable") {
                        SheetCheckRow(
                            label = "Disable track",
                            selected = subOffSelected,
                            onClick = { onSelectSubtitle(-1, -1) },
                        )
                    }
                    items(
                        items = subtitleTracks,
                        key = { "sub_${it.groupIndex}_${it.trackIndex}" },
                    ) { opt ->
                        SheetCheckRow(
                            label = opt.label,
                            selected = !isTextDisabled && opt.isSelected,
                            onClick = { onSelectSubtitle(opt.groupIndex, opt.trackIndex) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun VlcSheetColumnHeader(title: String) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 14.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = title,
            color = Color.White,
            fontSize = 16.sp,
            fontWeight = FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Canvas(modifier = Modifier.size(14.dp)) {
            val w = size.width
            val h = size.height
            val triW = w * 0.62f
            val triH = h * 0.36f
            val cx = w / 2f
            val cy = h / 2f
            val path = Path().apply {
                moveTo(cx - triW / 2f, cy - triH / 2f)
                lineTo(cx + triW / 2f, cy - triH / 2f)
                lineTo(cx, cy + triH / 2f)
                close()
            }
            drawPath(path = path, color = Color.White)
        }
    }
}

@Composable
private fun SheetCheckRow(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(44.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier.width(36.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            if (selected) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = Color.White,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        Text(
            text = label,
            color = if (selected) Color.White else Color(0xFF888888),
            fontSize = 14.sp,
            fontWeight = FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun YouTubeSeekOverlay(
    isLeft: Boolean,
    text: String,
    nonce: Int,
    modifier: Modifier = Modifier,
) {
    var activeChevron by remember(nonce) { mutableIntStateOf(0) }
    LaunchedEffect(nonce) {
        while (true) {
            for (step in 0..2) {
                activeChevron = step
                delay(160L)
            }
        }
    }

    val arcShape = if (isLeft) {
        RoundedCornerShape(topEndPercent = 100, bottomEndPercent = 100)
    } else {
        RoundedCornerShape(topStartPercent = 100, bottomStartPercent = 100)
    }

    Box(
        modifier = modifier
            .clip(arcShape)
            .background(Color.White.copy(alpha = 0.14f)),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy((-6).dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                for (i in 0..2) {
                    val lit = if (isLeft) i == (2 - activeChevron) else i == activeChevron
                    val alpha by animateFloatAsState(
                        targetValue = if (lit) 1f else 0.32f,
                        animationSpec = tween(140),
                        label = "yt_seek_chevron_$i",
                    )
                    Icon(
                        imageVector = if (isLeft) Icons.Default.ChevronLeft else Icons.Default.ChevronRight,
                        contentDescription = null,
                        tint = Color.White.copy(alpha = alpha),
                        modifier = Modifier.size(26.dp),
                    )
                }
            }
            Spacer(modifier = Modifier.height(6.dp))
            Text(
                text = text,
                color = Color.White,
                fontSize = 15.sp,
                fontWeight = FontWeight.Bold,
            )
        }
    }
}

private enum class QuickSettingsTrackTab(val title: String) {
    SUBTITLES("Subtitles"),
    AUDIO("Audio"),
}

@Composable
private fun QuickSettingsOverlay(
    aspectMode: VlcAspectMode,
    playbackSpeed: Float,
    autoplayEnabled: Boolean,
    tracks: Tracks,
    isTextDisabled: Boolean,
    isLandscape: Boolean,
    onSelectAspectMode: (VlcAspectMode) -> Unit,
    onSelectSpeed: (Float) -> Unit,
    onSelectAutoplay: (Boolean) -> Unit,
    onSelectSubtitle: (groupIndex: Int, trackIndex: Int) -> Unit,
    onSelectAudio: (groupIndex: Int, trackIndex: Int) -> Unit,
    onTabChanged: () -> Unit = {},
) {
    val activeColor = Color.White
    val inactiveColor = Color(0xFF8E8E8E)
    val labelColor = Color(0xFF8E8E8E)
    var selectedTab by remember { mutableStateOf(QuickSettingsTrackTab.SUBTITLES) }
    val subtitleTracks = remember(tracks) { extractTrackOptions(tracks, C.TRACK_TYPE_TEXT) }
    val audioTracks = remember(tracks) { extractTrackOptions(tracks, C.TRACK_TYPE_AUDIO) }
    val subOffSelected = isTextDisabled || subtitleTracks.none { it.isSelected }

    val settingsStack: @Composable (Modifier) -> Unit = { stackModifier ->
        Column(
            modifier = stackModifier
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                ) {},
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            // Row 1: Size
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(40.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Size",
                    color = labelColor,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Normal,
                    modifier = Modifier.width(88.dp),
                )
                val sizeOptions = listOf(
                    "Original" to VlcAspectMode.CENTER,
                    "Crop" to VlcAspectMode.FILL,
                    "Fit" to VlcAspectMode.FIT_SCREEN,
                    "Stretch" to VlcAspectMode.RATIO_16_9,
                )
                Row(
                    modifier = Modifier.weight(1f),
                    horizontalArrangement = Arrangement.spacedBy(28.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    sizeOptions.forEach { (label, mode) ->
                        val selected = when (mode) {
                            VlcAspectMode.RATIO_16_9 ->
                                aspectMode == VlcAspectMode.RATIO_16_9 || aspectMode == VlcAspectMode.RATIO_4_3
                            else -> aspectMode == mode
                        }
                        val optionColor by animateColorAsState(
                            targetValue = if (selected) activeColor else inactiveColor,
                            animationSpec = tween(140),
                            label = "size_option_color",
                        )
                        Text(
                            text = label,
                            color = optionColor,
                            fontSize = 15.sp,
                            fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
                            maxLines = 1,
                            modifier = Modifier
                                .clip(RoundedCornerShape(4.dp))
                                .clickable { onSelectAspectMode(mode) }
                                .padding(vertical = 4.dp),
                        )
                    }
                }
            }

            // Row 2: Speed
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(40.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Speed",
                    color = labelColor,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Normal,
                    modifier = Modifier.width(88.dp),
                )
                val speeds = listOf(0.75f, 1.0f, 1.25f, 1.5f, 2.0f)
                Row(
                    modifier = Modifier.weight(1f),
                    horizontalArrangement = Arrangement.spacedBy(24.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    speeds.forEach { spd ->
                        val selected = spd == playbackSpeed
                        val label = if (spd == 1.0f || spd == 2.0f) "${spd.toInt()}.0x" else "${spd}x"
                        val optionColor by animateColorAsState(
                            targetValue = if (selected) activeColor else inactiveColor,
                            animationSpec = tween(140),
                            label = "size_option_color",
                        )
                        Text(
                            text = label,
                            color = optionColor,
                            fontSize = 15.sp,
                            fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
                            maxLines = 1,
                            modifier = Modifier
                                .clip(RoundedCornerShape(4.dp))
                                .clickable { onSelectSpeed(spd) }
                                .padding(vertical = 4.dp),
                        )
                    }
                }
            }

            // Row 3: Autoplay
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(40.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Autoplay",
                    color = labelColor,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Normal,
                    modifier = Modifier.width(88.dp),
                )
                Row(
                    modifier = Modifier.weight(1f),
                    horizontalArrangement = Arrangement.spacedBy(28.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    listOf("On" to true, "Off" to false).forEach { (label, enabled) ->
                        val selected = autoplayEnabled == enabled
                        val optionColor by animateColorAsState(
                            targetValue = if (selected) activeColor else inactiveColor,
                            animationSpec = tween(140),
                            label = "autoplay_option_color",
                        )
                        Text(
                            text = label,
                            color = optionColor,
                            fontSize = 15.sp,
                            fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
                            maxLines = 1,
                            modifier = Modifier
                                .clip(RoundedCornerShape(4.dp))
                                .clickable { onSelectAutoplay(enabled) }
                                .padding(vertical = 4.dp),
                        )
                    }
                }
            }
        }
    }

    val tracksPanel: @Composable () -> Unit = {
        Column(
            modifier = Modifier
                .widthIn(min = 176.dp, max = 230.dp)
                .height(152.dp)
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                ) {},
            verticalArrangement = Arrangement.Top,
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(20.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                QuickSettingsTrackTab.entries.forEach { tab ->
                    val isTabSelected = selectedTab == tab
                    val tabTextColor by animateColorAsState(
                        targetValue = if (isTabSelected) activeColor else inactiveColor,
                        animationSpec = tween(140),
                        label = "quick_track_tab_text",
                    )
                    val underlineColor by animateColorAsState(
                        targetValue = if (isTabSelected) activeColor else Color.Transparent,
                        animationSpec = tween(140),
                        label = "quick_track_tab_underline",
                    )
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        modifier = Modifier
                            .width(IntrinsicSize.Max)
                            .clip(RoundedCornerShape(4.dp))
                            .clickable {
                                selectedTab = tab
                                onTabChanged()
                            }
                            .padding(vertical = 4.dp),
                    ) {
                        Text(
                            text = tab.title,
                            color = tabTextColor,
                            fontSize = 13.sp,
                            fontWeight = if (isTabSelected) FontWeight.Medium else FontWeight.Normal,
                            maxLines = 1,
                        )
                        Spacer(modifier = Modifier.height(4.dp))
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(2.dp)
                                .background(underlineColor, RoundedCornerShape(1.dp)),
                        )
                    }
                }
            }
            Spacer(modifier = Modifier.height(12.dp))
            Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
            ) {
                if (selectedTab == QuickSettingsTrackTab.SUBTITLES) {
                    QuickSubtitleTrackRow(
                        label = "Off",
                        selected = subOffSelected,
                        activeColor = activeColor,
                        inactiveColor = inactiveColor,
                        onClick = { onSelectSubtitle(-1, -1) },
                    )
                    if (subtitleTracks.isEmpty()) {
                        Text(
                            text = "No embedded tracks",
                            color = Color(0xFF7A7A7A),
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Normal,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
                        )
                    } else {
                        subtitleTracks.forEach { opt ->
                            QuickSubtitleTrackRow(
                                label = opt.label,
                                selected = !isTextDisabled && opt.isSelected,
                                activeColor = activeColor,
                                inactiveColor = inactiveColor,
                                onClick = { onSelectSubtitle(opt.groupIndex, opt.trackIndex) },
                            )
                        }
                    }
                } else {
                    if (audioTracks.isEmpty()) {
                        Text(
                            text = "No embedded tracks",
                            color = Color(0xFF7A7A7A),
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Normal,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
                        )
                    } else {
                        audioTracks.forEach { opt ->
                            QuickSubtitleTrackRow(
                                label = opt.label,
                                selected = opt.isSelected,
                                activeColor = activeColor,
                                inactiveColor = inactiveColor,
                                onClick = { onSelectAudio(opt.groupIndex, opt.trackIndex) },
                            )
                        }
                    }
                }
            }
        }
    }

    if (isLandscape) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 32.dp),
            horizontalArrangement = Arrangement.spacedBy(28.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.Top,
        ) {
            settingsStack(Modifier.widthIn(max = 440.dp))
            tracksPanel()
        }
    } else {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            settingsStack(Modifier.fillMaxWidth())
            tracksPanel()
        }
    }
}

@Composable
private fun QuickSubtitleTrackRow(
    label: String,
    selected: Boolean,
    activeColor: Color,
    inactiveColor: Color,
    onClick: () -> Unit,
) {
    val rowColor by animateColorAsState(
        targetValue = if (selected) activeColor else inactiveColor,
        animationSpec = tween(140),
        label = "sub_row_color",
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            color = rowColor,
            fontSize = 13.5.sp,
            fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (selected) {
            Spacer(modifier = Modifier.width(8.dp))
            Icon(
                imageVector = Icons.Rounded.Check,
                contentDescription = null,
                tint = rowColor,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
private fun InfoRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = label,
            color = TriangleColors.TextSecondary,
            fontSize = 12.5.sp,
        )
        Spacer(modifier = Modifier.width(12.dp))
        Text(
            text = value,
            color = Color.White,
            fontSize = 12.5.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private fun extractTrackOptions(tracks: Tracks, trackType: Int): List<TrackOption> {
    val result = mutableListOf<TrackOption>()
    var counter = 1
    tracks.groups.forEachIndexed { groupIdx, group ->
        if (group.type != trackType) return@forEachIndexed
        for (trackIdx in 0 until group.length) {
            if (!group.isTrackSupported(trackIdx)) continue
            val fmt = group.getTrackFormat(trackIdx)
            val label = formatTrackLabel(fmt, trackType, counter++)
            result.add(
                TrackOption(
                    groupIndex = groupIdx,
                    trackIndex = trackIdx,
                    label = label,
                    isSelected = group.isTrackSelected(trackIdx),
                ),
            )
        }
    }
    return result
}

private fun extractActiveCodec(tracks: Tracks, trackType: Int): String {
    tracks.groups.forEach { group ->
        if (group.type == trackType) {
            for (i in 0 until group.length) {
                if (group.isTrackSelected(i)) {
                    val fmt = group.getTrackFormat(i)
                    return fmt.codecs ?: fmt.sampleMimeType ?: "Unknown"
                }
            }
        }
    }
    return "None"
}

private fun formatTrackLabel(format: Format, trackType: Int, index: Int): String {
    val lang = format.language?.takeIf { it.isNotBlank() && it != "und" }?.let { code ->
        Locale.forLanguageTag(code).displayLanguage.takeIf { it.isNotBlank() } ?: code.uppercase()
    }
    val title = format.label?.takeIf { it.isNotBlank() }
    val codecHint = if (trackType == C.TRACK_TYPE_AUDIO) {
        when (format.sampleMimeType) {
            "audio/eac3" -> "EAC3"
            "audio/ac3" -> "AC-3"
            "audio/vnd.dts", "audio/vnd.dts.hd" -> "DTS"
            "audio/true-hd" -> "TrueHD"
            "audio/mp4a-latm" -> "AAC"
            "audio/opus" -> "Opus"
            "audio/flac" -> "FLAC"
            "audio/mpeg" -> "MP3"
            else -> null
        }
    } else {
        null
    }

    val baseDescriptor = when {
        lang != null && title != null && !title.equals(lang, ignoreCase = true) -> "$lang · $title"
        lang != null -> lang
        title != null -> title
        else -> null
    }
    val descriptor = when {
        baseDescriptor != null && codecHint != null -> "$baseDescriptor ($codecHint)"
        baseDescriptor != null -> baseDescriptor
        codecHint != null -> codecHint
        else -> null
    }
    return if (descriptor != null) {
        "Track $index · $descriptor"
    } else if (trackType == C.TRACK_TYPE_AUDIO) {
        "Audio Track $index"
    } else {
        "Track $index"
    }
}

private fun parseJumpTimestampMs(raw: String): Long? {
    val parts = raw.trim().split(":").map { it.toLongOrNull() ?: return null }
    return when (parts.size) {
        1 -> parts[0].coerceAtLeast(0L) * 1_000L
        2 -> (parts[0].coerceAtLeast(0L) * 60L + parts[1].coerceIn(0L, 59L)) * 1_000L
        3 -> (parts[0].coerceAtLeast(0L) * 3_600L + parts[1].coerceIn(0L, 59L) * 60L + parts[2].coerceIn(0L, 59L)) * 1_000L
        else -> null
    }
}

private fun formatVlcTime(ms: Long): String {
    val totalSecs = (ms / 1_000L).coerceAtLeast(0L)
    val hours = totalSecs / 3_600L
    val mins = (totalSecs % 3_600L) / 60L
    val secs = totalSecs % 60L
    return if (hours > 0L) {
        String.format(Locale.US, "%d:%02d:%02d", hours, mins, secs)
    } else {
        String.format(Locale.US, "%02d:%02d", mins, secs)
    }
}
