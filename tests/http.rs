//! The routes and the stream on a stand-in model: token, codes, response formats, the stream's messages and closes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mercurius_parakeet::config::Settings;
use mercurius_parakeet::engine::StandIn;
use mercurius_parakeet::http::{self, close};
use mercurius_parakeet::recognizer::{Recognizer, State};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const TOKEN: &str = "0123456789abcdef";

fn settings(pairs: &[(&str, &str)]) -> Settings {
    let mut env: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.insert("PARAKEET_TOKEN".into(), TOKEN.into());
    Settings::from_env(&env).unwrap()
}

/// A server on a free port; the model is ready unless `ready` is false.
async fn serve(pairs: &[(&str, &str)], ready: bool) -> (String, Arc<Recognizer>) {
    let rec = Recognizer::new(settings(pairs));
    if ready {
        rec.set(State::Ready(Arc::new(StandIn::new())));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = http::router(rec.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("127.0.0.1:{}", addr.port()), rec)
}

fn wav(seconds: usize) -> Vec<u8> {
    let samples = vec![200i16; 16_000 * seconds];
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::new();
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&16_000u32.to_le_bytes());
    v.extend_from_slice(&32_000u32.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

/// A raw HTTP/1.1 request over TCP: status and body.
async fn request(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n");
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).await.unwrap();
    let _ = s.write_all(body).await;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text[9..12].parse().unwrap();
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

fn form(file: &[u8], fields: &[(&str, &str)]) -> (String, Vec<u8>) {
    let boundary = "XboundaryX";
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(file);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn transcribe(
    addr: &str,
    file: &[u8],
    fields: &[(&str, &str)],
    token: &str,
) -> (u16, String) {
    let (ct, body) = form(file, fields);
    let headers = [
        ("Authorization", format!("Bearer {token}")),
        ("Content-Type", ct),
        ("Content-Length", body.len().to_string()),
    ];
    request(addr, "POST", "/v1/audio/transcriptions", &headers, &body).await
}

#[tokio::test(flavor = "multi_thread")]
async fn health_follows_the_model() {
    let (addr, rec) = serve(&[], false).await;
    let (status, body) = request(&addr, "GET", "/health", &[], b"").await;
    assert_eq!(status, 503);
    assert!(body.contains("\"status\":\"loading\""));
    rec.set(State::Ready(Arc::new(StandIn::new())));
    let (status, body) = request(&addr, "GET", "/health", &[], b"").await;
    assert_eq!(status, 200);
    assert!(body.contains("\"module\":\"parakeet\""));
    rec.set(State::Failed("load".into()));
    let (status, body) = request(&addr, "GET", "/health", &[], b"").await;
    assert_eq!(status, 503);
    assert!(body.contains("\"status\":\"failed\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn token_is_required() {
    let (addr, _) = serve(&[], true).await;
    assert_eq!(request(&addr, "GET", "/v1/models", &[], b"").await.0, 401);
    assert_eq!(
        transcribe(&addr, &wav(1), &[], "wrong-token-wrong").await.0,
        401
    );
    let (status, body) = request(
        &addr,
        "GET",
        "/v1/models",
        &[("Authorization", format!("Bearer {TOKEN}"))],
        b"",
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains("\"id\":\"unified-asr-0.6b\""));
    assert!(body.contains("\"traits\":[\"file\",\"stream\"]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn formats() {
    let (addr, _) = serve(&[], true).await;
    let (status, body) = transcribe(&addr, &wav(1), &[("model", "x")], TOKEN).await;
    assert_eq!((status, body.as_str()), (200, "{\"text\":\"w0 w1\"}"));
    let (status, body) = transcribe(&addr, &wav(1), &[("response_format", "text")], TOKEN).await;
    assert_eq!((status, body.as_str()), (200, "w0 w1"));
    let (status, body) = transcribe(
        &addr,
        &wav(1),
        &[("response_format", "verbose_json"), ("language", "ru")],
        TOKEN,
    )
    .await;
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["language"], "ru");
    assert_eq!(v["duration"], 1.0);
    assert_eq!(v["words"][1]["word"], "w1");
    assert_eq!(v["words"][1]["start"], 0.5);
    assert_eq!(
        transcribe(&addr, &wav(1), &[("response_format", "srt")], TOKEN)
            .await
            .0,
        400
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_and_bad_audio() {
    let (addr, _) = serve(&[("PARAKEET_MAX_MB", "1")], true).await;
    assert_eq!(
        transcribe(&addr, &vec![0u8; 2 * 1024 * 1024], &[], TOKEN)
            .await
            .0,
        413
    );
    let (status, body) = transcribe(&addr, b"this is not audio", &[], TOKEN).await;
    assert_eq!(status, 422);
    assert!(body.contains("unreadable_audio"));
    let (ct, body) = form(&wav(1), &[]);
    let headers = [
        ("Authorization", format!("Bearer {TOKEN}")),
        ("Content-Type", ct),
        ("Transfer-Encoding", "chunked".into()),
    ];
    let chunked = [
        format!("{:x}\r\n", body.len()).into_bytes(),
        body,
        b"\r\n0\r\n\r\n".to_vec(),
    ]
    .concat();
    assert_eq!(
        request(
            &addr,
            "POST",
            "/v1/audio/transcriptions",
            &headers,
            &chunked
        )
        .await
        .0,
        411
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn not_ready_answers_503() {
    let (addr, _) = serve(&[], false).await;
    assert_eq!(transcribe(&addr, &wav(1), &[], TOKEN).await.0, 503);
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(addr: &str, token: &str) -> Result<Ws, u16> {
    let mut req = format!("ws://{addr}/v1/stream")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

/// Reads until the close frame; its code.
async fn close_code(ws: &mut Ws) -> Option<u16> {
    let mut code = None;
    while let Some(Ok(m)) = ws.next().await {
        if let Message::Close(Some(f)) = m {
            code = Some(u16::from(f.code));
        }
    }
    code
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_partial_final_and_close() {
    let (addr, _) = serve(&[], true).await;
    let mut ws = connect(&addr, TOKEN).await.unwrap();
    ws.send(Message::text(r#"{"type":"start","language":"ru"}"#))
        .await
        .unwrap();
    ws.send(Message::binary(http::pcm_bytes(16_000)))
        .await
        .unwrap();
    let partial = ws.next().await.unwrap().unwrap();
    assert_eq!(
        partial.to_text().unwrap(),
        r#"{"text":"w0 w1","type":"partial"}"#
    );
    ws.send(Message::text(r#"{"type":"end"}"#)).await.unwrap();
    let last = ws.next().await.unwrap().unwrap();
    assert_eq!(
        last.to_text().unwrap(),
        r#"{"text":"w0 w1","type":"final"}"#
    );
    assert_eq!(close_code(&mut ws).await, Some(close::END));
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_refusals() {
    let (addr, _) = serve(&[("PARAKEET_STREAMS", "1")], true).await;
    assert_eq!(connect(&addr, "wrong-token-wrong").await.err(), Some(401));
    let mut first = connect(&addr, TOKEN).await.unwrap();
    assert_eq!(connect(&addr, TOKEN).await.err(), Some(503));
    // a message of more than four seconds breaks the stream and frees the place
    first
        .send(Message::binary(vec![0u8; http::MAX_CHUNK_BYTES + 2]))
        .await
        .unwrap();
    let code = close_code(&mut first).await;
    assert!(
        matches!(code, Some(close::BROKEN) | Some(close::TOO_LONG)),
        "{code:?}"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(connect(&addr, TOKEN).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_over_the_limit_and_broken_messages() {
    let (addr, _) = serve(&[("PARAKEET_STREAM_SECONDS", "10")], true).await;
    let mut ws = connect(&addr, TOKEN).await.unwrap();
    for _ in 0..3 {
        ws.send(Message::binary(http::pcm_bytes(64_000)))
            .await
            .unwrap();
    }
    assert_eq!(close_code(&mut ws).await, Some(close::TOO_LONG));
    let mut ws = connect(&addr, TOKEN).await.unwrap();
    ws.send(Message::text("not json")).await.unwrap();
    assert_eq!(close_code(&mut ws).await, Some(close::BROKEN));
}
