[English](README.md) | **Русский** | [中文](README.cn.md)

# mercurius-parakeet

Распознавание речи на своей машине, на процессоре, моделями NVIDIA Parakeet и Nemotron через
[parakeet-rs](https://github.com/altunenes/parakeet-rs) (ONNX Runtime), без отправки звука куда-либо. Необязательный
сервис [Меркуриуса](https://github.com/opencck/mercurius), работает и сам по себе: файл целиком — маршрутом
распознавания речи OpenAI API, поток одной речи — по WebSocket. Кто что сказал — работа соседнего сервиса
[mercurius-voiceprint](https://github.com/opencck/mercurius-voiceprint).

Модель по умолчанию — [nemotron-labs-unified-asr-0.6b](https://huggingface.co/nvidia/nemotron-labs-unified-asr-0.6b):
25 языков, русский и английский без выбора языка, одна модель для файлов и потока. Скачивается один раз (около 2,5 ГБ,
закреплённая ревизия, каждый файл сверяется по размеру и SHA-256), в памяти — около 3 ГБ.

## API

Все маршруты, кроме `/health`, требуют `Authorization: Bearer <PARAKEET_TOKEN>`.

| Маршрут | Ответ |
|---|---|
| `GET /health` | `200`, когда модель загружена; `503` с `"status":"loading"` или `"failed"` |
| `GET /v1/models` | модель, её признаки (`file`, `stream`) и языки |
| `POST /v1/audio/transcriptions` | форма multipart: `file`, необязательные `language`, `response_format` (`json`, `text`, `verbose_json` — с временем каждого слова) |
| `GET /v1/stream` | WebSocket одной речи: `{"type":"start","language":"ru"}` (необязательно) → двоичный PCM 16 кГц моно 16 бит, до четырёх секунд в сообщении → `{"type":"end"}`; сервис шлёт `{"type":"partial","text"}` — весь услышанный текст, затем `{"type":"final","text"}` и закрывает |

Файлы обычных видов читаются в памяти: WAV, MP3, FLAC, M4A, OGG и WebM с Opus или Vorbis (голосовые Telegram, записи
браузера).

## Запуск

```bash
docker build -t mercurius-parakeet .
docker run -d -e PARAKEET_TOKEN=$(openssl rand -hex 24) -v ./models:/models -p 8000:8000 mercurius-parakeet
```

Настройки (все необязательны, кроме токена): `PARAKEET_LANGUAGE` (`auto`), `PARAKEET_THREADS` (4), `PARAKEET_STREAMS`
(2), `PARAKEET_STREAM_SECONDS` (300), `PARAKEET_STREAM_LEFT_MS` и `PARAKEET_STREAM_CHUNK_MS` (окно потока),
`PARAKEET_IDLE` (20), `PARAKEET_MAX_MB` (25), `PARAKEET_TIMEOUT` (300), `PARAKEET_CONCURRENCY` (1), `PARAKEET_QUEUE`
(8), `PARAKEET_PORT` (8000). Подробно — [BRIEF.md](BRIEF.md).

## Разработка

`cargo fmt --check`, `cargo clippy --no-default-features --all-targets -- -D warnings`,
`cargo test --no-default-features` — тесты идут на подставной модели и ничего не скачивают.

## Лицензия

MIT, см. [LICENSE](LICENSE). Веса моделей скачиваются отдельно и остаются под своими лицензиями (у модели по
умолчанию — OpenMDW-1.1).
