//! mercurius-parakeet: speech to text on this host with NVIDIA Parakeet and Nemotron models on the CPU — whole
//! recordings in the form of the OpenAI API and a stream of one speech over a WebSocket.
// spec: brief/internet.md#сервис-parakeet-без-настройки

pub mod audio;
pub mod config;
pub mod engine;
pub mod http;
#[cfg(feature = "model")]
pub mod model;
pub mod recognizer;
