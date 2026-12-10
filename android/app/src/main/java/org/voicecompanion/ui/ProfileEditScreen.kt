package org.voicecompanion.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.unit.dp
import org.voicecompanion.VoiceController
import org.voicecompanion.core.Profile
import org.voicecompanion.core.STT_PROVIDERS
import org.voicecompanion.core.TTS_PROVIDERS

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ProfileEditScreen(controller: VoiceController, initial: Profile, isNew: Boolean, onDone: () -> Unit) {
    var p by remember { mutableStateOf(initial) }
    var apiKey by remember { mutableStateOf("") }
    var sttKey by remember { mutableStateOf("") }
    var ttsKey by remember { mutableStateOf("") }
    val errors = p.validate()
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (isNew) "New ${p.kind.label} profile" else "Edit profile") },
                navigationIcon = { IconButton(onClick = onDone) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") } },
            )
        },
    ) { pad ->
        Column(
            Modifier.padding(pad).fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Field("Name", p.name) { p = p.copy(name = it) }
            Field("Base URL", p.baseUrl, KeyboardType.Uri) { p = p.copy(baseUrl = it.trim()) }
            Field(modelLabel(p), p.model) { p = p.copy(model = it.trim()) }
            Secret(if (p.apiKeyRef.isBlank()) "API key / token (optional)" else "API key / token (stored, type to replace)", apiKey) { apiKey = it }
            Field("System prompt (optional)", p.systemPrompt ?: "", singleLine = false) { p = p.copy(systemPrompt = it.ifBlank { null }) }

            Text("Speech-to-text", style = MaterialTheme.typography.titleMedium)
            Choice("STT provider", p.sttProvider, STT_PROVIDERS) { p = p.copy(sttProvider = it) }
            if (p.sttProvider != "on_device") {
                Field("STT base URL (blank = OpenAI)", p.sttBaseUrl ?: "", KeyboardType.Uri) { p = p.copy(sttBaseUrl = it.trim().ifBlank { null }) }
                Secret("STT key (blank = use API key)", sttKey) { sttKey = it }
            }

            Text("Text-to-speech", style = MaterialTheme.typography.titleMedium)
            Choice("TTS provider", p.ttsProvider, TTS_PROVIDERS) { p = p.copy(ttsProvider = it) }
            if (p.ttsProvider != "android") {
                Field("TTS base URL (blank = provider default)", p.ttsBaseUrl ?: "", KeyboardType.Uri) { p = p.copy(ttsBaseUrl = it.trim().ifBlank { null }) }
                Secret("TTS key (blank = use API key)", ttsKey) { ttsKey = it }
            }
            Field(if (p.ttsProvider == "android") "Voice (name or language tag, optional)" else "Voice id", p.voiceId) { p = p.copy(voiceId = it.trim()) }

            errors.forEach { Text(it, color = MaterialTheme.colorScheme.error) }
            Button(
                onClick = { controller.saveProfile(p, apiKey, sttKey, ttsKey); onDone() },
                enabled = errors.isEmpty(),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Save") }
        }
    }
}

private fun modelLabel(p: Profile) = when (p.kind.id) {
    "openclaw" -> "Agent target (openclaw/default, openclaw/<agentId>)"
    "hermes" -> "Model (hermes-agent)"
    else -> "Model"
}

@Composable
private fun Field(label: String, value: String, type: KeyboardType = KeyboardType.Text, singleLine: Boolean = true, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value, onValueChange = onChange, label = { Text(label) }, singleLine = singleLine,
        keyboardOptions = KeyboardOptions(keyboardType = type), modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun Secret(label: String, value: String, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value, onValueChange = onChange, label = { Text(label) }, singleLine = true,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password), modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun Choice(label: String, value: String, options: List<String>, onPick: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { open = true }, modifier = Modifier.fillMaxWidth()) { Text("$label: $value") }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            options.forEach { o -> DropdownMenuItem(text = { Text(o) }, onClick = { open = false; onPick(o) }) }
        }
    }
}
