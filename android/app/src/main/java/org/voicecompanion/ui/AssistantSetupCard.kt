package org.voicecompanion.ui

import android.app.role.RoleManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.PowerManager
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect

/** "Assistant & lock screen" readiness: default-assistant role and battery-optimisation exemption. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AssistantSetupCard(modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var tick by remember { mutableIntStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { tick++ } // re-check after returning from Settings
    val isAssistant = remember(tick) { isDefaultAssistant(context) }
    val unrestricted = remember(tick) { isBatteryUnrestricted(context) }

    Card(modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("Assistant & lock screen", style = MaterialTheme.typography.titleMedium)
            Text(
                "Set Voice Companion as Digital assistant app to start it by holding the power button, even when locked. " +
                    "Unrestricted battery keeps long conversations alive with the screen off.",
                style = MaterialTheme.typography.bodySmall,
            )
            Text(
                (if (isAssistant) "✓ Default assistant" else "✗ Not the default assistant") + "   " +
                    (if (unrestricted) "✓ Battery unrestricted" else "✗ Battery optimised"),
                style = MaterialTheme.typography.bodyMedium,
                modifier = Modifier.padding(top = 4.dp),
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = { openAssistantSettings(context) }) { Text("Default assistant") }
                OutlinedButton(onClick = { openBatterySettings(context) }) { Text("Battery") }
            }
        }
    }
}

private fun isDefaultAssistant(context: Context): Boolean = runCatching {
    context.getSystemService(RoleManager::class.java).isRoleHeld(RoleManager.ROLE_ASSISTANT)
}.getOrDefault(false)

private fun isBatteryUnrestricted(context: Context): Boolean = runCatching {
    context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)
}.getOrDefault(false)

private fun openFirst(context: Context, vararg intents: Intent) {
    for (i in intents) {
        try {
            context.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        } catch (_: ActivityNotFoundException) {
        } catch (_: SecurityException) {
        }
    }
}

/** Pixel: "Digital assistant app" lives under Default apps; voice-input settings lead there too. */
private fun openAssistantSettings(context: Context) = openFirst(
    context,
    Intent(Settings.ACTION_VOICE_INPUT_SETTINGS),
    Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS),
    Intent(Settings.ACTION_SETTINGS),
)

/** The exemption list needs no special permission (unlike the direct request dialog). */
private fun openBatterySettings(context: Context) = openFirst(
    context,
    Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
    Intent(Settings.ACTION_SETTINGS),
)
