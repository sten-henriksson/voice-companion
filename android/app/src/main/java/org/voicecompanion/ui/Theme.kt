package org.voicecompanion.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import org.voicecompanion.core.VoiceState

private val Dark = darkColorScheme(primary = Color(0xFF8AB4FF), secondary = Color(0xFF7FE0C2), background = Color(0xFF0E1116), surface = Color(0xFF161B22))
private val Light = lightColorScheme(primary = Color(0xFF2F5BD3), secondary = Color(0xFF0F9D7A))

@Composable
fun VoiceTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) Dark else Light, content = content)
}

/** Orb colour per state. */
fun orbColor(s: VoiceState): Color = when (s) {
    VoiceState.IDLE -> Color(0xFF5B6575)
    VoiceState.LISTENING -> Color(0xFF3DDC97)
    VoiceState.TRANSCRIBING -> Color(0xFF4FC3F7)
    VoiceState.THINKING -> Color(0xFFB388FF)
    VoiceState.SPEAKING -> Color(0xFF8AB4FF)
}
