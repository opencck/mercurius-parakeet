//! The real model: the ONNX export of `nemotron-labs-unified-asr-0.6b` from the pinned revision, loaded once with
//! parakeet-rs on ONNX Runtime. Files are downloaded on the first start and checked by size and SHA-256.
// spec: brief/internet.md#сервис-parakeet-без-настройки
// ref: services/parakeet/references/parakeet-rs/README.md@ddf25e4:L95-L116 (Unified) — offline and streaming with
// one shared handle; a long file goes in pieces cut at the quietest point, the time of its words shifted back

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use parakeet_rs::{
    ExecutionConfig, ParakeetUnified, ParakeetUnifiedHandle, TimestampMode, Transcriber,
    UnifiedStreamingConfig,
};
use sha2::{Digest, Sha256};

use crate::config::{ModelSpec, REPOSITORY, REVISION, Settings};
use crate::engine::{Engine, EngineError, Session, Transcript, Word};

/// The longest piece of a file decoded at once: the offline encoder attends to the whole piece, and parakeet-rs
/// notes 4–5 minutes as the limit of this family.
const PIECE_SECONDS: usize = 120;
/// How far from the piece's end the cut may move to find a pause.
const CUT_WINDOW_SECONDS: usize = 5;

pub struct Unified {
    handle: ParakeetUnifiedHandle,
    /// the window of a stream: left context and step, from the settings; right context — one step
    stream: UnifiedStreamingConfig,
    /// one model: steps of all speeches and files take turns
    lock: Arc<Mutex<()>>,
}

fn failed(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

/// Downloads what is missing and loads the model. The error is for the log; health shows only its class.
pub fn load(settings: &Settings) -> Result<Unified, String> {
    let spec = settings.spec();
    let dir = PathBuf::from(&settings.models_dir)
        .join(REVISION)
        .join(spec.folder);
    fetch(spec, &dir)?;
    let env = parakeet_rs::ort::init()
        .build()
        .map_err(|e| format!("onnxruntime: {e}"))?;
    let config = ExecutionConfig::new()
        .with_intra_threads(settings.threads)
        .with_environment(env);
    let handle = ParakeetUnifiedHandle::from_pretrained(&dir, Some(config))
        .map_err(|e| format!("load: {e}"))?;
    let step = settings.stream_chunk_ms as f32 / 1000.0;
    let stream = UnifiedStreamingConfig {
        left_context_secs: settings.stream_left_ms as f32 / 1000.0,
        chunk_secs: step,
        right_context_secs: step,
    };
    Ok(Unified {
        handle,
        stream,
        lock: Arc::new(Mutex::new(())),
    })
}

fn fetch(spec: &ModelSpec, dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("models dir: {e}"))?;
    for (name, size, sha) in spec.files {
        let path = dir.join(name);
        // a file kept from an earlier start is checked again: a changed volume is not trusted
        if fs::metadata(&path)
            .map(|m| m.len() == *size)
            .unwrap_or(false)
        {
            if sha256_of(&path)? == *sha {
                continue;
            }
            tracing::warn!(file = %name, "a kept model file differs from the pinned one, downloading again");
        }
        let url = format!(
            "https://huggingface.co/{REPOSITORY}/resolve/{REVISION}/{}/{name}",
            spec.folder
        );
        tracing::info!(file = %name, bytes = size, "downloading the model");
        let part = dir.join(format!("{name}.part"));
        let response = ureq::get(&url)
            .call()
            .map_err(|e| format!("download {name}: {e}"))?;
        let mut reader = response.into_reader();
        let mut out = fs::File::create(&part).map_err(|e| format!("write {name}: {e}"))?;
        let mut hasher = Sha256::new();
        let (mut buf, mut total) = (vec![0u8; 1 << 20], 0u64);
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("download {name}: {e}"))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > *size {
                let _ = fs::remove_file(&part);
                return Err(format!("{name}: larger than pinned"));
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])
                .map_err(|e| format!("write {name}: {e}"))?;
        }
        out.sync_all().map_err(|e| format!("write {name}: {e}"))?;
        let digest = format!("{:x}", hasher.finalize());
        if total != *size || digest != *sha {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "{name}: size or checksum differs from the pinned revision"
            ));
        }
        fs::rename(&part, &path).map_err(|e| format!("write {name}: {e}"))?;
    }
    Ok(())
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("read model: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("read model: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

impl Unified {
    fn instance(
        &self,
        language: Option<&str>,
        stream: bool,
    ) -> Result<ParakeetUnified, EngineError> {
        let mut m = if stream {
            ParakeetUnified::from_shared_with_streaming_config(&self.handle, self.stream)
        } else {
            ParakeetUnified::from_shared(&self.handle)
        }
        .map_err(failed)?;
        m.set_target_lang(language.unwrap_or("auto"))
            .map_err(failed)?;
        Ok(m)
    }
}

/// Where to cut `samples` near `at`: the quietest 100 ms within the cut window before it.
fn cut_point(samples: &[f32], at: usize) -> usize {
    let rate = crate::audio::RATE as usize;
    let from = at.saturating_sub(CUT_WINDOW_SECONDS * rate);
    let step = rate / 10;
    (from..at.saturating_sub(step))
        .step_by(step)
        .min_by(|a, b| {
            let e = |s: usize| samples[s..s + step].iter().map(|x| x * x).sum::<f32>();
            e(*a).total_cmp(&e(*b))
        })
        .map(|s| s + step / 2)
        .unwrap_or(at)
}

impl Engine for Unified {
    fn transcribe(
        &self,
        samples: &[f32],
        language: Option<&str>,
        deadline: Instant,
    ) -> Result<Transcript, EngineError> {
        let rate = crate::audio::RATE as usize;
        let mut model = self.instance(language, false)?;
        let (mut text, mut words, mut start) = (Vec::new(), Vec::new(), 0usize);
        while start < samples.len() {
            if Instant::now() > deadline {
                return Err(EngineError::TimedOut);
            }
            let mut end = (start + PIECE_SECONDS * rate).min(samples.len());
            if end < samples.len() {
                end = cut_point(samples, end);
            }
            let result = {
                let _turn = self.lock.lock().unwrap_or_else(|e| e.into_inner());
                model
                    .transcribe_samples(
                        samples[start..end].to_vec(),
                        crate::audio::RATE,
                        1,
                        Some(TimestampMode::Words),
                    )
                    .map_err(failed)?
            };
            let offset = start as f32 / rate as f32;
            let piece = result.text.trim();
            if !piece.is_empty() {
                text.push(piece.to_string());
            }
            words.extend(
                result
                    .tokens
                    .into_iter()
                    .filter(|t| !t.text.trim().is_empty())
                    .map(|t| Word {
                        word: t.text.trim().to_string(),
                        start: t.start + offset,
                        end: t.end + offset,
                    }),
            );
            start = end;
        }
        Ok(Transcript {
            text: text.join(" "),
            words,
        })
    }

    fn open(&self, language: Option<&str>) -> Result<Box<dyn Session>, EngineError> {
        Ok(Box::new(UnifiedSession {
            model: self.instance(language, true)?,
            lock: self.lock.clone(),
        }))
    }
}

struct UnifiedSession {
    model: ParakeetUnified,
    lock: Arc<Mutex<()>>,
}

impl Session for UnifiedSession {
    fn push(&mut self, samples: &[f32]) -> Result<String, EngineError> {
        let _turn = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.model.transcribe_chunk(samples).map_err(failed)?;
        Ok(self.model.get_transcript().trim().to_string())
    }

    fn finish(&mut self) -> Result<String, EngineError> {
        let _turn = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.model.flush().map_err(failed)?;
        Ok(self.model.get_transcript().trim().to_string())
    }
}
