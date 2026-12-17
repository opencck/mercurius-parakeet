//! Settings from the environment, checked once at start: a bad value stops the service, the message names the
//! variable and never its value.
// spec: services/parakeet/BRIEF.md#настройки
// ref: services/nemotron/mercurius_nemotron/config.py — the same variables and bounds under the PARAKEET_ prefix

use std::collections::HashMap;
use std::fmt;

/// A model the service can load: the name it answers by, the folder of the ONNX export in the pinned repository,
/// the languages it takes as a prompt and the files with their size and SHA-256.
pub struct ModelSpec {
    pub name: &'static str,
    pub folder: &'static str,
    pub languages: &'static [&'static str],
    pub files: &'static [(&'static str, u64, &'static str)],
}

/// The repository of the ONNX exports and its pinned revision (`altunenes/parakeet-rs` on Hugging Face; the export
/// scripts are in `services/parakeet/references/parakeet-rs/scripts`).
pub const REPOSITORY: &str = "altunenes/parakeet-rs";
pub const REVISION: &str = "6dc29320cd91b7f89552bd27cf2042faebc65f70";

// ref: services/parakeet/references/parakeet-rs/src/parakeet_unified.rs@ddf25e4:L29-L38 (PROMPT_DICTIONARY) — the
// 25 languages of the multilingual Unified model
const UNIFIED_LANGUAGES: &[&str] = &[
    "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hr", "hu", "it", "lt", "lv", "mt",
    "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "uk",
];

pub const MODELS: &[ModelSpec] = &[ModelSpec {
    name: "unified-asr-0.6b",
    folder: "nemotron-labs-unified-asr-0.6b",
    languages: UNIFIED_LANGUAGES,
    files: &[
        (
            "encoder.onnx",
            4_176_628,
            "3e985eef88699f66f34ff67decaa0136e3915f58d79dcc209240a6a8f9e23cf9",
        ),
        (
            "encoder.onnx.data",
            2_495_885_312,
            "ba6d0f46f2a4572c86503cfff437d935a3e0d9d759add4681f2f41984ae35510",
        ),
        (
            "decoder_joint.onnx",
            51_578_226,
            "da1e234ca1908dcce10e01f3cd5a4bab28583fe558d39a980a2f606240fd614c",
        ),
        (
            "tokenizer.model",
            296_524,
            "f910aa78502daf04410654c3211180e6f83aafd6ef23a38739f25b6568421ba7",
        ),
        (
            "vocab.txt",
            22_162,
            "332f1de681e281f857ee125392d536a1b8a1bfcada93d7e3f68e2a006ca84dc1",
        ),
    ],
}];

#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub token: String,
    pub model: &'static str,
    /// None: the model detects the language
    pub language: Option<String>,
    pub threads: usize,
    pub streams: usize,
    pub stream_seconds: u64,
    /// the sound before a step of the stream the model looks at, ms (multiples of 80)
    pub stream_left_ms: u64,
    /// the sound one step of the stream adds, ms (multiples of 80)
    pub stream_chunk_ms: u64,
    pub idle: u64,
    pub max_bytes: usize,
    pub timeout: u64,
    pub concurrency: usize,
    pub queue: usize,
    pub port: u16,
    pub models_dir: String,
}

impl Settings {
    pub const DEFAULT_MODEL: &'static str = "unified-asr-0.6b";

    pub fn spec(&self) -> &'static ModelSpec {
        MODELS
            .iter()
            .find(|m| m.name == self.model)
            .expect("checked at start")
    }

    pub fn from_env(env: &HashMap<String, String>) -> Result<Settings, ConfigError> {
        let get = |name: &str| {
            env.get(name)
                .map(|v| v.trim().to_string())
                .unwrap_or_default()
        };
        let token = get("PARAKEET_TOKEN");
        if token.chars().count() < 16 {
            return Err(ConfigError(
                "PARAKEET_TOKEN must be at least 16 characters (openssl rand -hex 24)".into(),
            ));
        }
        let raw_model = get("PARAKEET_MODEL");
        let model = if raw_model.is_empty() {
            Self::DEFAULT_MODEL
        } else {
            MODELS
                .iter()
                .map(|m| m.name)
                .find(|m| *m == raw_model)
                .ok_or_else(|| {
                    let names: Vec<&str> = MODELS.iter().map(|m| m.name).collect();
                    ConfigError(format!(
                        "PARAKEET_MODEL must be one of: {}",
                        names.join(", ")
                    ))
                })?
        };
        let spec = MODELS
            .iter()
            .find(|m| m.name == model)
            .expect("found above");
        let raw_language = get("PARAKEET_LANGUAGE");
        let language = normalize_language(&raw_language, spec.languages);
        if language.is_none()
            && !raw_language.is_empty()
            && !raw_language.eq_ignore_ascii_case("auto")
        {
            return Err(ConfigError(
                "PARAKEET_LANGUAGE must be auto or a language the model knows (ru, en, de…)".into(),
            ));
        }
        Ok(Settings {
            token,
            model,
            language,
            threads: int(env, "PARAKEET_THREADS", 4, 1, 64)? as usize,
            streams: int(env, "PARAKEET_STREAMS", 2, 1, 32)? as usize,
            stream_seconds: int(env, "PARAKEET_STREAM_SECONDS", 300, 10, 3600)?,
            stream_left_ms: frames(int(env, "PARAKEET_STREAM_LEFT_MS", 2240, 0, 10_000)?),
            stream_chunk_ms: frames(int(env, "PARAKEET_STREAM_CHUNK_MS", 560, 160, 2240)?),
            idle: int(env, "PARAKEET_IDLE", 20, 5, 600)?,
            max_bytes: int(env, "PARAKEET_MAX_MB", 25, 1, 500)? as usize * 1024 * 1024,
            timeout: int(env, "PARAKEET_TIMEOUT", 300, 10, 3600)?,
            concurrency: int(env, "PARAKEET_CONCURRENCY", 1, 1, 16)? as usize,
            queue: int(env, "PARAKEET_QUEUE", 8, 0, 256)? as usize,
            port: int(env, "PARAKEET_PORT", 8000, 1, 65535)? as u16,
            models_dir: Some(get("PARAKEET_MODELS_DIR"))
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "/models".into()),
        })
    }
}

fn int(
    env: &HashMap<String, String>,
    name: &str,
    default: u64,
    low: u64,
    high: u64,
) -> Result<u64, ConfigError> {
    let raw = env.get(name).map(|v| v.trim()).unwrap_or("");
    if raw.is_empty() {
        return Ok(default);
    }
    match raw.parse::<u64>() {
        Ok(v) if (low..=high).contains(&v) => Ok(v),
        _ => Err(ConfigError(format!(
            "{name} must be a whole number from {low} to {high}"
        ))),
    }
}

/// Rounded down to the 80 ms frame of the model.
fn frames(ms: u64) -> u64 {
    ms / 80 * 80
}

/// A language the model knows (ru, en…) from ru, RU, ru-RU or ru_RU; None for auto, empty or unknown.
pub fn normalize_language(value: &str, known: &[&str]) -> Option<String> {
    let raw = value.trim().to_ascii_lowercase().replace('_', "-");
    let base = raw.split('-').next().unwrap_or("");
    (base.len() >= 2 && base.len() <= 3 && known.contains(&base)).then(|| base.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    const TOKEN: (&str, &str) = ("PARAKEET_TOKEN", "0123456789abcdef");

    #[test]
    fn defaults() {
        let s = Settings::from_env(&env(&[TOKEN])).unwrap();
        assert_eq!(s.model, "unified-asr-0.6b");
        assert_eq!(s.language, None);
        assert_eq!(
            (s.threads, s.streams, s.stream_seconds, s.idle),
            (4, 2, 300, 20)
        );
        assert_eq!(s.max_bytes, 25 * 1024 * 1024);
        assert_eq!(
            (s.timeout, s.concurrency, s.queue, s.port),
            (300, 1, 8, 8000)
        );
        assert_eq!(s.models_dir, "/models");
        assert_eq!((s.stream_left_ms, s.stream_chunk_ms), (2240, 560));
        let s = Settings::from_env(&env(&[TOKEN, ("PARAKEET_STREAM_LEFT_MS", "1000")])).unwrap();
        assert_eq!(s.stream_left_ms, 960);
    }

    #[test]
    fn short_token_is_refused_without_its_value() {
        let e = Settings::from_env(&env(&[("PARAKEET_TOKEN", "secret-short")])).unwrap_err();
        assert!(e.0.contains("PARAKEET_TOKEN"));
        assert!(!e.0.contains("secret-short"));
    }

    #[test]
    fn bounds_are_checked() {
        let e = Settings::from_env(&env(&[TOKEN, ("PARAKEET_STREAMS", "99")])).unwrap_err();
        assert_eq!(e.0, "PARAKEET_STREAMS must be a whole number from 1 to 32");
        assert!(Settings::from_env(&env(&[TOKEN, ("PARAKEET_THREADS", "x")])).is_err());
    }

    #[test]
    fn language() {
        let s = Settings::from_env(&env(&[TOKEN, ("PARAKEET_LANGUAGE", "ru-RU")])).unwrap();
        assert_eq!(s.language.as_deref(), Some("ru"));
        let s = Settings::from_env(&env(&[TOKEN, ("PARAKEET_LANGUAGE", "auto")])).unwrap();
        assert_eq!(s.language, None);
        assert!(Settings::from_env(&env(&[TOKEN, ("PARAKEET_LANGUAGE", "zh")])).is_err());
        assert_eq!(
            normalize_language("EN_us", UNIFIED_LANGUAGES).as_deref(),
            Some("en")
        );
        assert_eq!(normalize_language("xx", UNIFIED_LANGUAGES), None);
    }

    #[test]
    fn unknown_model() {
        let e = Settings::from_env(&env(&[TOKEN, ("PARAKEET_MODEL", "big")])).unwrap_err();
        assert!(e.0.starts_with("PARAKEET_MODEL must be one of: unified-asr-0.6b"));
    }
}
