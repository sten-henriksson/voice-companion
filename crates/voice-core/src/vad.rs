//! Energy + zero-crossing voice activity detection, utterance endpointing and silence trimming
//! for 16-bit mono PCM.

#[derive(Debug, Clone)]
pub struct VadConfig {
    pub sample_rate: u32,
    /// Frame length in milliseconds (10–30 ms is typical).
    pub frame_ms: u32,
    /// Absolute floor: frames quieter than this (dBFS) are never speech.
    pub min_energy_db: f32,
    /// Speech must be this many dB above the adaptive noise floor.
    pub margin_db: f32,
    /// Zero-crossing rate (crossings per sample) above which a quiet-ish frame is treated as noise/hiss.
    pub max_zcr: f32,
    /// Frames with energy this far above the floor count as speech regardless of ZCR (fricatives).
    pub loud_margin_db: f32,
    /// Consecutive speech needed to start an utterance.
    pub start_ms: u32,
    /// Trailing silence that ends an utterance.
    pub end_silence_ms: u32,
    /// Audio kept before the detected start.
    pub pre_roll_ms: u32,
    /// Maximum utterance length before it is force-ended.
    pub max_utterance_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        VadConfig {
            sample_rate: 16_000,
            frame_ms: 20,
            min_energy_db: -50.0,
            margin_db: 10.0,
            max_zcr: 0.35,
            loud_margin_db: 25.0,
            start_ms: 100,
            end_silence_ms: 800,
            pre_roll_ms: 200,
            max_utterance_ms: 30_000,
        }
    }
}

impl VadConfig {
    pub fn frame_len(&self) -> usize {
        (self.sample_rate as usize * self.frame_ms as usize / 1000).max(1)
    }
    fn frames(&self, ms: u32) -> usize {
        (ms / self.frame_ms.max(1)).max(1) as usize
    }
}

/// RMS energy in dBFS (0 dB = full scale). Silence returns -100.
pub fn energy_db(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return -100.0;
    }
    let sum: f64 = frame.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let rms = (sum / frame.len() as f64).sqrt() / 32768.0;
    if rms <= 1e-5 {
        -100.0
    } else {
        (20.0 * rms.log10()) as f32
    }
}

/// Zero crossings per sample.
pub fn zero_crossing_rate(frame: &[i16]) -> f32 {
    if frame.len() < 2 {
        return 0.0;
    }
    let n = frame
        .windows(2)
        .filter(|w| (w[0] >= 0) != (w[1] >= 0))
        .count();
    n as f32 / (frame.len() - 1) as f32
}

/// Frame classifier with an adaptive noise floor.
#[derive(Debug, Clone)]
pub struct Vad {
    cfg: VadConfig,
    noise_floor_db: f32,
}

impl Vad {
    pub fn new(cfg: VadConfig) -> Self {
        Vad {
            noise_floor_db: cfg.min_energy_db,
            cfg,
        }
    }

    pub fn config(&self) -> &VadConfig {
        &self.cfg
    }

    pub fn noise_floor_db(&self) -> f32 {
        self.noise_floor_db
    }

    /// Classifies one frame and adapts the noise floor on non-speech frames.
    pub fn is_speech(&mut self, frame: &[i16]) -> bool {
        let e = energy_db(frame);
        let z = zero_crossing_rate(frame);
        let floor = self.noise_floor_db.max(self.cfg.min_energy_db);
        let speech = e > self.cfg.min_energy_db
            && e > floor + self.cfg.margin_db
            && (z <= self.cfg.max_zcr || e > floor + self.cfg.loud_margin_db);
        if !speech {
            // Fast attack downwards, slow rise upwards.
            let a = if e < self.noise_floor_db { 0.5 } else { 0.05 };
            self.noise_floor_db += a * (e.max(-90.0) - self.noise_floor_db);
        }
        speech
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum VadEvent {
    SpeechStart,
    /// A finished utterance (with pre-roll), ready for STT.
    SpeechEnd(Vec<i16>),
}

/// Streaming endpointer: push arbitrary-sized PCM chunks, get start/end events.
#[derive(Debug, Clone)]
pub struct Endpointer {
    vad: Vad,
    pending: Vec<i16>,
    pre_roll: std::collections::VecDeque<Vec<i16>>,
    utterance: Vec<i16>,
    in_speech: bool,
    speech_run: usize,
    silence_run: usize,
    candidate: Vec<Vec<i16>>,
}

impl Endpointer {
    pub fn new(cfg: VadConfig) -> Self {
        Endpointer {
            vad: Vad::new(cfg),
            pending: Vec::new(),
            pre_roll: Default::default(),
            utterance: Vec::new(),
            in_speech: false,
            speech_run: 0,
            silence_run: 0,
            candidate: Vec::new(),
        }
    }

    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    pub fn reset(&mut self) {
        let cfg = self.vad.cfg.clone();
        *self = Endpointer::new(cfg);
    }

    pub fn push(&mut self, pcm: &[i16]) -> Vec<VadEvent> {
        let cfg = self.vad.cfg.clone();
        let flen = cfg.frame_len();
        self.pending.extend_from_slice(pcm);
        let mut events = Vec::new();
        let mut off = 0;
        while self.pending.len() - off >= flen {
            let frame = self.pending[off..off + flen].to_vec();
            off += flen;
            let speech = self.vad.is_speech(&frame);
            if !self.in_speech {
                if speech {
                    self.speech_run += 1;
                    self.candidate.push(frame);
                    if self.speech_run >= cfg.frames(cfg.start_ms) {
                        self.in_speech = true;
                        self.silence_run = 0;
                        self.utterance = self.pre_roll.drain(..).flatten().collect();
                        for f in self.candidate.drain(..) {
                            self.utterance.extend(f);
                        }
                        events.push(VadEvent::SpeechStart);
                    }
                } else {
                    for f in self.candidate.drain(..) {
                        self.pre_roll.push_back(f);
                    }
                    self.speech_run = 0;
                    self.pre_roll.push_back(frame);
                    while self.pre_roll.len() > cfg.frames(cfg.pre_roll_ms) {
                        self.pre_roll.pop_front();
                    }
                }
            } else {
                self.utterance.extend_from_slice(&frame);
                self.silence_run = if speech { 0 } else { self.silence_run + 1 };
                let too_long = self.utterance.len()
                    >= cfg.sample_rate as usize * cfg.max_utterance_ms as usize / 1000;
                if self.silence_run >= cfg.frames(cfg.end_silence_ms) || too_long {
                    let utt = std::mem::take(&mut self.utterance);
                    events.push(VadEvent::SpeechEnd(trim_silence(&utt, &cfg).to_vec()));
                    self.in_speech = false;
                    self.speech_run = 0;
                    self.silence_run = 0;
                }
            }
        }
        self.pending.drain(..off);
        events
    }

    /// Ends the current utterance immediately (push-to-talk release).
    pub fn flush(&mut self) -> Option<Vec<i16>> {
        let cfg = self.vad.cfg.clone();
        let mut utt = std::mem::take(&mut self.utterance);
        if !self.in_speech {
            utt = self.pre_roll.drain(..).flatten().collect();
            for f in self.candidate.drain(..) {
                utt.extend(f);
            }
        }
        utt.extend(self.pending.drain(..));
        self.in_speech = false;
        self.speech_run = 0;
        self.silence_run = 0;
        let trimmed = trim_silence(&utt, &cfg);
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_vec())
        }
    }
}

/// Trims leading/trailing non-speech frames, keeping ~1 frame of padding on both sides.
/// Returns an empty slice if no frame is above the absolute energy floor + margin.
pub fn trim_silence<'a>(pcm: &'a [i16], cfg: &VadConfig) -> &'a [i16] {
    let flen = cfg.frame_len();
    if pcm.is_empty() {
        return pcm;
    }
    let frames: Vec<&[i16]> = pcm.chunks(flen).collect();
    // Use the quietest 10% of frames as the noise estimate.
    let mut energies: Vec<f32> = frames.iter().map(|f| energy_db(f)).collect();
    let floor = {
        let mut sorted = energies.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        sorted[sorted.len() / 10].max(cfg.min_energy_db)
    };
    let thr = floor + cfg.margin_db;
    for (e, f) in energies.iter_mut().zip(&frames) {
        if *e <= thr || (zero_crossing_rate(f) > cfg.max_zcr && *e <= floor + cfg.loud_margin_db) {
            *e = f32::NEG_INFINITY;
        }
    }
    let first = energies.iter().position(|e| e.is_finite());
    let last = energies.iter().rposition(|e| e.is_finite());
    match (first, last) {
        (Some(a), Some(b)) => {
            let start = a.saturating_sub(1) * flen;
            let end = ((b + 2) * flen).min(pcm.len());
            &pcm[start..end]
        }
        _ => &pcm[..0],
    }
}

#[cfg(test)]
pub(crate) mod testsig {
    /// Deterministic test signals.
    pub fn tone(ms: u32, freq: f32, amp: f32, rate: u32) -> Vec<i16> {
        let n = (rate * ms / 1000) as usize;
        (0..n)
            .map(|i| {
                ((i as f32 * freq * 2.0 * std::f32::consts::PI / rate as f32).sin() * amp * 32767.0)
                    as i16
            })
            .collect()
    }
    pub fn noise(ms: u32, amp: f32, rate: u32, seed: u32) -> Vec<i16> {
        let n = (rate * ms / 1000) as usize;
        let mut x = seed.max(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                ((x as f32 / u32::MAX as f32 * 2.0 - 1.0) * amp * 32767.0) as i16
            })
            .collect()
    }
    pub fn silence(ms: u32, rate: u32) -> Vec<i16> {
        vec![0; (rate * ms / 1000) as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::testsig::*;
    use super::*;

    #[test]
    fn energy_and_zcr() {
        assert_eq!(energy_db(&[0; 320]), -100.0);
        let full = tone(20, 200.0, 1.0, 16000);
        assert!(energy_db(&full) > -4.0);
        let low = tone(20, 200.0, 0.01, 16000);
        assert!((energy_db(&low) - (-43.0)).abs() < 1.5);
        assert!(zero_crossing_rate(&tone(20, 200.0, 0.5, 16000)) < 0.05);
        assert!(zero_crossing_rate(&noise(20, 0.5, 16000, 7)) > 0.3);
    }

    #[test]
    fn classifies_voice_vs_silence_and_hiss() {
        let mut v = Vad::new(VadConfig::default());
        for _ in 0..20 {
            assert!(!v.is_speech(&noise(20, 0.002, 16000, 3)));
        }
        assert!(v.is_speech(&tone(20, 180.0, 0.3, 16000)));
        // Moderate high-ZCR hiss is not speech.
        assert!(!v.is_speech(&noise(20, 0.02, 16000, 9)));
    }

    #[test]
    fn endpointer_finds_utterance() {
        let cfg = VadConfig::default();
        let mut ep = Endpointer::new(cfg);
        let mut audio = silence(500, 16000);
        audio.extend(tone(600, 200.0, 0.3, 16000));
        audio.extend(silence(1000, 16000));
        let mut events = Vec::new();
        // Feed in odd-sized chunks.
        for chunk in audio.chunks(333) {
            events.extend(ep.push(chunk));
        }
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0], VadEvent::SpeechStart);
        match &events[1] {
            VadEvent::SpeechEnd(u) => {
                let ms = u.len() * 1000 / 16000;
                assert!((600..=700).contains(&ms), "trimmed utterance is {ms} ms");
            }
            e => panic!("unexpected {e:?}"),
        }
        assert!(!ep.in_speech());
    }

    #[test]
    fn short_click_is_ignored() {
        let mut ep = Endpointer::new(VadConfig::default());
        let mut audio = silence(300, 16000);
        audio.extend(tone(40, 200.0, 0.5, 16000));
        audio.extend(silence(1000, 16000));
        assert!(ep.push(&audio).is_empty());
    }

    #[test]
    fn push_to_talk_flush() {
        let mut ep = Endpointer::new(VadConfig::default());
        let mut audio = silence(200, 16000);
        audio.extend(tone(300, 200.0, 0.3, 16000));
        ep.push(&audio);
        assert!(ep.in_speech());
        let u = ep.flush().unwrap();
        assert!(u.len() >= 300 * 16 && u.len() <= 360 * 16, "{}", u.len());
        assert!(ep.flush().is_none());
    }

    #[test]
    fn trim_silence_keeps_speech() {
        let cfg = VadConfig::default();
        let mut audio = silence(400, 16000);
        audio.extend(tone(500, 200.0, 0.3, 16000));
        audio.extend(silence(400, 16000));
        let t = trim_silence(&audio, &cfg);
        let ms = t.len() * 1000 / 16000;
        assert!((500..=540).contains(&ms), "{ms}");
        assert!(trim_silence(&silence(500, 16000), &cfg).is_empty());
    }

    #[test]
    fn max_utterance_forces_end() {
        let cfg = VadConfig {
            max_utterance_ms: 1000,
            ..Default::default()
        };
        let mut ep = Endpointer::new(cfg);
        let ev = ep.push(&tone(2500, 200.0, 0.3, 16000));
        assert!(ev.iter().any(|e| matches!(e, VadEvent::SpeechEnd(_))));
    }
}
