package org.voicecompanion.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.voicecompanion.VoiceController
import org.voicecompanion.core.BackendKind
import org.voicecompanion.core.Profile

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ProfilesScreen(controller: VoiceController, onBack: () -> Unit, onEdit: (Profile, Boolean) -> Unit) {
    val profiles by controller.profiles.collectAsStateWithLifecycle()
    val active by controller.active.collectAsStateWithLifecycle()
    val error by controller.error.collectAsStateWithLifecycle()
    var chooseBackend by remember { mutableStateOf(false) }

    if (chooseBackend) {
        BackendPicker(
            onDismiss = { chooseBackend = false },
            onPick = { k ->
                chooseBackend = false
                runCatching { controller.newProfile(k) }
                    .onSuccess { onEdit(it, true) }
                    .onFailure { controller.report(it) }
            },
        )
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Profiles") },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            )
        },
        floatingActionButton = {
            if (profiles.isNotEmpty()) {
                ExtendedFloatingActionButton(
                    onClick = { chooseBackend = true },
                    icon = { Icon(Icons.Filled.Add, null) },
                    text = { Text("Add profile") },
                )
            }
        },
    ) { pad ->
        Column(Modifier.padding(pad).fillMaxSize()) {
            error?.let { ErrorBanner(it, onDismiss = controller::clearError) }
            if (profiles.isEmpty()) {
                Column(
                    Modifier.fillMaxSize().padding(24.dp),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text("No profiles yet", style = MaterialTheme.typography.titleLarge)
                    Text(
                        "Add an OpenClaw gateway, a Hermes agent or any OpenAI-compatible server.",
                        Modifier.padding(top = 8.dp, bottom = 24.dp),
                    )
                    Button(onClick = { chooseBackend = true }) {
                        Icon(Icons.Filled.Add, null)
                        Text("Add profile", Modifier.padding(start = 8.dp))
                    }
                    AssistantSetupCard(Modifier.padding(top = 32.dp))
                }
            } else {
                LazyColumn(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(profiles, key = { it.id }) { p ->
                        Card(Modifier.fillMaxWidth().clickable { onEdit(p, false) }) {
                            Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(p.name, style = MaterialTheme.typography.titleMedium)
                                    Text("${p.kind.label} · ${p.baseUrl}", style = MaterialTheme.typography.bodySmall)
                                    Text("STT ${p.sttProvider} · TTS ${p.ttsProvider}", style = MaterialTheme.typography.bodySmall)
                                }
                                if (active?.id == p.id) Icon(Icons.Filled.Check, "Active")
                                else IconButton(onClick = { controller.selectProfile(p.id) }) { Icon(Icons.Filled.Check, "Make active") }
                                IconButton(onClick = { controller.deleteProfile(p) }) { Icon(Icons.Filled.Delete, "Delete") }
                            }
                        }
                    }
                    item(key = "assistant-setup") { AssistantSetupCard(Modifier.padding(top = 8.dp, bottom = 88.dp)) }
                }
            }
        }
    }
}

@Composable
private fun BackendPicker(onDismiss: () -> Unit, onPick: (BackendKind) -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Choose backend") },
        text = {
            Column {
                BackendKind.entries.forEach { k ->
                    ListItem(
                        headlineContent = { Text(k.label) },
                        supportingContent = { Text(backendBlurb(k)) },
                        modifier = Modifier.fillMaxWidth().clickable { onPick(k) },
                    )
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

private fun backendBlurb(k: BackendKind) = when (k) {
    BackendKind.OPENCLAW -> "OpenClaw gateway agent, keeps server-side chat history"
    BackendKind.HERMES -> "Hermes agent API server, keeps server-side chat history"
    BackendKind.OPENAI_COMPAT -> "Any OpenAI-compatible /v1/chat/completions server"
    BackendKind.ANTHROPIC -> "Anthropic Messages API"
    BackendKind.GEMINI -> "Google Gemini API"
}

@Composable
private fun ErrorBanner(text: String, onDismiss: () -> Unit) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
    ) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(text, Modifier.weight(1f))
            TextButton(onClick = onDismiss) { Text("OK") }
        }
    }
}
