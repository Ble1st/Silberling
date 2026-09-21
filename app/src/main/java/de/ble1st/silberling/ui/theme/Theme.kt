package de.ble1st.silberling.ui.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

private val Steel80 = Color(0xFFD5DCE6)
private val Steel40 = Color(0xFF37474F)
private val Slate90 = Color(0xFFF4F6F8)
private val Slate10 = Color(0xFF1A1D1F)

private val LightColors = lightColorScheme(
    primary = Color(0xFF41586A),
    onPrimary = Color.White,
    primaryContainer = Steel80,
    onPrimaryContainer = Color(0xFF0E1A24),
    secondary = Color(0xFF5A6570),
    background = Slate90,
    surface = Slate90,
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFFA9C3D6),
    onPrimary = Steel40,
    primaryContainer = Color(0xFF2C4152),
    onPrimaryContainer = Steel80,
    secondary = Color(0xFFBFC8D1),
    background = Slate10,
    surface = Slate10,
)

@Composable
fun SilberlingTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = true,
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val colorScheme = when {
        dynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ->
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        darkTheme -> DarkColors
        else -> LightColors
    }

    MaterialTheme(
        colorScheme = colorScheme,
        typography = SilberlingTypography,
        content = content,
    )
}
