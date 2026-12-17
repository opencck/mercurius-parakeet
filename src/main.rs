//! Start: settings, the model loaded in the background (health answers 503 meanwhile), the server, a stop on SIGTERM
//! and SIGINT. A bad setting stops the service with code 78 and names the variable, never its value.
// spec: services/parakeet/BRIEF.md#как-устроено
// ref: services/nemotron/mercurius_nemotron/__main__.py — the same order of start

use std::collections::HashMap;
use std::sync::Arc;

use mercurius_parakeet::config::Settings;
use mercurius_parakeet::http;
use mercurius_parakeet::recognizer::{Recognizer, State};

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .init();
    let env: HashMap<String, String> = std::env::vars().collect();
    let settings = match Settings::from_env(&env) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("configuration error: {e}");
            std::process::exit(78);
        }
    };
    let port = settings.port;
    let rec = Recognizer::new(settings);
    load(rec.clone());
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on port {port}: {e}");
            std::process::exit(1);
        }
    };
    tracing::info!(port, model = rec.settings().model, "listening");
    let served = axum::serve(listener, http::router(rec))
        .with_graceful_shutdown(stop())
        .await;
    if let Err(e) = served {
        eprintln!("server stopped: {e}");
        std::process::exit(1);
    }
}

#[cfg(feature = "model")]
fn load(rec: Arc<Recognizer>) {
    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        match mercurius_parakeet::model::load(rec.settings()) {
            Ok(model) => {
                tracing::info!(seconds = started.elapsed().as_secs(), "model loaded");
                rec.set(State::Ready(Arc::new(model)));
            }
            Err(e) => {
                tracing::error!(error = %e, "model not loaded");
                let class = e.split(':').next().unwrap_or("load").to_string();
                rec.set(State::Failed(class));
            }
        }
    });
}

#[cfg(not(feature = "model"))]
fn load(rec: Arc<Recognizer>) {
    rec.set(State::Failed("built without the model".into()));
}

async fn stop() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}
