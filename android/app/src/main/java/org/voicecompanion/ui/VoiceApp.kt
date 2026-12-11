package org.voicecompanion.ui

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import org.voicecompanion.VoiceController
import org.voicecompanion.core.Profile

sealed interface Screen {
    data object Voice : Screen
    data object Profiles : Screen
    data class EditProfile(val profile: Profile, val isNew: Boolean) : Screen
    data object History : Screen
}

/**
 * [overLockScreen]: shown over the keyguard after an assistant/voice-command launch. Only the voice
 * screen is reachable then; profiles (API keys) and history go through [requireUnlock] first.
 */
@Composable
fun VoiceApp(
    controller: VoiceController,
    overLockScreen: Boolean = false,
    requireUnlock: (() -> Unit) -> Unit = { it() },
) {
    var screen by remember { mutableStateOf<Screen>(Screen.Voice) }
    // Derived, not an effect: a sensitive screen must never render for even one frame over the keyguard.
    val current = if (overLockScreen) Screen.Voice else screen
    BackHandler(enabled = current != Screen.Voice) {
        screen = if (screen is Screen.EditProfile) Screen.Profiles else Screen.Voice
    }
    VoiceTheme {
        when (val s = current) {
            Screen.Voice -> VoiceScreen(
                controller,
                onProfiles = { requireUnlock { screen = Screen.Profiles } },
                onHistory = { requireUnlock { screen = Screen.History } },
            )
            Screen.Profiles -> ProfilesScreen(
                controller,
                onBack = { screen = Screen.Voice },
                onEdit = { p, isNew -> screen = Screen.EditProfile(p, isNew) },
            )
            is Screen.EditProfile -> ProfileEditScreen(controller, s.profile, s.isNew, onDone = { screen = Screen.Profiles })
            Screen.History -> HistoryScreen(controller, onBack = { screen = Screen.Voice })
        }
    }
}
