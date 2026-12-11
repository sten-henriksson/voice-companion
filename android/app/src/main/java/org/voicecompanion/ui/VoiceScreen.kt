package org.voicecompanion.ui

import android.os.SystemClock
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.voicecompanion.TranscriptLine
import org.voicecompanion.VoiceController
import org.voicecompanion.core.VoiceState

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VoiceScreen(controller: VoiceController, onProfiles: () -> Unit, onHistory: () -> Unit) {
    val state by controller.state.collectAsStateWithLifecycle()
    val handsFree by controller.handsFree.collectAsStateWithLifecycle()
    val transcript by controller.transcript.collectAsStateWithLifecycle()
    val profiles by controller.profiles.collectAsStateWithLifecycle()
    val active by controller.active.collectAsStateWithLifecycle()
    val error by controller.error.collectAsStateWithLifecycle()
    val online by controller.online.collectAsStateWithLifecycle()
    val level by controller.level.collectAsStateWithLifecycle()
    var menu by remember { mutableStateOf(false) }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    if (profiles.isEmpty()) {
                        TextButton(onClick = onProfiles) { Text("Add a profile") }
                    } else Box {
                        TextButton(onClick = { menu = true }) { Text(active?.name ?: "Choose a profile") }
                        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                            profiles.forEach { p ->
                                DropdownMenuItem(text = { Text("${p.name} · ${p.kind.label}") }, onClick = { menu = false; controller.selectProfile(p.id) })
                            }
                            DropdownMenuItem(text = { Text("Manage profiles…") }, onClick = { menu = false; onProfiles() })
                        }
                    }
                },
                actions = {
                    IconButton(onClick = onHistory) { Icon(Icons.AutoMirrored.Filled.List, contentDescription = "Chat history") }
                    IconButton(onClick = onProfiles) { Icon(Icons.Filled.Settings, contentDescription = "Profiles and settings") }
                },
            )
        },
    ) { pad ->
        Column(Modifier.padding(pad).fillMaxSize().padding(horizontal = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            if (!online) Banner("Offline — waiting for network", MaterialTheme.colorScheme.errorContainer)
            error?.let { Banner(it, MaterialTheme.colorScheme.errorContainer, onDismiss = controller::clearError) }
            TranscriptList(transcript, Modifier.weight(1f).fillMaxWidth())
            Spacer(Modifier.height(8.dp))
            VoiceOrb(
                state = state,
                level = level,
                modifier = Modifier.size(180.dp),
                // Read the controller's live flows, not the composition snapshot: the press itself
                // changes the state before the release handler runs.
                onPress = {
                    val pressedIn = controller.state.value
                    when (PushToTalk.onPress(pressedIn)) {
                        PushToTalk.PressAction.TALK -> { controller.clearError(); controller.talk() }
                        PushToTalk.PressAction.BARGE_IN -> controller.bargeIn()
                        PushToTalk.PressAction.NONE -> {}
                    }
                    pressedIn
                },
                onRelease = { pressedIn, heldMs ->
                    if (PushToTalk.endOnRelease(pressedIn, controller.state.value, heldMs, controller.handsFree.value)) controller.release()
                },
            )
            Text(
                when {
                    state.busy -> "${state.label} — tap to interrupt"
                    state == VoiceState.IDLE && !handsFree -> "Hold to talk · tap for hands-off"
                    state == VoiceState.LISTENING && !handsFree -> "Listening — release or tap to send"
                    else -> state.label
                },
                style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.Center) {
                Text("Hands-free")
                Spacer(Modifier.width(8.dp))
                Switch(checked = handsFree, onCheckedChange = controller::setHandsFree)
                Spacer(Modifier.width(16.dp))
                Button(onClick = { controller.stop() }, enabled = state != VoiceState.IDLE) { Text("Stop") }
            }
            TextInput(onSend = controller::sendText)
            Spacer(Modifier.height(8.dp))
        }
    }
}

@Composable
private fun Banner(text: String, color: Color, onDismiss: (() -> Unit)? = null) {
    Card(colors = CardDefaults.cardColors(containerColor = color), modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(text, Modifier.weight(1f))
            if (onDismiss != null) TextButton(onClick = onDismiss) { Text("OK") }
        }
    }
}

@Composable
private fun TranscriptList(lines: List<TranscriptLine>, modifier: Modifier) {
    val listState = rememberLazyListState()
    LaunchedEffect(lines.size, lines.lastOrNull()?.text?.length) {
        if (lines.isNotEmpty()) listState.animateScrollToItem(lines.size - 1)
    }
    LazyColumn(modifier, state = listState, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(lines) { l ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = if (l.fromUser) Arrangement.End else Arrangement.Start) {
                Card(
                    colors = CardDefaults.cardColors(
                        containerColor = if (l.fromUser) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceVariant
                    ),
                    modifier = Modifier.fillMaxWidth(0.85f),
                ) {
                    Text(l.text + if (l.interrupted) " …" else "", Modifier.padding(12.dp))
                }
            }
        }
    }
}

@Composable
private fun TextInput(onSend: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
        OutlinedTextField(value = text, onValueChange = { text = it }, placeholder = { Text("Type instead…") }, singleLine = true, modifier = Modifier.weight(1f))
        IconButton(onClick = { onSend(text); text = "" }, enabled = text.isNotBlank()) {
            Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Send")
        }
    }
}

/** Animated orb: breathes when idle, follows mic level when listening, pulses when busy. */
/**
 * [onPress] runs when the finger goes down and returns the state it was pressed in; [onRelease]
 * gets that state and the hold duration. The gesture detector is keyed on Unit (callbacks read via
 * rememberUpdatedState): keying it on the state restarted it mid-press — pressing flips IDLE →
 * LISTENING, which cancelled the hold and fired the release immediately (the on/off glitch).
 */
@Composable
fun VoiceOrb(
    state: VoiceState,
    level: Float,
    modifier: Modifier,
    onPress: () -> VoiceState,
    onRelease: (pressedIn: VoiceState, heldMs: Long) -> Unit,
) {
    val currentOnPress by rememberUpdatedState(onPress)
    val currentOnRelease by rememberUpdatedState(onRelease)
    val infinite = rememberInfiniteTransition(label = "orb")
    val pulse by infinite.animateFloat(
        initialValue = 0.92f, targetValue = 1.06f,
        animationSpec = infiniteRepeatable(tween(if (state.busy) 600 else 1800, easing = LinearEasing), RepeatMode.Reverse), label = "pulse",
    )
    val spin by infinite.animateFloat(0f, 360f, infiniteRepeatable(tween(2400, easing = LinearEasing)), label = "spin")
    val target = when (state) {
        VoiceState.LISTENING -> 1f + level * 0.35f
        VoiceState.IDLE -> pulse * 0.97f
        else -> pulse
    }
    val scale by animateFloatAsState(target, tween(90), label = "scale")
    val color = orbColor(state)
    Box(
        modifier
            .semantics { contentDescription = "Voice button, ${state.label}" }
            .pointerInput(Unit) {
                detectTapGestures(onPress = {
                    val down = SystemClock.uptimeMillis()
                    val pressedIn = currentOnPress()
                    // Released, or cancelled (finger slid off): both end a push-to-talk hold.
                    tryAwaitRelease()
                    currentOnRelease(pressedIn, SystemClock.uptimeMillis() - down)
                })
            },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.fillMaxSize().scale(scale)) {
            drawCircle(Brush.radialGradient(listOf(color.copy(alpha = 0.35f), Color.Transparent)), radius = size.minDimension / 2)
            drawCircle(Brush.radialGradient(listOf(color, color.copy(alpha = 0.6f))), radius = size.minDimension / 3)
            if (state == VoiceState.THINKING || state == VoiceState.TRANSCRIBING) {
                drawArc(Color.White.copy(alpha = 0.7f), startAngle = spin, sweepAngle = 70f, useCenter = false,
                    style = androidx.compose.ui.graphics.drawscope.Stroke(width = 6f),
                    topLeft = androidx.compose.ui.geometry.Offset(size.width / 6, size.height / 6),
                    size = androidx.compose.ui.geometry.Size(size.width * 2 / 3, size.height * 2 / 3))
            }
        }
    }
}
