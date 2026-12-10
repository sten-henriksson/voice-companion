//! Gapless playback queue shared between the pipeline (producer) and the platform audio
//! thread (consumer). `flush()` drops everything instantly for barge-in.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AudioPayload {
    /// Raw 16-bit little-endian mono PCM.
    Pcm16 { sample_rate: u32, samples: Vec<i16> },
    /// Encoded audio (mp3/ogg/wav) for the platform decoder.
    Encoded { mime: String, bytes: Vec<u8> },
    /// Text for the platform TTS engine (Android TextToSpeech fallback).
    PlatformTts { text: String, voice_id: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioChunk {
    pub turn: u64,
    pub seq: u32,
    /// The sentence this chunk speaks (for captions).
    pub text: String,
    pub payload: AudioPayload,
}

#[derive(Debug, Default)]
struct Inner {
    queue: VecDeque<AudioChunk>,
    generation: u64,
    /// Set when the producer has no more chunks for the current turn.
    closed: bool,
}

#[derive(Debug, Default)]
pub struct PlaybackQueue {
    inner: Mutex<Inner>,
    cv: Condvar,
}

impl PlaybackQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current generation; chunks pushed with an older generation are dropped.
    pub fn generation(&self) -> u64 {
        self.inner.lock().unwrap().generation
    }

    /// Enqueues a chunk if `generation` is still current. Returns whether it was accepted.
    pub fn push(&self, generation: u64, chunk: AudioChunk) -> bool {
        let mut g = self.inner.lock().unwrap();
        if g.generation != generation {
            return false;
        }
        g.closed = false;
        g.queue.push_back(chunk);
        self.cv.notify_all();
        true
    }

    /// Marks the end of the current turn's audio.
    pub fn close(&self, generation: u64) {
        let mut g = self.inner.lock().unwrap();
        if g.generation == generation {
            g.closed = true;
            self.cv.notify_all();
        }
    }

    /// Drops all queued audio and invalidates in-flight producers. Returns the new generation.
    pub fn flush(&self) -> u64 {
        let mut g = self.inner.lock().unwrap();
        g.queue.clear();
        g.generation += 1;
        g.closed = false;
        self.cv.notify_all();
        g.generation
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True when the producer closed the turn and every chunk was taken.
    pub fn is_drained(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.closed && g.queue.is_empty()
    }

    pub fn try_pop(&self) -> Option<AudioChunk> {
        self.inner.lock().unwrap().queue.pop_front()
    }

    /// Blocks up to `timeout` for the next chunk (platform audio thread).
    pub fn pop_timeout(&self, timeout: Duration) -> Option<AudioChunk> {
        let g = self.inner.lock().unwrap();
        let (mut g, _) = self
            .cv
            .wait_timeout_while(g, timeout, |g| g.queue.is_empty() && !g.closed)
            .unwrap();
        g.queue.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn chunk(seq: u32) -> AudioChunk {
        AudioChunk {
            turn: 1,
            seq,
            text: format!("s{seq}"),
            payload: AudioPayload::PlatformTts {
                text: "x".into(),
                voice_id: String::new(),
            },
        }
    }

    #[test]
    fn fifo_and_drain() {
        let q = PlaybackQueue::new();
        let g = q.generation();
        assert!(q.push(g, chunk(0)));
        assert!(q.push(g, chunk(1)));
        assert!(!q.is_drained());
        q.close(g);
        assert_eq!(q.try_pop().unwrap().seq, 0);
        assert_eq!(q.try_pop().unwrap().seq, 1);
        assert!(q.is_drained());
    }

    #[test]
    fn flush_drops_queue_and_stale_producers() {
        let q = PlaybackQueue::new();
        let g = q.generation();
        q.push(g, chunk(0));
        q.push(g, chunk(1));
        let g2 = q.flush();
        assert!(q.is_empty());
        assert!(!q.push(g, chunk(2)), "stale generation must be rejected");
        assert!(q.push(g2, chunk(3)));
    }

    #[test]
    fn blocking_pop_wakes_on_push() {
        let q = Arc::new(PlaybackQueue::new());
        let q2 = q.clone();
        let h = std::thread::spawn(move || q2.pop_timeout(Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        q.push(q.generation(), chunk(7));
        assert_eq!(h.join().unwrap().unwrap().seq, 7);
        let t = std::time::Instant::now();
        assert!(q.pop_timeout(Duration::from_millis(50)).is_none());
        assert!(t.elapsed() >= Duration::from_millis(45));
    }
}
