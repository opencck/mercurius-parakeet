//! The model's state and its limits: loading in the background, a queue of files with a bound, the places of streams,
//! the time limit of a file. The routes ask it and never touch the model directly.
// spec: services/parakeet/BRIEF.md#безопасность-и-пределы
// ref: services/nemotron/mercurius_nemotron/recognizer.py (Recognizer, FifoGate) — the same states and limits

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::audio::{self, AudioError};
use crate::config::Settings;
use crate::engine::{Engine, EngineError, Session, Transcript};

#[derive(Clone)]
pub enum State {
    Loading,
    Ready(Arc<dyn Engine>),
    /// the class of the error, not its text (the text may carry a path)
    Failed(String),
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Loading => "loading",
            State::Ready(_) => "ok",
            State::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// the model is not loaded (yet): 503, close 1013
    NotReady,
    /// all places taken or the queue is full: 503 with Retry-After
    Busy,
    Audio(AudioError),
    TimedOut(u64),
    Failed(String),
}

pub struct Recognizer {
    settings: Settings,
    state: RwLock<State>,
    /// files decoded at once
    files: Arc<Semaphore>,
    /// files waiting for a place, beyond those running
    waiting: Arc<Semaphore>,
    streams: Arc<Semaphore>,
}

/// A stream's place, taken before the handshake; given back when dropped, whatever ended the stream.
pub struct StreamPlace {
    _permit: OwnedSemaphorePermit,
    engine: Arc<dyn Engine>,
}

impl StreamPlace {
    /// The speech itself, opened once its language is known (the `start` message or the first sound).
    pub fn session(&self, language: Option<&str>) -> Result<Box<dyn Session>, EngineError> {
        self.engine.open(language)
    }
}

impl Recognizer {
    pub fn new(settings: Settings) -> Arc<Recognizer> {
        Arc::new(Recognizer {
            files: Arc::new(Semaphore::new(settings.concurrency)),
            waiting: Arc::new(Semaphore::new(settings.concurrency + settings.queue)),
            streams: Arc::new(Semaphore::new(settings.streams)),
            state: RwLock::new(State::Loading),
            settings,
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn state(&self) -> State {
        self.state.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, state: State) {
        *self.state.write().unwrap_or_else(|e| e.into_inner()) = state;
    }

    fn engine(&self) -> Result<Arc<dyn Engine>, Refusal> {
        match self.state() {
            State::Ready(e) => Ok(e),
            _ => Err(Refusal::NotReady),
        }
    }

    /// The language for a request: the asked one if the model knows it, else the one of the settings, else auto.
    pub fn language(&self, asked: Option<&str>) -> Option<String> {
        asked
            .and_then(|a| crate::config::normalize_language(a, self.settings.spec().languages))
            .or_else(|| self.settings.language.clone())
    }

    /// A place in the queue of files, taken before the file is read: refused at once when the queue is full.
    pub fn ticket(&self) -> Result<OwnedSemaphorePermit, Refusal> {
        self.engine()?;
        self.waiting
            .clone()
            .try_acquire_owned()
            .map_err(|_| Refusal::Busy)
    }

    /// A whole file with its place in the queue: decoded, then recognised within the time limit. The places stay with
    /// the work: a client that goes away does not free them before the model is done.
    pub async fn transcribe(
        &self,
        ticket: OwnedSemaphorePermit,
        data: Vec<u8>,
        language: Option<&str>,
    ) -> Result<(Transcript, f32), Refusal> {
        let engine = self.engine()?;
        let place = self
            .files
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Refusal::Busy)?;
        let language = self.language(language);
        let timeout = self.settings.timeout;
        // the model hears about eight times faster than speech: more sound than this could not be heard in time
        let max_seconds = timeout.saturating_mul(10).min(4 * 3600);
        let deadline = Instant::now() + Duration::from_secs(timeout);
        tokio::task::spawn_blocking(move || {
            let _held = (ticket, place);
            let samples = audio::decode(data, max_seconds, Some(deadline)).map_err(|e| {
                if e.0 == audio::TIMED_OUT {
                    Refusal::TimedOut(timeout)
                } else {
                    Refusal::Audio(e)
                }
            })?;
            let seconds = samples.len() as f32 / audio::RATE as f32;
            engine
                .transcribe(&samples, language.as_deref(), deadline)
                .map(|t| (t, seconds))
                .map_err(|e| match e {
                    EngineError::TimedOut => Refusal::TimedOut(timeout),
                    EngineError::Failed(m) => Refusal::Failed(m),
                })
        })
        .await
        .map_err(|_| Refusal::Failed("the recognising thread stopped".into()))?
    }

    /// Takes a stream's place before the handshake: refused when the model is not ready or all places are taken.
    pub fn place(&self) -> Result<StreamPlace, Refusal> {
        let engine = self.engine()?;
        let permit = self
            .streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| Refusal::Busy)?;
        Ok(StreamPlace {
            _permit: permit,
            engine,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::StandIn;
    use std::collections::HashMap;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        let mut env: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        env.insert("PARAKEET_TOKEN".into(), "0123456789abcdef".into());
        Settings::from_env(&env).unwrap()
    }

    fn wav(seconds: usize) -> Vec<u8> {
        crate::audio::tests_support::wav(&vec![100i16; 16_000 * seconds], 16_000)
    }

    #[tokio::test]
    async fn not_ready_until_loaded() {
        let r = Recognizer::new(settings(&[]));
        assert!(matches!(r.ticket(), Err(Refusal::NotReady)));
        assert!(matches!(r.place(), Err(Refusal::NotReady)));
        r.set(State::Ready(Arc::new(StandIn::new())));
        let (t, seconds) = r
            .transcribe(r.ticket().unwrap(), wav(2), None)
            .await
            .unwrap();
        assert_eq!(t.text, "w0 w1 w2 w3");
        assert_eq!(seconds, 2.0);
    }

    #[tokio::test]
    async fn stream_places_are_bounded_and_given_back() {
        let r = Recognizer::new(settings(&[("PARAKEET_STREAMS", "1")]));
        r.set(State::Ready(Arc::new(StandIn::new())));
        let first = r.place().unwrap();
        assert!(first.session(None).is_ok());
        assert!(matches!(r.place(), Err(Refusal::Busy)));
        drop(first);
        assert!(r.place().is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn queue_is_bounded() {
        let r = Recognizer::new(settings(&[("PARAKEET_QUEUE", "0")]));
        r.set(State::Ready(Arc::new(StandIn {
            fail: None,
            delay: Duration::from_millis(300),
        })));
        let r2 = r.clone();
        let running = tokio::spawn(async move {
            let ticket = r2.ticket().unwrap();
            r2.transcribe(ticket, wav(1), None).await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(matches!(r.ticket(), Err(Refusal::Busy)));
        assert!(running.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn bad_audio_and_model_failure() {
        let r = Recognizer::new(settings(&[]));
        r.set(State::Ready(Arc::new(StandIn::new())));
        assert!(matches!(
            r.transcribe(r.ticket().unwrap(), b"xx".to_vec(), None)
                .await,
            Err(Refusal::Audio(_))
        ));
        r.set(State::Ready(Arc::new(StandIn {
            fail: Some("boom".into()),
            delay: Duration::ZERO,
        })));
        assert_eq!(
            r.transcribe(r.ticket().unwrap(), wav(1), None)
                .await
                .unwrap_err(),
            Refusal::Failed("boom".into())
        );
    }

    #[test]
    fn language_choice() {
        let r = Recognizer::new(settings(&[("PARAKEET_LANGUAGE", "ru")]));
        assert_eq!(r.language(Some("en-US")).as_deref(), Some("en"));
        assert_eq!(r.language(Some("zh")).as_deref(), Some("ru"));
        assert_eq!(r.language(None).as_deref(), Some("ru"));
    }
}
