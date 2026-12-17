//! The model behind one interface: the real one (parakeet-rs, the `model` feature) and a stand-in for the tests, so
//! the HTTP routes, the stream and the limits are tested without downloading 2.5 GB.
// spec: services/parakeet/BRIEF.md#как-устроено

use std::fmt;
use std::time::Instant;

/// A word with its time in seconds from the start of the sound.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Word {
    pub word: String,
    pub start: f32,
    pub end: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transcript {
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// A failure of the model itself (not of the sound): logged by class, answered 500 / closed 1011.
    Failed(String),
    /// The whole-file call ran past its deadline (checked between pieces of the sound): 504.
    TimedOut,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Failed(m) => f.write_str(m),
            EngineError::TimedOut => f.write_str("timed out"),
        }
    }
}

/// One loaded model. Calls come from blocking threads; an implementation serialises its own steps.
pub trait Engine: Send + Sync + 'static {
    /// The whole sound (mono, 16 kHz), with the time of each word. Long sound is decoded piece by piece and the
    /// deadline is checked between pieces.
    fn transcribe(
        &self,
        samples: &[f32],
        language: Option<&str>,
        deadline: Instant,
    ) -> Result<Transcript, EngineError>;
    /// A speech heard while it is spoken.
    fn open(&self, language: Option<&str>) -> Result<Box<dyn Session>, EngineError>;
}

/// One speech: sound in, the whole text heard so far out.
pub trait Session: Send {
    fn push(&mut self, samples: &[f32]) -> Result<String, EngineError>;
    /// The end of the speech: the rest of the sound is decoded; the whole text.
    fn finish(&mut self) -> Result<String, EngineError>;
}

/// A model for the tests: a word for every full half-second of sound, named by its index ("w0 w1 …").
pub struct StandIn {
    /// with Some, every call fails with this message
    pub fail: Option<String>,
    /// seconds a whole-file call takes (for the time limit and the queue)
    pub delay: std::time::Duration,
}

impl StandIn {
    pub fn new() -> StandIn {
        StandIn {
            fail: None,
            delay: std::time::Duration::ZERO,
        }
    }

    fn words(samples: usize) -> Vec<Word> {
        (0..samples / 8000)
            .map(|i| Word {
                word: format!("w{i}"),
                start: i as f32 * 0.5,
                end: i as f32 * 0.5 + 0.4,
            })
            .collect()
    }
}

impl Default for StandIn {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine for StandIn {
    fn transcribe(
        &self,
        samples: &[f32],
        _language: Option<&str>,
        deadline: Instant,
    ) -> Result<Transcript, EngineError> {
        if let Some(f) = &self.fail {
            return Err(EngineError::Failed(f.clone()));
        }
        std::thread::sleep(self.delay);
        if Instant::now() > deadline {
            return Err(EngineError::TimedOut);
        }
        let words = Self::words(samples.len());
        let text = words
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(Transcript { text, words })
    }

    fn open(&self, _language: Option<&str>) -> Result<Box<dyn Session>, EngineError> {
        if let Some(f) = &self.fail {
            return Err(EngineError::Failed(f.clone()));
        }
        Ok(Box::new(StandInSession { heard: 0 }))
    }
}

struct StandInSession {
    heard: usize,
}

impl StandInSession {
    fn text(&self) -> String {
        StandIn::words(self.heard)
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Session for StandInSession {
    fn push(&mut self, samples: &[f32]) -> Result<String, EngineError> {
        self.heard += samples.len();
        Ok(self.text())
    }

    fn finish(&mut self) -> Result<String, EngineError> {
        Ok(self.text())
    }
}
