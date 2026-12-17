# references/ — референсы сервиса parakeet

Репозитории-первоисточники сервиса, подключённые сабмодулями. Правила — как у
[индекса основного репозитория](https://github.com/opencck/mercurius/blob/master/references/README.md): версия —
коммит сабмодуля, конспект привязан к версии, обновление — запись в журнал. Конспекты лежат в основном репозитории
(`docs/notes/`); ссылки из кода — от корня основного репозитория:
`ref: services/parakeet/references/<репо>/<файл>@<коммит>:L<от>-L<до>`.

## Зафиксированные версии

| Репозиторий | Путь | Ветка | Коммит | Дата коммита | Проверено | Конспект |
|---|---|---|---|---|---|---|
| [altunenes/parakeet-rs](https://github.com/altunenes/parakeet-rs) | [parakeet-rs/](parakeet-rs/) | `master` | `ddf25e4` | 2026-12-11 | 2026-12-17 | `docs/notes/parakeet.md`, `docs/notes/speaker-recognition.md` (диаризация — для сервиса `voiceprint`) |

## Журнал изменений

Новые записи — сверху.

### 2026-12-17 — coro: перенесён в референсы сервиса voiceprint

- Решение владельца агента: голоса — отдельный сервис `mercurius-voiceprint`; `coro` нужен ему (склейка слов с
  говорящими), а не распознаванию. Теперь — `services/voiceprint/references/coro`.
- `parakeet-rs` остаётся здесь: на нём движок распознавания; `voiceprint` берёт из него диаризацию и ссылается на
  этот путь.

### 2026-12-17 — parakeet-rs, coro: добавлены

- **parakeet-rs** (MIT или Apache-2.0, Rust): модели NVIDIA Parakeet и Nemotron на ONNX Runtime — TDT v3 и Unified
  (25 языков), Nemotron 3.5 (40 языков, поток), Multitalker и Multitalker TDT (текст по говорящим), Nemotron-3
  Diarization (до 8 голосов, поток), скрипты экспорта из NeMo. Основа движка сервиса.
- **coro** (MIT, Python): готовый сервер «кто что сказал» с API OpenAI и Deepgram — образец формы ответа с
  говорящими, обращения с языком, лицензий моделей; Sortformer у него — через NeMo, не ONNX.
- Не добавлены: `k2-fsa/sherpa-onnx` и `NVIDIA/NeMo` — огромные; нужное из их документации лежит статьями в
  `docs/` основного репозитория.
