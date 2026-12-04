package com.triangle.app.thumbnail

import android.net.Uri
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp

@Composable
fun VideoThumbnail(
    infohash: String,
    localUri: Uri?,
    remoteRawUrl: String?,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val retryVersion = ThumbnailManager.retryVersion
    var bitmap by remember(infohash) {
        mutableStateOf(ThumbnailManager.getCached(infohash))
    }

    LaunchedEffect(infohash, localUri, remoteRawUrl, retryVersion) {
        if (bitmap == null || bitmap?.isRecycled == true) {
            bitmap = ThumbnailManager.load(context, infohash, localUri, remoteRawUrl)
        }
    }

    val imageAlpha by animateFloatAsState(
        targetValue = if (bitmap != null) 1f else 0f,
        animationSpec = tween(durationMillis = 180),
        label = "video_thumbnail_fade",
    )

    Box(
        modifier = modifier.background(Color(0xFF161616)),
        contentAlignment = Alignment.Center,
    ) {
        val loaded = bitmap
        if (loaded != null && !loaded.isRecycled) {
            Image(
                bitmap = loaded.asImageBitmap(),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier
                    .fillMaxSize()
                    .graphicsLayer { alpha = imageAlpha },
            )
        } else {
            Icon(
                imageVector = Icons.Default.PlayArrow,
                contentDescription = null,
                tint = Color(0x599E9E9E),
                modifier = Modifier.size(34.dp),
            )
        }
    }
}
