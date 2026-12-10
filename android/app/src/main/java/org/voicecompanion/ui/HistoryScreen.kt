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
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.voicecompanion.VoiceController
import org.voicecompanion.core.ChatMessage
import org.voicecompanion.core.ChatSession
import java.text.DateFormat
import java.util.Date

/** Chat history from the local SQLite store (synced from the server for stateful backends). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HistoryScreen(controller: VoiceController, onBack: () -> Unit) {
    val active by controller.active.collectAsStateWithLifecycle()
    var sessions by remember { mutableStateOf<List<ChatSession>>(emptyList()) }
    var open by remember { mutableStateOf<ChatSession?>(null) }
    var messages by remember { mutableStateOf<List<ChatMessage>>(emptyList()) }
    var reload by remember { mutableIntStateOf(0) }

    LaunchedEffect(active?.id, reload) {
        sessions = withContext(Dispatchers.IO) { controller.sessions() }
    }
    LaunchedEffect(open?.id) {
        open?.let { s -> messages = withContext(Dispatchers.IO) { controller.messages(s.id) } }
    }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(open?.title?.ifBlank { "Conversation" } ?: "History") },
                navigationIcon = {
                    IconButton(onClick = { if (open != null) open = null else onBack() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                },
                actions = {
                    if (open == null) {
                        if (active?.kind?.stateful == true) IconButton(onClick = { controller.syncHistory(); reload++ }) { Icon(Icons.Filled.Refresh, "Sync from server") }
                        IconButton(onClick = { controller.newChat(); onBack() }) { Icon(Icons.Filled.Add, "New chat") }
                    } else {
                        Text("Continue", Modifier.clickable { controller.openSession(open!!.id); onBack() }.padding(12.dp))
                    }
                },
            )
        },
    ) { pad ->
        val o = open
        if (o == null) {
            LazyColumn(Modifier.padding(pad).fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(sessions, key = { it.id }) { s ->
                    Card(Modifier.fillMaxWidth().clickable { open = s }) {
                        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(s.title.ifBlank { "Untitled" }, style = MaterialTheme.typography.titleMedium)
                                Text(DateFormat.getDateTimeInstance().format(Date(s.updatedAt)), style = MaterialTheme.typography.bodySmall)
                            }
                            IconButton(onClick = { runCatching { controller.core.deleteSession(s.id) }; reload++ }) { Icon(Icons.Filled.Delete, "Delete") }
                        }
                    }
                }
            }
        } else {
            LazyColumn(Modifier.padding(pad).fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(messages, key = { it.id }) { m ->
                    Card(Modifier.fillMaxWidth()) {
                        Column(Modifier.padding(12.dp)) {
                            Text(if (m.role == "user") "You" else "Assistant", style = MaterialTheme.typography.labelMedium)
                            Text(m.content + if (m.interrupted) " …" else "")
                        }
                    }
                }
            }
        }
    }
}
