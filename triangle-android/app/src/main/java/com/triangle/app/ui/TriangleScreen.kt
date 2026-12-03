package com.triangle.app.ui

import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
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
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.VideoFile
import androidx.compose.material.icons.filled.WifiTethering
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.triangle.app.R
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.MediaItem
import com.triangle.app.ffi.formatBytes
import com.triangle.app.ffi.formatDuration
import com.triangle.app.service.TriangleUiState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext

private sealed interface ThumbnailLoadState {
    data object Loading : ThumbnailLoadState
    data class Loaded(val bitmap: ImageBitmap) : ThumbnailLoadState
    data object Failed : ThumbnailLoadState
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun TriangleScreen(
    state: TriangleUiState,
    onToggleSharing: (Boolean) -> Unit,
    onUpdateDeviceName: (String) -> Unit,
    onSelectPeer: (String?) -> Unit,
    onAddFilesClick: () -> Unit,
    onUnshareMedia: (String) -> Unit,
    onOpenMedia: (FeedEntry) -> Unit,
    onClosePlayer: () -> Unit,
    onRefresh: () -> Unit,
    onDismissStatus: () -> Unit,
    onFetchThumbnail: suspend (peerNodeId: String, infohash: String) -> ByteArray?,
    onPlayerTelemetry: (level: String, subsystem: String, message: String, details: Map<String, String>) -> Unit = { _, _, _, _ -> },
) {
    val activeStream = state.activeStream
    if (activeStream != null) {
        val peerQueue = remember(state.feedEntries, activeStream.item.infohash, activeStream.peerName) {
            val activeEntry = state.feedEntries.firstOrNull {
                it.item.infohash == activeStream.item.infohash && it.peerName == activeStream.peerName
            } ?: state.feedEntries.firstOrNull { it.item.infohash == activeStream.item.infohash }
            val peerId = activeEntry?.peerNodeId
            if (peerId != null) {
                state.feedEntries.filter { it.peerNodeId == peerId }
            } else {
                state.feedEntries.filter { it.peerName == activeStream.peerName }
            }
        }
        BackHandler(onBack = onClosePlayer)
        VideoPlayerSheet(
            stream = activeStream,
            queue = peerQueue,
            ramCachedBytes = state.ramCachedBytes,
            ramCapacityBytes = state.ramCapacityBytes,
            onSelectQueueItem = onOpenMedia,
            onClose = onClosePlayer,
            onTelemetry = onPlayerTelemetry,
        )
        return
    }

    var showSettingsDialog by remember { mutableStateOf(false) }
    var showOnStreamCenter by remember { mutableStateOf(false) }
    val snackbarHostState = remember { SnackbarHostState() }
    val thumbStates = remember { mutableStateMapOf<String, ThumbnailLoadState>() }
    val thumbSemaphore = remember { Semaphore(2) }
    val thumbScope = rememberCoroutineScope()
    val gridState = rememberLazyGridState()
    var fabVisible by remember { mutableStateOf(true) }
    val haptic = LocalHapticFeedback.current

    fun requestThumbnail(entry: FeedEntry) {
        val key = entry.item.infohash
        if (thumbStates.containsKey(key)) return
        val peerId = entry.peerNodeId
        if (peerId == null) {
            thumbStates[key] = ThumbnailLoadState.Failed
            return
        }
        thumbStates[key] = ThumbnailLoadState.Loading
        thumbScope.launch(Dispatchers.IO) {
            val backoffsMs = longArrayOf(400L, 1000L)
            var loadedBitmap: ImageBitmap? = null
            for (attempt in 0..2) {
                val bytes = thumbSemaphore.withPermit {
                    runCatching { onFetchThumbnail(peerId, key) }.getOrNull()
                }
                if (bytes != null && bytes.isNotEmpty()) {
                    val decoded = withContext(Dispatchers.Default) {
                        runCatching {
                            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
                        }.getOrNull()
                    }
                    if (decoded != null) {
                        loadedBitmap = decoded
                        break
                    }
                }
                if (attempt < backoffsMs.size) {
                    delay(backoffsMs[attempt])
                }
            }
            withContext(Dispatchers.Main) {
                thumbStates[key] = if (loadedBitmap != null) {
                    ThumbnailLoadState.Loaded(loadedBitmap)
                } else {
                    ThumbnailLoadState.Failed
                }
            }
        }
    }

    if (showOnStreamCenter) {
        BackHandler { showOnStreamCenter = false }
    }

    LaunchedEffect(state.statusMessage) {
        val msg = state.statusMessage
        if (!msg.isNullOrBlank()) {
            snackbarHostState.showSnackbar(msg)
            onDismissStatus()
        }
    }

    LaunchedEffect(gridState, showOnStreamCenter) {
        if (showOnStreamCenter) return@LaunchedEffect
        var prevIndex = gridState.firstVisibleItemIndex
        var prevOffset = gridState.firstVisibleItemScrollOffset
        snapshotFlow {
            gridState.firstVisibleItemIndex to gridState.firstVisibleItemScrollOffset
        }.collect { (index, offset) ->
            if (index == 0 && offset < 24) {
                fabVisible = true
            } else if (index > prevIndex || (index == prevIndex && offset > prevOffset + 12)) {
                fabVisible = false
            } else if (index < prevIndex || offset < prevOffset - 12) {
                fabVisible = true
            }
            prevIndex = index
            prevOffset = offset
        }
    }

    if (showSettingsDialog) {
        SettingsDialog(
            state = state,
            onDismiss = { showSettingsDialog = false },
            onSaveDeviceName = onUpdateDeviceName,
            onSelectPeer = onSelectPeer,
        )
    }

    Scaffold(
        containerColor = TriangleColors.OledBlack,
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            AnimatedContent(
                targetState = showOnStreamCenter,
                transitionSpec = {
                    fadeIn(tween(200)) togetherWith fadeOut(tween(150))
                },
                label = "topbar_transition",
            ) { onStream ->
                if (onStream) {
                    TopAppBar(
                        colors = TopAppBarDefaults.topAppBarColors(
                            containerColor = TriangleColors.OledBlack,
                            titleContentColor = TriangleColors.TextPrimary,
                        ),
                        navigationIcon = {
                            IconButton(onClick = { showOnStreamCenter = false }) {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                                    contentDescription = "Back",
                                    tint = TriangleColors.TextPrimary,
                                )
                            }
                        },
                        title = {
                            Text(
                                text = "On Stream",
                                fontSize = 20.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = TriangleColors.TextPrimary,
                            )
                        },
                        actions = {
                            IconButton(onClick = onAddFilesClick) {
                                Icon(
                                    imageVector = Icons.Default.Add,
                                    contentDescription = "Add Videos",
                                    tint = TriangleColors.TextPrimary,
                                )
                            }
                        },
                    )
                } else {
                    val refreshRotation by if (state.isRefreshing) {
                        val infiniteTransition = rememberInfiniteTransition(label = "refresh_spin")
                        infiniteTransition.animateFloat(
                            initialValue = 0f,
                            targetValue = 360f,
                            animationSpec = infiniteRepeatable(
                                animation = tween(durationMillis = 750, easing = LinearEasing),
                                repeatMode = RepeatMode.Restart,
                            ),
                            label = "refresh_angle",
                        )
                    } else {
                        remember { mutableStateOf(0f) }
                    }

                    TopAppBar(
                        colors = TopAppBarDefaults.topAppBarColors(
                            containerColor = TriangleColors.OledBlack,
                            titleContentColor = TriangleColors.TextPrimary,
                        ),
                        title = {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Image(
                                    painter = painterResource(id = R.drawable.triangle_topbar_icon),
                                    contentDescription = "Triangle",
                                    modifier = Modifier.size(28.dp),
                                    contentScale = ContentScale.Fit,
                                )
                                Spacer(modifier = Modifier.width(10.dp))
                                Text(
                                    text = "Triangle",
                                    fontSize = 20.sp,
                                    fontWeight = FontWeight.Bold,
                                    color = TriangleColors.TextPrimary,
                                )
                            }
                        },
                        actions = {
                            IconButton(onClick = { onToggleSharing(!state.sharingEnabled) }) {
                                Icon(
                                    imageVector = Icons.Default.WifiTethering,
                                    contentDescription = if (state.sharingEnabled) {
                                        "Stream ON"
                                    } else {
                                        "Stream OFF"
                                    },
                                    tint = if (state.sharingEnabled) {
                                        TriangleColors.StreamActiveGreen
                                    } else {
                                        TriangleColors.StreamInactiveRed
                                    },
                                )
                            }
                            IconButton(
                                onClick = {
                                    val failedKeys = thumbStates.entries
                                        .filter { it.value is ThumbnailLoadState.Failed }
                                        .map { it.key }
                                    failedKeys.forEach { thumbStates.remove(it) }
                                    onRefresh()
                                },
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Refresh,
                                    contentDescription = "Refresh",
                                    tint = TriangleColors.TextPrimary,
                                    modifier = Modifier.graphicsLayer {
                                        rotationZ = refreshRotation
                                    },
                                )
                            }
                            IconButton(onClick = { showSettingsDialog = true }) {
                                Icon(
                                    imageVector = Icons.Default.Settings,
                                    contentDescription = "Settings",
                                    tint = TriangleColors.TextPrimary,
                                )
                            }
                        },
                    )
                }
            }
        },
    ) { padding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(TriangleColors.OledBlack)
                .padding(padding),
        ) {
            AnimatedContent(
                targetState = showOnStreamCenter,
                transitionSpec = {
                    if (targetState) {
                        (slideInHorizontally(
                            animationSpec = tween(260, easing = FastOutSlowInEasing),
                            initialOffsetX = { it / 4 },
                        ) + fadeIn(tween(260, easing = FastOutSlowInEasing))) togetherWith
                            (slideOutHorizontally(
                                animationSpec = tween(260, easing = FastOutSlowInEasing),
                                targetOffsetX = { -it / 6 },
                            ) + fadeOut(tween(200, easing = FastOutSlowInEasing)))
                    } else {
                        (slideInHorizontally(
                            animationSpec = tween(260, easing = FastOutSlowInEasing),
                            initialOffsetX = { -it / 4 },
                        ) + fadeIn(tween(260, easing = FastOutSlowInEasing))) togetherWith
                            (slideOutHorizontally(
                                animationSpec = tween(260, easing = FastOutSlowInEasing),
                                targetOffsetX = { it / 6 },
                            ) + fadeOut(tween(200, easing = FastOutSlowInEasing)))
                    }
                },
                label = "home_on_stream_transition",
            ) { onStream ->
                if (onStream) {
                    OnStreamManagementBody(
                        items = state.localCatalog,
                        sharingEnabled = state.sharingEnabled,
                        onAddFilesClick = onAddFilesClick,
                        onUnshareMedia = onUnshareMedia,
                    )
                } else {
                    Box(modifier = Modifier.fillMaxSize()) {
                        Column(modifier = Modifier.fillMaxSize()) {
                            if (state.isBusy) {
                                LinearProgressIndicator(
                                    modifier = Modifier.fillMaxWidth(),
                                    color = TriangleColors.StreamActiveGreen,
                                    trackColor = TriangleColors.ElevatedSurface,
                                )
                            }

                            if (state.feedEntries.isEmpty()) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .padding(horizontal = 24.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                        Icon(
                                            imageVector = Icons.Default.VideoFile,
                                            contentDescription = null,
                                            tint = TriangleColors.TextSecondary,
                                            modifier = Modifier.size(48.dp),
                                        )
                                        Spacer(modifier = Modifier.height(12.dp))
                                        Text(
                                            text = if (state.peers.isEmpty()) {
                                                "Searching for LAN peers..."
                                            } else {
                                                "No videos available from selected peers"
                                            },
                                            color = TriangleColors.TextPrimary,
                                            fontSize = 15.sp,
                                            fontWeight = FontWeight.Medium,
                                        )
                                        Spacer(modifier = Modifier.height(6.dp))
                                        Text(
                                            text = "Tap + to share videos, or hold + for On Stream",
                                            color = TriangleColors.TextSecondary,
                                            fontSize = 13.sp,
                                        )
                                    }
                                }
                            } else {
                                LazyVerticalGrid(
                                    columns = GridCells.Fixed(2),
                                    state = gridState,
                                    modifier = Modifier.fillMaxSize(),
                                    contentPadding = PaddingValues(
                                        start = 12.dp,
                                        end = 12.dp,
                                        top = 8.dp,
                                        bottom = 92.dp,
                                    ),
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    verticalArrangement = Arrangement.spacedBy(14.dp),
                                ) {
                                    items(
                                        items = state.feedEntries,
                                        key = { "${it.peerNodeId ?: "local"}_${it.item.infohash}" },
                                    ) { entry ->
                                        val thumbState = thumbStates[entry.item.infohash]
                                        LaunchedEffect(entry.item.infohash, thumbState == null) {
                                            if (thumbState == null) {
                                                requestThumbnail(entry)
                                            }
                                        }
                                        VideoGridCard(
                                            entry = entry,
                                            thumbState = thumbState,
                                            onClick = { onOpenMedia(entry) },
                                            modifier = Modifier.animateItem(),
                                        )
                                    }
                                }
                            }
                        }

                        // Auto-hiding + FAB (tap: share SAF, long-press: On Stream Management Centre)
                        AnimatedVisibility(
                            visible = fabVisible,
                            enter = scaleIn(
                                initialScale = 0.8f,
                                animationSpec = spring(
                                    dampingRatio = Spring.DampingRatioMediumBouncy,
                                    stiffness = Spring.StiffnessMedium,
                                ),
                            ) + slideInVertically(
                                initialOffsetY = { it / 2 },
                                animationSpec = tween(220, easing = FastOutSlowInEasing),
                            ) + fadeIn(tween(220)),
                            exit = scaleOut(
                                targetScale = 0.8f,
                                animationSpec = tween(200, easing = FastOutSlowInEasing),
                            ) + slideOutVertically(
                                targetOffsetY = { it / 2 },
                                animationSpec = tween(220, easing = FastOutSlowInEasing),
                            ) + fadeOut(tween(180)),
                            modifier = Modifier
                                .align(Alignment.BottomEnd)
                                .padding(end = 20.dp, bottom = 24.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(56.dp)
                                    .clip(RoundedCornerShape(16.dp))
                                    .background(TriangleColors.FabContainer)
                                    .border(
                                        width = 1.dp,
                                        color = TriangleColors.DividerSubtle,
                                        shape = RoundedCornerShape(16.dp),
                                    )
                                    .combinedClickable(
                                        onClick = onAddFilesClick,
                                        onLongClick = {
                                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                            showOnStreamCenter = true
                                        },
                                    ),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Add,
                                    contentDescription = "Share videos (hold for On Stream)",
                                    tint = TriangleColors.TextPrimary,
                                    modifier = Modifier.size(28.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ThumbnailShimmerBox(modifier: Modifier = Modifier) {
    val transition = rememberInfiniteTransition(label = "thumb_shimmer")
    val shimmerProgress by transition.animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1100, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "shimmer_x",
    )
    val brush = Brush.linearGradient(
        colors = listOf(
            TriangleColors.ThumbnailPlaceholder,
            Color(0xFF232323),
            TriangleColors.ThumbnailPlaceholder,
        ),
        start = Offset(x = -300f + shimmerProgress * 900f, y = 0f),
        end = Offset(x = shimmerProgress * 900f, y = 240f),
    )
    Box(modifier = modifier.background(brush))
}

@Composable
private fun VideoGridCard(
    entry: FeedEntry,
    thumbState: ThumbnailLoadState?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val durationText = remember(entry.item.durationSecs) {
        formatDuration(entry.item.durationSecs)
    }

    val interactionSource = remember { MutableInteractionSource() }
    val isPressed by interactionSource.collectIsPressedAsState()
    val pressScale by animateFloatAsState(
        targetValue = if (isPressed) 0.97f else 1f,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "card_press_scale",
    )

    val loadedBitmap = (thumbState as? ThumbnailLoadState.Loaded)?.bitmap
    val imageAlpha by animateFloatAsState(
        targetValue = if (loadedBitmap != null) 1f else 0f,
        animationSpec = tween(durationMillis = 250, easing = FastOutSlowInEasing),
        label = "thumb_alpha",
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .graphicsLayer {
                scaleX = pressScale
                scaleY = pressScale
            }
            .clip(RoundedCornerShape(10.dp))
            .clickable(
                interactionSource = interactionSource,
                indication = LocalIndication.current,
                onClick = onClick,
            ),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(16f / 9f)
                .clip(RoundedCornerShape(10.dp))
                .background(TriangleColors.ThumbnailPlaceholder),
            contentAlignment = Alignment.Center,
        ) {
            if (thumbState is ThumbnailLoadState.Loading || thumbState == null) {
                ThumbnailShimmerBox(modifier = Modifier.fillMaxSize())
            }

            if (loadedBitmap != null) {
                Image(
                    bitmap = loadedBitmap,
                    contentDescription = entry.item.title,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer { alpha = imageAlpha },
                )
            } else {
                Icon(
                    imageVector = Icons.Default.PlayArrow,
                    contentDescription = null,
                    tint = TriangleColors.TextSecondary.copy(alpha = 0.35f),
                    modifier = Modifier.size(34.dp),
                )
            }

            if (durationText != null) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(6.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(TriangleColors.DurationPillBg)
                        .padding(horizontal = 6.dp, vertical = 2.dp),
                ) {
                    Text(
                        text = durationText,
                        color = TriangleColors.TextPrimary,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.Medium,
                    )
                }
            }
        }

        Spacer(modifier = Modifier.height(6.dp))

        Text(
            text = entry.item.title,
            color = TriangleColors.TextPrimary,
            fontSize = 13.5.sp,
            fontWeight = FontWeight.Medium,
            lineHeight = 17.sp,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )

        Spacer(modifier = Modifier.height(2.dp))

        Text(
            text = entry.peerName,
            color = TriangleColors.TextSecondary,
            fontSize = 11.5.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun OnStreamManagementBody(
    items: List<MediaItem>,
    sharingEnabled: Boolean,
    onAddFilesClick: () -> Unit,
    onUnshareMedia: (String) -> Unit,
) {
    if (items.isEmpty()) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(horizontal = 24.dp),
            contentAlignment = Alignment.Center,
        ) {
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(
                    imageVector = Icons.Default.VideoFile,
                    contentDescription = null,
                    tint = TriangleColors.TextSecondary,
                    modifier = Modifier.size(48.dp),
                )
                Spacer(modifier = Modifier.height(12.dp))
                Text(
                    text = "No videos on stream",
                    color = TriangleColors.TextPrimary,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(modifier = Modifier.height(6.dp))
                Text(
                    text = "Share videos from this phone for LAN peers to stream.",
                    color = TriangleColors.TextSecondary,
                    fontSize = 13.sp,
                )
                Spacer(modifier = Modifier.height(16.dp))
                Button(
                    onClick = onAddFilesClick,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = TriangleColors.CardSurface,
                        contentColor = TriangleColors.TextPrimary,
                    ),
                    shape = RoundedCornerShape(12.dp),
                ) {
                    Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(modifier = Modifier.width(6.dp))
                    Text("Share Videos")
                }
            }
        }
        return
    }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(14.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "on_stream_header") {
            Text(
                text = if (sharingEnabled) {
                    "${items.size} shared • Seeding active"
                } else {
                    "${items.size} shared • Stream paused"
                },
                color = if (sharingEnabled) {
                    TriangleColors.StreamActiveGreen
                } else {
                    TriangleColors.StreamInactiveRed
                },
                fontSize = 12.5.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 2.dp),
            )
        }

        items(items, key = { it.infohash }) { item ->
            Surface(
                color = TriangleColors.CardSurface,
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(76.dp)
                    .animateItem(),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(start = 14.dp, end = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Default.VideoFile,
                        contentDescription = null,
                        tint = TriangleColors.TextSecondary,
                        modifier = Modifier.size(24.dp),
                    )
                    Spacer(modifier = Modifier.width(12.dp))
                    Column(
                        modifier = Modifier.weight(1f),
                        verticalArrangement = Arrangement.Center,
                    ) {
                        Text(
                            text = item.title,
                            color = TriangleColors.TextPrimary,
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Spacer(modifier = Modifier.height(2.dp))
                        val dur = formatDuration(item.durationSecs)
                        val meta = if (dur != null) {
                            "${formatBytes(item.sizeBytes)} • $dur"
                        } else {
                            formatBytes(item.sizeBytes)
                        }
                        Text(
                            text = meta,
                            color = TriangleColors.TextSecondary,
                            fontSize = 12.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    IconButton(onClick = { onUnshareMedia(item.infohash) }) {
                        Icon(
                            imageVector = Icons.Default.Close,
                            contentDescription = "Remove from stream",
                            tint = TriangleColors.TextSecondary,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsDialog(
    state: TriangleUiState,
    onDismiss: () -> Unit,
    onSaveDeviceName: (String) -> Unit,
    onSelectPeer: (String?) -> Unit,
) {
    var draftName by remember(state.deviceName) { mutableStateOf(state.deviceName) }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = TriangleColors.ElevatedSurface,
        titleContentColor = TriangleColors.TextPrimary,
        textContentColor = TriangleColors.TextPrimary,
        title = {
            Text(
                text = "Settings",
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                OutlinedTextField(
                    value = draftName,
                    onValueChange = { draftName = it },
                    singleLine = true,
                    label = { Text("Device Name") },
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedTextColor = TriangleColors.TextPrimary,
                        unfocusedTextColor = TriangleColors.TextPrimary,
                        focusedBorderColor = TriangleColors.TextPrimary,
                        unfocusedBorderColor = TriangleColors.DividerSubtle,
                        focusedLabelColor = TriangleColors.TextSecondary,
                        unfocusedLabelColor = TriangleColors.TextSecondary,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )

                Text(
                    text = "RAM Buffer: ${formatBytes(state.ramCachedBytes)} / ${formatBytes(state.ramCapacityBytes)}",
                    color = TriangleColors.TextSecondary,
                    fontSize = 12.sp,
                )

                HorizontalDivider(color = TriangleColors.DividerSubtle)

                Text(
                    text = "Filter by Device",
                    color = TriangleColors.TextPrimary,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                )

                PeerFilterRow(
                    label = "All Devices (${state.peers.size})",
                    selected = state.selectedPeerId == null,
                    onClick = { onSelectPeer(null) },
                )

                state.peers.forEach { peer ->
                    PeerFilterRow(
                        label = "${peer.deviceName} (${peer.host}:${peer.catalogPort})",
                        selected = state.selectedPeerId == peer.nodeId,
                        onClick = { onSelectPeer(peer.nodeId) },
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val trimmed = draftName.trim()
                    if (trimmed.isNotEmpty() && trimmed != state.deviceName) {
                        onSaveDeviceName(trimmed)
                    }
                    onDismiss()
                },
            ) {
                Icon(
                    imageVector = Icons.Default.Check,
                    contentDescription = null,
                    tint = TriangleColors.TextPrimary,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(modifier = Modifier.width(4.dp))
                Text("Done", color = TriangleColors.TextPrimary)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Cancel", color = TriangleColors.TextSecondary)
            }
        },
    )
}

@Composable
private fun PeerFilterRow(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .background(if (selected) TriangleColors.CardSurface else TriangleColors.ElevatedSurface)
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(
            selected = selected,
            onClick = onClick,
            colors = RadioButtonDefaults.colors(
                selectedColor = TriangleColors.StreamActiveGreen,
                unselectedColor = TriangleColors.TextSecondary,
            ),
        )
        Spacer(modifier = Modifier.width(6.dp))
        Text(
            text = label,
            color = if (selected) TriangleColors.TextPrimary else TriangleColors.TextSecondary,
            fontSize = 13.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
