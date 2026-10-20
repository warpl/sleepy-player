package app.sleepyplayer.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

// The desktop app's "Midnight" colors.
private val Accent = Color(0xFFFF2A4A)
private val Colors = darkColorScheme(
    primary = Accent,
    onPrimary = Color.White,
    background = Color(0xFF0E0E10),
    onBackground = Color(0xFFF2F2F5),
    surface = Color(0xFF131316),
    onSurface = Color(0xFFF2F2F5),
    surfaceVariant = Color(0xFF1C1C21),
    onSurfaceVariant = Color(0xFF9A9AA6),
    secondaryContainer = Color(0xFF2A1218),
    onSecondaryContainer = Color(0xFFFFB3BF),
)

@Composable
fun SleepyTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = Colors, content = content)
}
