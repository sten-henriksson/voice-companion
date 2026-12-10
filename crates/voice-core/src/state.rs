//! Voice state machine.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    Idle,
    Listening,
    Transcribing,
    Thinking,
    Speaking,
}

/// Inputs to the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// Push-to-talk pressed / hands-free started / headset button.
    StartListening,
    /// VAD end-of-utterance or push-to-talk released.
    SpeechEnded,
    /// STT produced text (`false` = empty/no speech).
    Transcribed { non_empty: bool },
    /// First reply audio (or text, for platform TTS) is ready to play.
    FirstAudio,
    /// The model stream finished and the playback queue drained.
    ReplyDone,
    /// User spoke or tapped while the assistant was thinking/speaking.
    BargeIn,
    /// Stop everything.
    Stop,
    /// Unrecoverable error in the current turn.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub from: VoiceState,
    pub to: VoiceState,
    /// The in-flight turn must be cancelled (LLM + TTS streams aborted, audio flushed).
    pub cancel_turn: bool,
    /// Turn number after the transition; events from older turns must be ignored.
    pub turn: u64,
}

#[derive(Debug, Clone)]
pub struct StateMachine {
    state: VoiceState,
    hands_free: bool,
    turn: u64,
}

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateMachine {
    pub fn new() -> Self {
        StateMachine {
            state: VoiceState::Idle,
            hands_free: false,
            turn: 0,
        }
    }

    pub fn state(&self) -> VoiceState {
        self.state
    }
    pub fn turn(&self) -> u64 {
        self.turn
    }
    pub fn hands_free(&self) -> bool {
        self.hands_free
    }
    pub fn set_hands_free(&mut self, on: bool) {
        self.hands_free = on;
    }

    /// Where to go when a turn ends: keep listening in hands-free mode.
    fn rest_state(&self) -> VoiceState {
        if self.hands_free {
            VoiceState::Listening
        } else {
            VoiceState::Idle
        }
    }

    /// Applies a trigger. Returns `None` if the trigger is not valid in the current state
    /// (the state is left unchanged).
    pub fn handle(&mut self, t: Trigger) -> Option<Transition> {
        use Trigger::*;
        use VoiceState::*;
        let from = self.state;
        let busy = matches!(from, Transcribing | Thinking | Speaking);
        let (to, cancel) = match (from, t) {
            (Idle, StartListening) => (Listening, false),
            (Listening, StartListening) => return None,
            (Listening, SpeechEnded) => (Transcribing, false),
            (Transcribing, Transcribed { non_empty: true }) => (Thinking, false),
            (Transcribing, Transcribed { non_empty: false }) => (self.rest_state(), false),
            (Thinking, FirstAudio) => (Speaking, false),
            (Thinking | Speaking, ReplyDone) => (self.rest_state(), false),
            (Transcribing | Thinking | Speaking, BargeIn) => (Listening, true),
            // Pressing talk while busy is a barge-in too.
            (Transcribing | Thinking | Speaking, StartListening) => (Listening, true),
            (_, Stop) if from != Idle => (Idle, busy),
            (_, Error) if from != Idle => (self.rest_state_after_error(), busy),
            _ => return None,
        };
        if cancel {
            self.turn += 1;
        } else if from == Transcribing && to == Thinking {
            // A new turn starts when a transcript is accepted.
            self.turn += 1;
        }
        self.state = to;
        Some(Transition {
            from,
            to,
            cancel_turn: cancel,
            turn: self.turn,
        })
    }

    fn rest_state_after_error(&self) -> VoiceState {
        VoiceState::Idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Trigger::*;
    use VoiceState::*;

    #[test]
    fn happy_path_push_to_talk() {
        let mut m = StateMachine::new();
        assert_eq!(m.handle(StartListening).unwrap().to, Listening);
        assert_eq!(m.handle(SpeechEnded).unwrap().to, Transcribing);
        let t = m.handle(Transcribed { non_empty: true }).unwrap();
        assert_eq!((t.to, t.turn), (Thinking, 1));
        assert_eq!(m.handle(FirstAudio).unwrap().to, Speaking);
        assert_eq!(m.handle(ReplyDone).unwrap().to, Idle);
    }

    #[test]
    fn hands_free_loops_back_to_listening() {
        let mut m = StateMachine::new();
        m.set_hands_free(true);
        m.handle(StartListening);
        m.handle(SpeechEnded);
        assert_eq!(
            m.handle(Transcribed { non_empty: false }).unwrap().to,
            Listening
        );
        m.handle(SpeechEnded);
        m.handle(Transcribed { non_empty: true });
        assert_eq!(m.handle(ReplyDone).unwrap().to, Listening);
    }

    #[test]
    fn barge_in_cancels_and_bumps_turn() {
        let mut m = StateMachine::new();
        m.handle(StartListening);
        m.handle(SpeechEnded);
        m.handle(Transcribed { non_empty: true });
        m.handle(FirstAudio);
        let before = m.turn();
        let t = m.handle(BargeIn).unwrap();
        assert!(t.cancel_turn);
        assert_eq!(t.to, Listening);
        assert_eq!(t.turn, before + 1);
        // Barge-in while thinking also works, and via the talk button.
        m.handle(SpeechEnded);
        m.handle(Transcribed { non_empty: true });
        let t = m.handle(StartListening).unwrap();
        assert!(t.cancel_turn);
        assert_eq!(t.to, Listening);
    }

    #[test]
    fn invalid_triggers_are_ignored() {
        let mut m = StateMachine::new();
        assert!(m.handle(SpeechEnded).is_none());
        assert!(m.handle(BargeIn).is_none());
        assert!(m.handle(Stop).is_none());
        assert_eq!(m.state(), Idle);
        m.handle(StartListening);
        assert!(m.handle(FirstAudio).is_none());
        assert_eq!(m.state(), Listening);
    }

    #[test]
    fn stop_and_error() {
        let mut m = StateMachine::new();
        m.set_hands_free(true);
        m.handle(StartListening);
        m.handle(SpeechEnded);
        m.handle(Transcribed { non_empty: true });
        let t = m.handle(Error).unwrap();
        assert_eq!(t.to, Idle);
        assert!(t.cancel_turn);
        m.handle(StartListening);
        let t = m.handle(Stop).unwrap();
        assert_eq!(t.to, Idle);
        assert!(!t.cancel_turn);
    }
}
