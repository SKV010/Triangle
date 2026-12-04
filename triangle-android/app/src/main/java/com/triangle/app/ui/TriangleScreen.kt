package com.triangle.app.ui

import android.Manifest
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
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
import androidx.compose.foundation.Canvas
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
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.CreateNewFolder
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.VideoFile
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import com.triangle.app.R
import com.triangle.app.duration.DurationManager
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.MediaItem
import com.triangle.app.ffi.formatBytes
import com.triangle.app.ffi.formatDuration
import com.triangle.app.library.LibraryFolder
import com.triangle.app.service.TriangleUiState
import com.triangle.app.thumbnail.ThumbnailManager
import com.triangle.app.thumbnail.VideoThumbnail
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
fun TriangleScreen(
    state: TriangleUiState,
    onToggleSharing: (Boolean) -> Unit,
    onUpdateDeviceName: (String) -> Unit,
    onSaveSettings: (deviceName: String, ramBufferMb: Int, playVideoInBackground: Boolean, runInBackground: Boolean) -> Unit = { name, _, _, _ ->
        onUpdateDeviceName(name)
    },
    onSelectPeer: (String?) -> Unit,
    onAddFilesClick: () -> Unit,
    onAddLibraryFolder: () -> Unit = {},
    onRemoveLibraryFolder: (String) -> Unit = {},
    onUnshareMedia: (String) -> Unit,
    onOpenMedia: (FeedEntry) -> Unit,
    onClosePlayer: () -> Unit,
    onRefresh: () -> Unit,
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
            ramBufferMb = state.ramBufferMb,
            playVideoInBackground = state.playVideoInBackground,
            onSelectQueueItem = onOpenMedia,
            onClose = onClosePlayer,
            onTelemetry = onPlayerTelemetry,
        )
        return
    }

    var showSettingsDialog by remember { mutableStateOf(false) }
    var showOnStreamCenter by remember { mutableStateOf(false) }
    var refreshTapNonce by remember { mutableIntStateOf(0) }
    val gridState = rememberLazyGridState()
    var fabVisible by remember { mutableStateOf(true) }
    val haptic = LocalHapticFeedback.current
    val peerById = remember(state.peers) { state.peers.associateBy { it.nodeId } }

    if (showOnStreamCenter) {
        BackHandler { showOnStreamCenter = false }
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

    Box(modifier = Modifier.fillMaxSize()) {
        Scaffold(
            containerColor = TriangleColors.OledBlack,
        topBar = {
            AnimatedContent(
                targetState = showOnStreamCenter,
                transitionSpec = {
                    val transform = if (targetState) {
                        slideInHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            initialOffsetX = { it },
                        ) togetherWith slideOutHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            targetOffsetX = { -it / 3 },
                        )
                    } else {
                        slideInHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            initialOffsetX = { -it / 3 },
                        ) togetherWith slideOutHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            targetOffsetX = { it },
                        )
                    }
                    ContentTransform(
                        targetContentEnter = transform.targetContentEnter,
                        initialContentExit = transform.initialContentExit,
                        targetContentZIndex = if (targetState) 1f else -1f,
                    )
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
                    val refreshAnim = remember { Animatable(0f) }
                    LaunchedEffect(refreshTapNonce, state.isRefreshing) {
                        if (state.isRefreshing) {
                            while (true) {
                                refreshAnim.animateTo(
                                    targetValue = refreshAnim.value + 360f,
                                    animationSpec = tween(durationMillis = 650, easing = LinearEasing),
                                )
                            }
                        } else if (refreshTapNonce > 0 || refreshAnim.value % 360f != 0f) {
                            val current = refreshAnim.value
                            val nextTurn = (kotlin.math.floor((current / 360f).toDouble()).toFloat() + 1f) * 360f
                            refreshAnim.animateTo(
                                targetValue = nextTurn,
                                animationSpec = tween(durationMillis = 500, easing = FastOutSlowInEasing),
                            )
                            refreshAnim.snapTo(0f)
                        }
                    }

                    val streamColor by animateColorAsState(
                        targetValue = if (state.sharingEnabled) Color(0xFFE50914) else Color(0xFF8A8A8A),
                        animationSpec = tween(durationMillis = 180),
                        label = "stream_icon_color",
                    )

                    val refreshInteraction = remember { MutableInteractionSource() }
                    val refreshPressed by refreshInteraction.collectIsPressedAsState()
                    val refreshScale by animateFloatAsState(
                        targetValue = if (refreshPressed) 0.9f else 1.0f,
                        animationSpec = spring(dampingRatio = 0.7f, stiffness = Spring.StiffnessMediumLow),
                        label = "refresh_press_scale",
                    )

                    val settingsInteraction = remember { MutableInteractionSource() }
                    val settingsPressed by settingsInteraction.collectIsPressedAsState()
                    val settingsScale by animateFloatAsState(
                        targetValue = if (settingsPressed) 0.9f else 1.0f,
                        animationSpec = spring(dampingRatio = 0.7f, stiffness = Spring.StiffnessMediumLow),
                        label = "settings_press_scale",
                    )
                    val settingsRotation by animateFloatAsState(
                        targetValue = if (showSettingsDialog) 90f else 0f,
                        animationSpec = tween(durationMillis = 250, easing = FastOutSlowInEasing),
                        label = "settings_rotation",
                    )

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
                                BroadcastSignalIcon(
                                    color = streamColor,
                                    modifier = Modifier.size(22.dp),
                                )
                            }
                            IconButton(
                                onClick = {
                                    refreshTapNonce++
                                    ThumbnailManager.refreshFailed()
                                    onRefresh()
                                },
                                interactionSource = refreshInteraction,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Refresh,
                                    contentDescription = "Refresh",
                                    tint = TriangleColors.TextPrimary,
                                    modifier = Modifier.graphicsLayer {
                                        rotationZ = refreshAnim.value
                                        scaleX = refreshScale
                                        scaleY = refreshScale
                                    },
                                )
                            }
                            IconButton(
                                onClick = { showSettingsDialog = true },
                                interactionSource = settingsInteraction,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Settings,
                                    contentDescription = "Settings",
                                    tint = TriangleColors.TextPrimary,
                                    modifier = Modifier.graphicsLayer {
                                        rotationZ = settingsRotation
                                        scaleX = settingsScale
                                        scaleY = settingsScale
                                    },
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
                    val transform = if (targetState) {
                        slideInHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            initialOffsetX = { it },
                        ) togetherWith slideOutHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            targetOffsetX = { -it / 3 },
                        )
                    } else {
                        slideInHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            initialOffsetX = { -it / 3 },
                        ) togetherWith slideOutHorizontally(
                            animationSpec = tween(220, easing = FastOutSlowInEasing),
                            targetOffsetX = { it },
                        )
                    }
                    ContentTransform(
                        targetContentEnter = transform.targetContentEnter,
                        initialContentExit = transform.initialContentExit,
                        targetContentZIndex = if (targetState) 1f else -1f,
                    )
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
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(Color(0xFF0F0F0F)),
                    ) {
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
                                        val peer = entry.peerNodeId?.let { peerById[it] }
                                        val remoteRawUrl = if (peer != null && peer.host.isNotBlank() && peer.catalogPort > 0) {
                                            val formattedHost = if (peer.host.contains(':') && !peer.host.startsWith("[")) {
                                                "[${peer.host}]"
                                            } else {
                                                peer.host
                                            }
                                            "http://$formattedHost:${peer.catalogPort}/raw/${entry.item.infohash.trim().lowercase()}"
                                        } else {
                                            null
                                        }
                                        VideoGridCard(
                                            entry = entry,
                                            remoteRawUrl = remoteRawUrl,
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
                            var showAddMenu by remember { mutableStateOf(false) }
                            Box {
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
                                            onClick = { showAddMenu = true },
                                            onLongClick = {
                                                haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                                showOnStreamCenter = true
                                            },
                                        ),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(
                                        imageVector = Icons.Default.Add,
                                        contentDescription = "Add videos or library folder (hold for On Stream)",
                                        tint = TriangleColors.TextPrimary,
                                        modifier = Modifier.size(28.dp),
                                    )
                                }

                                DropdownMenu(
                                    expanded = showAddMenu,
                                    onDismissRequest = { showAddMenu = false },
                                    offset = DpOffset(x = 0.dp, y = (-8).dp),
                                    containerColor = Color(0xFF161616),
                                    shape = RoundedCornerShape(12.dp),
                                ) {
                                    DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = "Share Video Files",
                                                color = Color.White,
                                                fontSize = 14.sp,
                                            )
                                        },
                                        leadingIcon = {
                                            Icon(
                                                imageVector = Icons.Default.VideoFile,
                                                contentDescription = null,
                                                tint = Color(0xFFD0D0D0),
                                                modifier = Modifier.size(20.dp),
                                            )
                                        },
                                        onClick = {
                                            showAddMenu = false
                                            onAddFilesClick()
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = "Mount Library Folder",
                                                color = Color.White,
                                                fontSize = 14.sp,
                                            )
                                        },
                                        leadingIcon = {
                                            Icon(
                                                imageVector = Icons.Default.CreateNewFolder,
                                                contentDescription = null,
                                                tint = Color(0xFFD0D0D0),
                                                modifier = Modifier.size(20.dp),
                                            )
                                        },
                                        onClick = {
                                            showAddMenu = false
                                            onAddLibraryFolder()
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
        }

        val settingsImeVisible = WindowInsets.isImeVisible
        BackHandler(enabled = showSettingsDialog && !settingsImeVisible) {
            showSettingsDialog = false
        }

        AnimatedVisibility(
            visible = showSettingsDialog,
            enter = slideInHorizontally(
                animationSpec = tween(220, easing = FastOutSlowInEasing),
                initialOffsetX = { it },
            ),
            exit = slideOutHorizontally(
                animationSpec = tween(220, easing = FastOutSlowInEasing),
                targetOffsetX = { it },
            ),
            modifier = Modifier.fillMaxSize(),
        ) {
            FullScreenSettingsScreen(
                state = state,
                onDismiss = { showSettingsDialog = false },
                onSaveSettings = onSaveSettings,
                onSelectPeer = onSelectPeer,
                onAddLibraryFolder = onAddLibraryFolder,
                onRemoveLibraryFolder = onRemoveLibraryFolder,
            )
        }
    }
}

@Composable
private fun VideoGridCard(
    entry: FeedEntry,
    remoteRawUrl: String?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val durationVersion = DurationManager.version
    val resolvedDurationSecs = remember(entry.item.infohash, entry.item.durationSecs, durationVersion) {
        entry.item.durationSecs?.takeIf { it > 0L }
            ?: DurationManager.getCached(context, entry.item.infohash)
    }
    LaunchedEffect(entry.item.infohash, entry.item.durationSecs, remoteRawUrl) {
        DurationManager.resolve(context, entry.item, null, remoteRawUrl)
    }
    val durationText = remember(resolvedDurationSecs) {
        formatDuration(resolvedDurationSecs)
    }

    val interactionSource = remember { MutableInteractionSource() }
    val isPressed by interactionSource.collectIsPressedAsState()
    val pressScale by animateFloatAsState(
        targetValue = if (isPressed) 0.97f else 1f,
        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
        label = "card_press_scale",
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
                .clip(RoundedCornerShape(10.dp)),
        ) {
            VideoThumbnail(
                infohash = entry.item.infohash,
                localUri = null,
                remoteRawUrl = remoteRawUrl,
                modifier = Modifier.fillMaxSize(),
            )

            if (durationText != null) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(6.dp)
                        .clip(RoundedCornerShape(5.dp))
                        .background(TriangleColors.DurationPillBg)
                        .padding(horizontal = 6.dp, vertical = 2.dp),
                ) {
                    Text(
                        text = durationText,
                        color = TriangleColors.TextPrimary,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.Bold,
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
                .background(Color(0xFF0F0F0F))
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
        modifier = Modifier
            .fillMaxSize()
            .background(Color(0xFF0F0F0F)),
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FullScreenSettingsScreen(
    state: TriangleUiState,
    onDismiss: () -> Unit,
    onSaveSettings: (deviceName: String, ramBufferMb: Int, playVideoInBackground: Boolean, runInBackground: Boolean) -> Unit,
    onSelectPeer: (String?) -> Unit,
    onAddLibraryFolder: () -> Unit,
    onRemoveLibraryFolder: (String) -> Unit,
) {
    val context = LocalContext.current
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val isImeVisible = WindowInsets.isImeVisible
    var wasImeVisible by remember { mutableStateOf(false) }
    LaunchedEffect(isImeVisible) {
        if (wasImeVisible && !isImeVisible) {
            focusManager.clearFocus(force = true)
        }
        wasImeVisible = isImeVisible
    }

    var draftName by remember(state.deviceName) { mutableStateOf(state.deviceName) }
    var draftRamMbText by remember(state.ramBufferMb) { mutableStateOf(state.ramBufferMb.toString()) }
    var draftPlayInBg by remember(state.playVideoInBackground) { mutableStateOf(state.playVideoInBackground) }
    var draftRunInBg by remember(state.runInBackground) { mutableStateOf(state.runInBackground) }

    val notificationPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { _ -> }

    val dismissWithKeyboardCleared = {
        focusManager.clearFocus(force = true)
        keyboardController?.hide()
        onDismiss()
    }

    val saveAndClose = {
        focusManager.clearFocus(force = true)
        keyboardController?.hide()
        val parsedRam = (draftRamMbText.toIntOrNull() ?: state.ramBufferMb).coerceAtLeast(8)
        onSaveSettings(draftName, parsedRam, draftPlayInBg, draftRunInBg)
        onDismiss()
    }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = Color.White,
        unfocusedTextColor = Color.White,
        cursorColor = Color.White,
        focusedBorderColor = Color(0xFF8E8E8E),
        unfocusedBorderColor = Color(0x24FFFFFF),
        focusedLabelColor = Color(0xFF8E8E8E),
        unfocusedLabelColor = Color(0xFF8E8E8E),
    )

    val switchColors = SwitchDefaults.colors(
        checkedThumbColor = Color.White,
        checkedTrackColor = Color(0xFF3A3A3A),
        checkedBorderColor = Color.Transparent,
        uncheckedThumbColor = Color(0xFF8E8E8E),
        uncheckedTrackColor = Color(0xFF222222),
        uncheckedBorderColor = Color(0xFF3A3A3A),
    )

    Surface(
        color = Color(0xFF0F0F0F),
        modifier = Modifier.fillMaxSize(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .navigationBarsPadding(),
        ) {
            // Top Header Bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(56.dp)
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = dismissWithKeyboardCleared) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                        contentDescription = "Back",
                        tint = Color.White,
                    )
                }
                Text(
                    text = "Settings",
                    color = Color.White,
                    fontSize = 18.sp,
                    fontWeight = FontWeight.Medium,
                    modifier = Modifier
                        .weight(1f)
                        .padding(start = 8.dp),
                )
                TextButton(onClick = saveAndClose) {
                    Text(
                        text = "Save",
                        color = Color.White,
                        fontSize = 15.sp,
                        fontWeight = FontWeight.Medium,
                    )
                }
            }

            // Scrollable Settings Body
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(22.dp),
            ) {
                // Device Section
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Device",
                        color = Color(0xFF8E8E8E),
                        fontSize = 12.5.sp,
                        fontWeight = FontWeight.Medium,
                        modifier = Modifier.padding(start = 4.dp),
                    )
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(Color(0xFF161616))
                            .padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(14.dp),
                    ) {
                        OutlinedTextField(
                            value = draftName,
                            onValueChange = { draftName = it },
                            singleLine = true,
                            label = { Text("Device Name") },
                            shape = RoundedCornerShape(10.dp),
                            colors = fieldColors,
                            modifier = Modifier.fillMaxWidth(),
                        )

                        OutlinedTextField(
                            value = draftRamMbText,
                            onValueChange = { input ->
                                draftRamMbText = input.filter { it.isDigit() }.take(5)
                            },
                            singleLine = true,
                            label = { Text("RAM Buffer (min 8 MB)") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            textStyle = TextStyle(fontFeatureSettings = "tnum"),
                            trailingIcon = {
                                Text(
                                    text = "MB",
                                    color = Color(0xFF8E8E8E),
                                    fontSize = 14.sp,
                                    fontWeight = FontWeight.Medium,
                                    modifier = Modifier.padding(end = 14.dp),
                                )
                            },
                            shape = RoundedCornerShape(10.dp),
                            colors = fieldColors,
                            modifier = Modifier
                                .fillMaxWidth()
                                .onFocusChanged { focusState ->
                                    if (!focusState.isFocused) {
                                        val parsed = draftRamMbText.toIntOrNull()
                                        if (parsed == null || parsed < 8) {
                                            draftRamMbText = "8"
                                        }
                                    }
                                },
                        )
                    }
                }

                // Background Section
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Background",
                        color = Color(0xFF8E8E8E),
                        fontSize = 12.5.sp,
                        fontWeight = FontWeight.Medium,
                        modifier = Modifier.padding(start = 4.dp),
                    )
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(Color(0xFF161616))
                            .padding(horizontal = 16.dp, vertical = 6.dp),
                    ) {
                        SettingsToggleRow(
                            title = "Play video in background",
                            subtitle = "Keep audio playing when leaving the app or locking screen",
                            checked = draftPlayInBg,
                            switchColors = switchColors,
                            onCheckedChange = { draftPlayInBg = it },
                        )
                        SettingsToggleRow(
                            title = "Run triangle in background",
                            subtitle = "Keep LAN sharing and peer discovery active in background",
                            checked = draftRunInBg,
                            switchColors = switchColors,
                            onCheckedChange = { enabled ->
                                draftRunInBg = enabled
                                if (enabled && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                    val granted = ContextCompat.checkSelfPermission(
                                        context,
                                        Manifest.permission.POST_NOTIFICATIONS,
                                    ) == PackageManager.PERMISSION_GRANTED
                                    if (!granted) {
                                        notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                                    }
                                }
                            },
                        )
                    }
                }

                // Library Section
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = "Library",
                            color = Color(0xFF8E8E8E),
                            fontSize = 12.5.sp,
                            fontWeight = FontWeight.Medium,
                        )
                        Row(
                            modifier = Modifier
                                .clip(RoundedCornerShape(8.dp))
                                .clickable(onClick = onAddLibraryFolder)
                                .padding(horizontal = 8.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Default.Add,
                                contentDescription = null,
                                tint = Color.White,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = "Add Folder",
                                color = Color.White,
                                fontSize = 12.5.sp,
                                fontWeight = FontWeight.Medium,
                            )
                        }
                    }
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(Color(0xFF161616))
                            .padding(8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        if (state.libraryFolders.isEmpty()) {
                            Text(
                                text = "No folders mounted",
                                color = Color(0xFF8E8E8E),
                                fontSize = 13.5.sp,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 10.dp),
                            )
                        } else {
                            state.libraryFolders.forEach { folder ->
                                LibraryFolderRow(
                                    folder = folder,
                                    onRemove = { onRemoveLibraryFolder(folder.treeUri) },
                                )
                            }
                        }
                    }
                }

                // Filter by Device Section
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = "Filter by Device",
                        color = Color(0xFF8E8E8E),
                        fontSize = 12.5.sp,
                        fontWeight = FontWeight.Medium,
                        modifier = Modifier.padding(start = 4.dp),
                    )
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(12.dp))
                            .background(Color(0xFF161616))
                            .padding(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        PeerFilterRow(
                            title = "All Devices (${state.peers.size})",
                            subtitle = null,
                            selected = state.selectedPeerId == null,
                            onClick = { onSelectPeer(null) },
                        )

                        state.peers.forEach { peer ->
                            PeerFilterRow(
                                title = peer.deviceName,
                                subtitle = "${peer.host}:${peer.catalogPort}",
                                selected = state.selectedPeerId == peer.nodeId,
                                onClick = { onSelectPeer(peer.nodeId) },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LibraryFolderRow(
    folder: LibraryFolder,
    onRemove: () -> Unit,
) {
    val countLabel = if (folder.videoCount == 1) "1 video" else "${folder.videoCount} videos"
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .padding(start = 10.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.Default.Folder,
            contentDescription = null,
            tint = Color(0xFFB0B0B0),
            modifier = Modifier.size(20.dp),
        )
        Spacer(modifier = Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = folder.displayName,
                color = Color.White,
                fontSize = 14.5.sp,
                fontWeight = FontWeight.Normal,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(modifier = Modifier.height(2.dp))
            Text(
                text = countLabel,
                color = Color(0xFF8E8E8E),
                fontSize = 12.sp,
                maxLines = 1,
                style = TextStyle(fontFeatureSettings = "tnum"),
            )
        }
        IconButton(
            onClick = onRemove,
            modifier = Modifier.size(36.dp),
        ) {
            Icon(
                imageVector = Icons.Default.Close,
                contentDescription = "Unmount ${folder.displayName}",
                tint = Color(0xFF8E8E8E),
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

@Composable
private fun PeerFilterRow(
    title: String,
    subtitle: String?,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val rowBg by animateColorAsState(
        targetValue = if (selected) Color(0xFF262626) else Color.Transparent,
        animationSpec = tween(140),
        label = "peer_filter_bg",
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(rowBg)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                color = if (selected) Color.White else Color(0xFFD0D0D0),
                fontSize = 14.5.sp,
                fontWeight = if (selected) FontWeight.Medium else FontWeight.Normal,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null) {
                Spacer(modifier = Modifier.height(2.dp))
                Text(
                    text = subtitle,
                    color = Color(0xFF8E8E8E),
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    style = TextStyle(fontFeatureSettings = "tnum"),
                )
            }
        }
        Spacer(modifier = Modifier.width(12.dp))
        if (selected) {
            Box(
                modifier = Modifier
                    .size(20.dp)
                    .clip(CircleShape)
                    .background(Color(0xFF3A3A3A)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Default.Check,
                    contentDescription = "Selected",
                    tint = Color.White,
                    modifier = Modifier.size(14.dp),
                )
            }
        } else {
            Box(
                modifier = Modifier
                    .size(20.dp)
                    .border(1.5.dp, Color(0xFF4D4D4D), CircleShape),
            )
        }
    }
}

@Composable
private fun SettingsToggleRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    switchColors: androidx.compose.material3.SwitchColors,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable { onCheckedChange(!checked) }
            .padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                color = Color.White,
                fontSize = 14.5.sp,
                fontWeight = FontWeight.Normal,
            )
            Spacer(modifier = Modifier.height(2.dp))
            Text(
                text = subtitle,
                color = Color(0xFF8E8E8E),
                fontSize = 12.sp,
                lineHeight = 16.sp,
            )
        }
        Spacer(modifier = Modifier.width(14.dp))
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = switchColors,
        )
    }
}

/**
 * Exact 1:1 broadcast signal icon matching `triangle-desktop`'s `draw_broadcast_signal_icon`
 * (center solid dot + 3 symmetric curved signal arcs on left and right).
 */
@Composable
private fun BroadcastSignalIcon(
    color: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        val scale = size.minDimension / 22f
        val cx = size.width / 2f
        val cy = size.height / 2f
        drawCircle(
            color = color,
            radius = 2.4f * scale,
            center = Offset(cx, cy),
        )
        val strokeWidth = 1.9f * scale
        val radii = floatArrayOf(5.0f * scale, 7.6f * scale, 10.2f * scale)
        for (r in radii) {
            val topLeft = Offset(cx - r, cy - r)
            val arcSize = Size(r * 2f, r * 2f)
            // Right curved arc (-48 deg to +48 deg)
            drawArc(
                color = color,
                startAngle = -48f,
                sweepAngle = 96f,
                useCenter = false,
                topLeft = topLeft,
                size = arcSize,
                style = Stroke(width = strokeWidth, cap = StrokeCap.Round),
            )
            // Left curved arc (132 deg to 228 deg)
            drawArc(
                color = color,
                startAngle = 132f,
                sweepAngle = 96f,
                useCenter = false,
                topLeft = topLeft,
                size = arcSize,
                style = Stroke(width = strokeWidth, cap = StrokeCap.Round),
            )
        }
    }
}
