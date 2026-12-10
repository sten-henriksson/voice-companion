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
import androidx.compose.material3.Card
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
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
    var addMenu by remember { mutableStateOf(false) }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Profiles") },
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            )
        },
        floatingActionButton = {
            ExtendedFloatingActionButton(onClick = { addMenu = true }, icon = { Icon(Icons.Filled.Add, null) }, text = { Text("Add profile") })
            DropdownMenu(expanded = addMenu, onDismissRequest = { addMenu = false }) {
                BackendKind.entries.forEach { k ->
                    DropdownMenuItem(text = { Text(k.label) }, onClick = {
                        addMenu = false
                        runCatching { controller.newProfile(k) }.onSuccess { onEdit(it, true) }.onFailure { controller.report(it) }
                    })
                }
            }
        },
    ) { pad ->
        if (profiles.isEmpty()) {
            Column(Modifier.padding(pad).fillMaxSize().padding(24.dp), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
                Text("No profiles yet", style = MaterialTheme.typography.titleLarge)
                Text("Add an OpenClaw gateway, a Hermes agent or any OpenAI-compatible server.", Modifier.padding(top = 8.dp))
            }
        }
        LazyColumn(Modifier.padding(pad).fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
        }
    }
}
