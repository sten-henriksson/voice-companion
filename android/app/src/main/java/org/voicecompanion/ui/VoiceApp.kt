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

@Composable
fun VoiceApp(controller: VoiceController) {
    var screen by remember { mutableStateOf<Screen>(Screen.Voice) }
    BackHandler(enabled = screen != Screen.Voice) {
        screen = if (screen is Screen.EditProfile) Screen.Profiles else Screen.Voice
    }
    VoiceTheme {
        when (val s = screen) {
            Screen.Voice -> VoiceScreen(controller, onProfiles = { screen = Screen.Profiles }, onHistory = { screen = Screen.History })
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
