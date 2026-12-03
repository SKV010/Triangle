package com.triangle.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

object TriangleColors {
    val OledBlack = Color(0xFF000000)
    val ElevatedSurface = Color(0xFF121212)
    val CardSurface = Color(0xFF181818)
    val ThumbnailPlaceholder = Color(0xFF141414)
    val DurationPillBg = Color(0xCC000000)
    val TextPrimary = Color(0xFFFFFFFF)
    val TextSecondary = Color(0xFF9E9E9E)
    val StreamActiveGreen = Color(0xFF1B7A2B)
    val StreamInactiveRed = Color(0xFFE53935)
    val DividerSubtle = Color(0xFF222222)
    val FabContainer = Color(0xFF212121)
}

private val TriangleOledColors = darkColorScheme(
    primary = Color(0xFFFF8800),
    onPrimary = Color(0xFF000000),
    primaryContainer = Color(0xFF2A1800),
    onPrimaryContainer = Color(0xFFFFD8B0),
    secondary = TriangleColors.StreamActiveGreen,
    onSecondary = TriangleColors.TextPrimary,
    background = TriangleColors.OledBlack,
    onBackground = TriangleColors.TextPrimary,
    surface = TriangleColors.OledBlack,
    onSurface = TriangleColors.TextPrimary,
    surfaceVariant = TriangleColors.CardSurface,
    onSurfaceVariant = TriangleColors.TextSecondary,
    error = TriangleColors.StreamInactiveRed,
    onError = TriangleColors.TextPrimary,
    outline = TriangleColors.DividerSubtle,
)

@Composable
fun TriangleTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = TriangleOledColors,
        content = content,
    )
}
