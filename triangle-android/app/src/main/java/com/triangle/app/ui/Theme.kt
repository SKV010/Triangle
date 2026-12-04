package com.triangle.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import com.triangle.app.R

val ComfortaaFontFamily = FontFamily(
    Font(R.font.comfortaa_light, FontWeight.Light),
    Font(R.font.comfortaa_regular, FontWeight.Normal),
    Font(R.font.comfortaa_regular, FontWeight.Medium),
    Font(R.font.comfortaa_bold, FontWeight.SemiBold),
    Font(R.font.comfortaa_bold, FontWeight.Bold),
)

private val DefaultTypography = Typography()
private val TriangleTypography = Typography(
    displayLarge = DefaultTypography.displayLarge.copy(fontFamily = ComfortaaFontFamily),
    displayMedium = DefaultTypography.displayMedium.copy(fontFamily = ComfortaaFontFamily),
    displaySmall = DefaultTypography.displaySmall.copy(fontFamily = ComfortaaFontFamily),
    headlineLarge = DefaultTypography.headlineLarge.copy(fontFamily = ComfortaaFontFamily),
    headlineMedium = DefaultTypography.headlineMedium.copy(fontFamily = ComfortaaFontFamily),
    headlineSmall = DefaultTypography.headlineSmall.copy(fontFamily = ComfortaaFontFamily),
    titleLarge = DefaultTypography.titleLarge.copy(fontFamily = ComfortaaFontFamily),
    titleMedium = DefaultTypography.titleMedium.copy(fontFamily = ComfortaaFontFamily),
    titleSmall = DefaultTypography.titleSmall.copy(fontFamily = ComfortaaFontFamily),
    bodyLarge = DefaultTypography.bodyLarge.copy(fontFamily = ComfortaaFontFamily),
    bodyMedium = DefaultTypography.bodyMedium.copy(fontFamily = ComfortaaFontFamily),
    bodySmall = DefaultTypography.bodySmall.copy(fontFamily = ComfortaaFontFamily),
    labelLarge = DefaultTypography.labelLarge.copy(fontFamily = ComfortaaFontFamily),
    labelMedium = DefaultTypography.labelMedium.copy(fontFamily = ComfortaaFontFamily),
    labelSmall = DefaultTypography.labelSmall.copy(fontFamily = ComfortaaFontFamily),
)

object TriangleColors {
    val OledBlack = Color(0xFF000000)
    val ElevatedSurface = Color(0xFF121212)
    val CardSurface = Color(0xFF181818)
    val ThumbnailPlaceholder = Color(0xFF141414)
    val DurationPillBg = Color(0xCC0F0F0F)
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
        typography = TriangleTypography,
        content = content,
    )
}
