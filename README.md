**English** | [Русский](README.ru.md) | [中文](README.cn.md)

# mercurius-parakeet

Speech to text on the machine itself, on a CPU, with NVIDIA Parakeet and Nemotron models through
[parakeet-rs](https://github.com/altunenes/parakeet-rs) (ONNX Runtime), without sending the audio anywhere. An
optional service of [Mercurius](https://github.com/opencck/mercurius), usable on its own: a whole file by the
speech-to-text route of the OpenAI API and a stream of one speech over a WebSocket. Who said what is the job of a
sibling service, [mercurius-voiceprint](https://github.com/opencck/mercurius-voiceprint).

The default model is [nemotron-labs-unified-asr-0.6b](https://huggingface.co/nvidia/nemotron-labs-unified-asr-0.6b):
25 languages, Russian and English without choosing the language, one model for files and for the stream. It is
downloaded once (about 2.5 GB, a pinned revision, every file checked by size and SHA-256) and takes about 3 GB of
memory.

## API

Every route except `/health` needs `Authorization: Bearer <PARAKEET_TOKEN>`.

| Route | Answer |
|---|---|
| `GET /health` | `200` once the model is loaded; `503` with `"status":"loading"` or `"failed"` |
| `GET /v1/models` | the model, its traits (`file`, `stream`) and languages |
| `POST /v1/audio/transcriptions` | multipart form: `file`, optional `language`, `response_format` (`json`, `text`, `verbose_json` with the time of each word) |
| `GET /v1/stream` | a WebSocket of one speech: `{"type":"start","language":"ru"}` (optional) → binary 16 kHz mono 16-bit PCM, up to four seconds in one message → `{"type":"end"}`; the service sends `{"type":"partial","text"}` with the whole text heard so far, then `{"type":"final","text"}` and closes |

Files of any common kind are read in memory: WAV, MP3, FLAC, M4A, OGG and WebM with Opus or Vorbis (Telegram voice
messages, browser recordings).

## Run

```bash
docker build -t mercurius-parakeet .
docker run -d -e PARAKEET_TOKEN=$(openssl rand -hex 24) -v ./models:/models -p 8000:8000 mercurius-parakeet
```

Settings (all optional except the token): `PARAKEET_LANGUAGE` (`auto`), `PARAKEET_THREADS` (4), `PARAKEET_STREAMS`
(2), `PARAKEET_STREAM_SECONDS` (300), `PARAKEET_STREAM_LEFT_MS` and `PARAKEET_STREAM_CHUNK_MS` (the window of the
stream), `PARAKEET_IDLE` (20), `PARAKEET_MAX_MB` (25), `PARAKEET_TIMEOUT` (300), `PARAKEET_CONCURRENCY` (1),
`PARAKEET_QUEUE` (8), `PARAKEET_PORT` (8000). Details — [BRIEF.md](BRIEF.md).

## Development

`cargo fmt --check`, `cargo clippy --no-default-features --all-targets -- -D warnings`,
`cargo test --no-default-features` — the tests run on a stand-in model and download nothing.

## License

MIT, see [LICENSE](LICENSE). Model weights are downloaded separately and keep their own licences (OpenMDW-1.1 for the
default model).
