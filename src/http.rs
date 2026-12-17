//! The routes: health, the model list, a whole file in the form of the OpenAI API, and the stream of one speech over
//! a WebSocket. The token is checked before any body is read and before the handshake.
// spec: services/parakeet/BRIEF.md#как-устроено
// ref: services/nemotron/mercurius_nemotron/server.py — the same routes, codes and close codes

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Multipart, State as AxumState};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::audio;
use crate::engine::{EngineError, Session};
use crate::recognizer::{Recognizer, Refusal, State, StreamPlace};

pub const MODULE: &str = "parakeet";
/// The longest sound in one binary message of the stream: four seconds of 16 kHz 16-bit mono.
pub const MAX_CHUNK_BYTES: usize = 4 * 16_000 * 2;

pub fn router(rec: Arc<Recognizer>) -> Router {
    let limit = rec.settings().max_bytes + 64 * 1024; // the form around the file
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route(
            "/v1/audio/transcriptions",
            post(transcriptions).layer(DefaultBodyLimit::max(limit)),
        )
        .route("/v1/stream", get(stream))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "not found", "not_found") })
        .with_state(rec)
}

fn error(status: StatusCode, message: &str, code: &str) -> Response {
    let kind = if status.is_server_error() {
        "server_error"
    } else {
        "invalid_request_error"
    };
    (
        status,
        axum::Json(json!({"error": {"message": message, "type": kind, "code": code}})),
    )
        .into_response()
}

fn busy() -> Response {
    let mut r = error(
        StatusCode::SERVICE_UNAVAILABLE,
        "busy, try again shortly",
        "busy",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    r
}

fn not_ready() -> Response {
    let mut r = error(
        StatusCode::SERVICE_UNAVAILABLE,
        "the model is not loaded yet",
        "not_ready",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
    r
}

fn authorized(rec: &Recognizer, headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(given) = value.strip_prefix("Bearer ") else {
        return false;
    };
    given
        .as_bytes()
        .ct_eq(rec.settings().token.as_bytes())
        .into()
}

fn unauthorized() -> Response {
    error(
        StatusCode::UNAUTHORIZED,
        "a valid token is required",
        "invalid_api_key",
    )
}

async fn health(AxumState(rec): AxumState<Arc<Recognizer>>) -> Response {
    let state = rec.state();
    let mut body = json!({"status": state.name(), "module": MODULE, "model": rec.settings().model});
    match state {
        State::Ready(_) => (StatusCode::OK, axum::Json(body)).into_response(),
        State::Failed(class) => {
            body["error"] = Value::String(class);
            (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response()
        }
        State::Loading => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(body)).into_response(),
    }
}

async fn models(AxumState(rec): AxumState<Arc<Recognizer>>, headers: HeaderMap) -> Response {
    if !authorized(&rec, &headers) {
        return unauthorized();
    }
    let spec = rec.settings().spec();
    axum::Json(json!({"object": "list", "data": [{
        "id": spec.name,
        "object": "model",
        "owned_by": "mercurius-parakeet",
        "traits": ["file", "stream"],
        "languages": spec.languages,
        "ready": matches!(rec.state(), State::Ready(_)),
    }]}))
    .into_response()
}

async fn transcriptions(
    AxumState(rec): AxumState<Arc<Recognizer>>,
    headers: HeaderMap,
    form: Multipart,
) -> Response {
    if !authorized(&rec, &headers) {
        return unauthorized();
    }
    let Some(length) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return error(
            StatusCode::LENGTH_REQUIRED,
            "Content-Length is required",
            "length_required",
        );
    };
    if length > rec.settings().max_bytes + 64 * 1024 {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the file is over the limit",
            "file_too_large",
        );
    }
    let ticket = match rec.ticket() {
        Ok(t) => t,
        Err(Refusal::NotReady) => return not_ready(),
        Err(_) => return busy(),
    };
    let (file, language, format) = match read_form(form, rec.settings().max_bytes).await {
        Ok(v) => v,
        Err(r) => return r,
    };
    let started = Instant::now();
    match rec.transcribe(ticket, file, language.as_deref()).await {
        Ok((transcript, seconds)) => {
            tracing::info!(
                seconds = format!("{seconds:.1}"),
                ms = started.elapsed().as_millis() as u64,
                chars = transcript.text.chars().count(),
                "file recognised"
            );
            match format.as_str() {
                "text" => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    transcript.text,
                )
                    .into_response(),
                "verbose_json" => axum::Json(json!({
                    "task": "transcribe",
                    "language": rec.language(language.as_deref()).unwrap_or_else(|| "auto".into()),
                    "duration": seconds,
                    "text": transcript.text,
                    "words": transcript.words,
                    "segments": [],
                }))
                .into_response(),
                _ => axum::Json(json!({"text": transcript.text})).into_response(),
            }
        }
        Err(Refusal::NotReady) => not_ready(),
        Err(Refusal::Busy) => busy(),
        Err(Refusal::Audio(e)) => {
            tracing::info!(reason = %e, "unreadable audio");
            error(StatusCode::UNPROCESSABLE_ENTITY, &e.0, "unreadable_audio")
        }
        Err(Refusal::TimedOut(limit)) => error(
            StatusCode::GATEWAY_TIMEOUT,
            &format!("recognition took longer than {limit} seconds"),
            "timeout",
        ),
        Err(Refusal::Failed(e)) => {
            tracing::error!(error = %e, "recognition failed");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "recognition failed",
                "server_error",
            )
        }
    }
}

/// The form: `file` (required), `language`, `response_format`; `model` and `prompt` are accepted and not used.
async fn read_form(
    mut form: Multipart,
    max: usize,
) -> Result<(Vec<u8>, Option<String>, String), Response> {
    let bad = |m: &str| error(StatusCode::BAD_REQUEST, m, "invalid_request");
    let (mut file, mut language, mut format) = (None, None, "json".to_string());
    loop {
        let field = match form.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(_) => return Err(bad("a broken form")),
        };
        match field.name().unwrap_or("") {
            "file" => {
                let data = field.bytes().await.map_err(|_| bad("a broken form"))?;
                if data.len() > max {
                    return Err(error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "the file is over the limit",
                        "file_too_large",
                    ));
                }
                file = Some(data.to_vec());
            }
            "language" => language = Some(field.text().await.map_err(|_| bad("a broken form"))?),
            "response_format" => format = field.text().await.map_err(|_| bad("a broken form"))?,
            _ => {
                let _ = field.bytes().await;
            }
        }
    }
    if !matches!(format.as_str(), "json" | "text" | "verbose_json") {
        return Err(bad("response_format must be json, text or verbose_json"));
    }
    let file = file.ok_or_else(|| bad("the form has no file"))?;
    Ok((file, language.filter(|l| !l.trim().is_empty()), format))
}

async fn stream(
    AxumState(rec): AxumState<Arc<Recognizer>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !authorized(&rec, &headers) {
        return unauthorized();
    }
    // the place is taken before the handshake and given back whatever ends the stream
    let place = match rec.place() {
        Ok(p) => p,
        Err(Refusal::NotReady) => return not_ready(),
        Err(_) => return busy(),
    };
    ws.max_message_size(MAX_CHUNK_BYTES + 1024)
        .max_frame_size(MAX_CHUNK_BYTES + 1024)
        .on_upgrade(move |socket| speech(socket, rec, place))
}

/// Close codes of the stream.
pub mod close {
    pub const END: u16 = 1000;
    pub const IDLE: u16 = 1001;
    pub const BROKEN: u16 = 1002;
    pub const TOO_LONG: u16 = 1009;
    pub const FAILED: u16 = 1011;
}

async fn send(socket: &mut WebSocket, value: Value) -> bool {
    socket
        .send(Message::Text(Utf8Bytes::from(value.to_string())))
        .await
        .is_ok()
}

async fn finish(mut socket: WebSocket, code: u16, message: Option<&str>) {
    if let Some(m) = message {
        let _ = send(&mut socket, json!({"type": "error", "message": m})).await;
    }
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: Utf8Bytes::from(""),
        })))
        .await;
}

/// Runs a step of the session on a blocking thread and gives the session back.
async fn step(
    session: Box<dyn Session>,
    samples: Option<Vec<f32>>,
) -> (Box<dyn Session>, Result<String, EngineError>) {
    let joined = tokio::task::spawn_blocking(move || {
        let mut session = session;
        let r = match samples {
            Some(s) => session.push(&s),
            None => session.finish(),
        };
        (session, r)
    })
    .await;
    match joined {
        Ok(v) => v,
        // the thread panicked: the session is gone with it
        Err(_) => (
            Box::new(Gone),
            Err(EngineError::Failed("the recognising thread stopped".into())),
        ),
    }
}

struct Gone;

impl Session for Gone {
    fn push(&mut self, _: &[f32]) -> Result<String, EngineError> {
        Err(EngineError::Failed("gone".into()))
    }
    fn finish(&mut self) -> Result<String, EngineError> {
        Err(EngineError::Failed("gone".into()))
    }
}

async fn speech(mut socket: WebSocket, rec: Arc<Recognizer>, place: StreamPlace) {
    let idle = Duration::from_secs(rec.settings().idle);
    let limit = rec.settings().stream_seconds as usize * audio::RATE as usize;
    let started = Instant::now();
    // the place is held at most this long, whatever the client sends; pings do not count as speech
    let until = started + wall(rec.settings().stream_seconds);
    let mut spoke = started;
    let mut session: Option<Box<dyn Session>> = None;
    let (mut heard, mut last) = (0usize, String::new());
    let open = |language: Option<&str>| place.session(rec.language(language).as_deref());
    loop {
        let now = Instant::now();
        if now >= until {
            return finish(socket, close::TOO_LONG, Some("the stream is open too long")).await;
        }
        let wait = (spoke + idle)
            .saturating_duration_since(now)
            .min(until - now);
        let message = match tokio::time::timeout(wait, socket.recv()).await {
            Err(_) if Instant::now() >= until => {
                return finish(socket, close::TOO_LONG, Some("the stream is open too long")).await;
            }
            Err(_) => return finish(socket, close::IDLE, Some("the client is silent")).await,
            Ok(None) | Ok(Some(Err(_))) => return,
            Ok(Some(Ok(m))) => m,
        };
        if matches!(message, Message::Text(_) | Message::Binary(_)) {
            spoke = Instant::now();
        }
        match message {
            Message::Text(text) => {
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else {
                    return finish(socket, close::BROKEN, Some("a message is not JSON")).await;
                };
                match v.get("type").and_then(Value::as_str) {
                    Some("start") if session.is_none() => {
                        match open(v.get("language").and_then(Value::as_str)) {
                            Ok(s) => session = Some(s),
                            Err(_) => {
                                return finish(socket, close::FAILED, Some("recognition failed"))
                                    .await;
                            }
                        }
                    }
                    Some("end") => {
                        let s = match session.take() {
                            Some(s) => s,
                            None => match open(None) {
                                Ok(s) => s,
                                Err(_) => {
                                    return finish(
                                        socket,
                                        close::FAILED,
                                        Some("recognition failed"),
                                    )
                                    .await;
                                }
                            },
                        };
                        let (_, r) = step(s, None).await;
                        let Ok(text) = r else {
                            return finish(socket, close::FAILED, Some("recognition failed")).await;
                        };
                        tracing::info!(
                            seconds = format!("{:.1}", heard as f32 / audio::RATE as f32),
                            ms = started.elapsed().as_millis() as u64,
                            chars = text.chars().count(),
                            "stream recognised"
                        );
                        let _ = send(&mut socket, json!({"type": "final", "text": text})).await;
                        return finish(socket, close::END, None).await;
                    }
                    _ => return finish(socket, close::BROKEN, Some("an unknown message")).await,
                }
            }
            Message::Binary(bytes) => {
                if bytes.len() < 2 {
                    return finish(socket, close::BROKEN, Some("a message holds no sound")).await;
                }
                if bytes.len() > MAX_CHUNK_BYTES {
                    return finish(
                        socket,
                        close::BROKEN,
                        Some("a message holds more than four seconds"),
                    )
                    .await;
                }
                let samples = audio::pcm16(&bytes);
                heard += samples.len();
                if heard > limit {
                    return finish(
                        socket,
                        close::TOO_LONG,
                        Some("the speech is over the limit"),
                    )
                    .await;
                }
                let s = match session.take() {
                    Some(s) => s,
                    None => match open(None) {
                        Ok(s) => s,
                        Err(_) => {
                            return finish(socket, close::FAILED, Some("recognition failed")).await;
                        }
                    },
                };
                let (s, r) = step(s, Some(samples)).await;
                session = Some(s);
                match r {
                    Ok(text) if text != last => {
                        last = text.clone();
                        if !send(&mut socket, json!({"type": "partial", "text": text})).await {
                            return;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => {
                        return finish(socket, close::FAILED, Some("recognition failed")).await;
                    }
                }
            }
            Message::Close(_) => return,
            Message::Ping(_) | Message::Pong(_) => {}
        }
    }
}

/// The longest a stream may stay open: its sound limit, half again for pauses, and half a minute.
pub fn wall(stream_seconds: u64) -> Duration {
    Duration::from_secs(stream_seconds + stream_seconds / 2 + 30)
}

/// For tests: the bytes of a PCM chunk of `samples` silence-free samples.
pub fn pcm_bytes(samples: usize) -> Bytes {
    Bytes::from(vec![0x10u8; samples * 2])
}
