[English](README.md) | [Русский](README.ru.md) | **中文**

# mercurius-parakeet

在本机 CPU 上通过 [parakeet-rs](https://github.com/altunenes/parakeet-rs)（ONNX Runtime）使用 NVIDIA Parakeet 和
Nemotron 模型进行语音识别，不会把声音发送到任何地方。它是 [Mercurius](https://github.com/opencck/mercurius)
的可选服务，也可单独使用：整个文件走 OpenAI API 的语音识别路由，一段语音的流走 WebSocket。谁说了什么由相邻的服务
[mercurius-voiceprint](https://github.com/opencck/mercurius-voiceprint) 负责。

默认模型是 [nemotron-labs-unified-asr-0.6b](https://huggingface.co/nvidia/nemotron-labs-unified-asr-0.6b)：25
种语言，俄语和英语无需选择语言，文件和流使用同一个模型。只下载一次（约 2.5 GB，固定版本，每个文件都按大小和 SHA-256
校验），占用约 3 GB 内存。

## API

除 `/health` 外，所有路由都需要 `Authorization: Bearer <PARAKEET_TOKEN>`。

| 路由 | 响应 |
|---|---|
| `GET /health` | 模型加载后返回 `200`；否则 `503`，`"status":"loading"` 或 `"failed"` |
| `GET /v1/models` | 模型、其特征（`file`、`stream`）和语言 |
| `POST /v1/audio/transcriptions` | multipart 表单：`file`，可选 `language`、`response_format`（`json`、`text`、`verbose_json`——含每个词的时间） |
| `GET /v1/stream` | 一段语音的 WebSocket：`{"type":"start","language":"ru"}`（可选）→ 二进制 16 kHz 单声道 16 位 PCM，每条消息最多四秒 → `{"type":"end"}`；服务发送 `{"type":"partial","text"}`（到目前为止听到的全部文字），然后 `{"type":"final","text"}` 并关闭 |

常见格式的文件在内存中读取：WAV、MP3、FLAC、M4A，以及带 Opus 或 Vorbis 的 OGG 和 WebM（Telegram 语音消息、浏览器录音）。

## 运行

```bash
docker build -t mercurius-parakeet .
docker run -d -e PARAKEET_TOKEN=$(openssl rand -hex 24) -v ./models:/models -p 8000:8000 mercurius-parakeet
```

设置（除令牌外均可选）：`PARAKEET_LANGUAGE`（`auto`）、`PARAKEET_THREADS`（4）、`PARAKEET_STREAMS`（2）、
`PARAKEET_STREAM_SECONDS`（300）、`PARAKEET_STREAM_LEFT_MS` 和 `PARAKEET_STREAM_CHUNK_MS`（流的窗口）、
`PARAKEET_IDLE`（20）、`PARAKEET_MAX_MB`（25）、`PARAKEET_TIMEOUT`（300）、`PARAKEET_CONCURRENCY`（1）、
`PARAKEET_QUEUE`（8）、`PARAKEET_PORT`（8000）。详见 [BRIEF.md](BRIEF.md)。

## 开发

`cargo fmt --check`、`cargo clippy --no-default-features --all-targets -- -D warnings`、
`cargo test --no-default-features`——测试使用替身模型，不下载任何东西。

## 许可证

MIT，见 [LICENSE](LICENSE)。模型权重单独下载，并保留各自的许可证（默认模型为 OpenMDW-1.1）。
