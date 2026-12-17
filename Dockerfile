# Speech to text on this host: NVIDIA Parakeet / Nemotron models on the CPU with parakeet-rs (ONNX Runtime) behind an
# OpenAI-compatible POST /v1/audio/transcriptions and a WebSocket stream. Audio files are decoded in memory
# (symphonia, libopus for Opus); the model is downloaded once to /models from a pinned revision.
# A module of the Mercurius agent: https://github.com/opencck/mercurius
FROM rust:1.100-slim-trixie AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends libopus-dev libssl-dev pkg-config g++ ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked && mkdir -p /out && cp target/release/mercurius-parakeet /out/
# ONNX Runtime is linked statically by default; a shared build of it, if any, goes next to the binary
RUN find target/release -maxdepth 2 -name 'libonnxruntime*.so*' -exec cp {} /out/ \;

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends libopus0 ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10090 --home /models parakeet \
    && mkdir -p /models && chown parakeet /models
COPY --from=build /out/ /usr/local/bin/
ENV HOME=/tmp LD_LIBRARY_PATH=/usr/local/bin
USER parakeet
EXPOSE 8000
VOLUME /models
# 503 until the model is loaded (the first start downloads about 2.5 GB): the start period covers the download
HEALTHCHECK --interval=30s --timeout=5s --start-period=1800s --retries=3 \
    CMD ["curl", "-fsS", "-o", "/dev/null", "http://127.0.0.1:8000/health"]
ENTRYPOINT ["/usr/local/bin/mercurius-parakeet"]
