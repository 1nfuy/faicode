# 🤖 fai

<p>
  <!-- состояние -->
  <a href="https://github.com/OWNER/REPO/actions/workflows/ci.yml"><img src="https://img.shields.io/badge/CI-cargo%20test-brightgreen?logo=githubactions&label=CI" alt="CI: cargo test"></a>
  <img src="https://img.shields.io/badge/status-active-brightgreen" alt="status: active">
  <!-- публикация (загорятся после push/publish) -->
  <a href="https://crates.io/crates/fai"><img src="https://img.shields.io/crates/v/fai" alt="crates.io version"></a>
  <a href="https://docs.rs/fai"><img src="https://img.shields.io/docsrs/fai" alt="docs.rs"></a>
  <!-- стек и контракт -->
  <img src="https://img.shields.io/badge/rust-2021-orange?logo=rust" alt="Rust 2021">
  <img src="https://img.shields.io/badge/license-MIT-blue" alt="license MIT">
  <img src="https://img.shields.io/badge/tests-60%20passed-brightgreen" alt="tests: 60 passed">
  <img src="https://img.shields.io/badge/stdout-JSON%200%2F1%2F3-blueviolet" alt="stdout: one JSON line, exit 0/1/3">
  <img src="https://img.shields.io/badge/async-tokio-blue" alt="async: tokio">
  <img src="https://img.shields.io/badge/platform-windows%20%7C%20linux%20%7C%20macos-informational" alt="platform: windows | linux | macos">
</p>

> **TUI-агент на Rust**: три зоны (лог / ввод / статус) с Rounded-рамками и
> цветами из палитры FAI. Ввод уходит в живой агентский цикл «модель → вызов
> тула → результат → продолжение» поверх провайдера **GigaChat** (OAuth +
> SSE-стрим по кускам), инструменты read/write/list/bash заперты в песочнице
> workspace, Ctrl-C отменяет запрос и восстанавливает терминал. Скорость —
> async Rust (tokio): ни одного блокирующего IO в async-пути.
>
> Headless-режим (`--headless`) остался: одна JSON-строка в stdout и коды
> возврата 0 / 1 / 3. Один крейт, без workspace. Бинарник — `fai`.

---

## ✨ Возможности

| # | Требование | Реализация |
|---|---|---|
| R1 | OAuth-токен GigaChat и SSE-стрим текста по кускам | [`src/provider.rs`](src/provider.rs) (`GigaChatProvider`: `ensure_token`, `stream_text`) |
| R2 | Цикл «вызов тула → результат → продолжение» | [`src/agent.rs`](src/agent.rs) (`Agent::run`), вживую в TUI [`src/app.rs`](src/app.rs) |
| R3 | Битый JSON в аргументах тула → ретрай с текстом ошибки, максимум 3, не паника | [`src/agent.rs`](src/agent.rs) (`MAX_ARGUMENT_RETRIES`) |
| R4 | Путь вне workspace или симлинк наружу → отказ | [`src/tools.rs`](src/tools.rs) (`check_path`, `resolve_within`) |
| R5 | Лимит 40 шагов → чистый выход, не зависание | [`src/agent.rs`](src/agent.rs) (`MAX_AGENT_STEPS`) |
| R6 | Инструменты read, write, list, bash | [`src/tools.rs`](src/tools.rs) |
| R7 | TUI: три зоны, Rounded-рамки, цвета из theme, Ctrl-C восстанавливает терминал | [`src/tui.rs`](src/tui.rs) + [`src/theme.rs`](src/theme.rs) |
| R8 | Headless-режим, JSON в stdout, коды 0 / 1 / 3 | [`src/headless.rs`](src/headless.rs), [`src/main.rs`](src/main.rs) |

Принципы (`AGENTS.md`): никаких `unwrap`/`expect` вне тестов, никакого
блокирующего IO в async (только `tokio::fs` / `tokio::process` / `tokio::io`),
цвета — только в `src/theme.rs`, отмена — `CancellationToken`. Не понял
требование — остановился и спросил.

## 🚀 Быстрый старт

```sh
cargo build   # target/debug/fai
cargo test    # 60 тестов: unit + приёмочные на бинарнике
```

### TUI (режим по умолчанию)

```sh
fai                       # запуск TUI, ввод промпта в нижней зоне
fai "привет"              # позиционный аргумент — автоотправка при старте
fai --prompt "привет"     # то же через флаг
FAI_CLIENT_ID=... FAI_CLIENT_SECRET=... fai   # провайдер настроен из env
```

Зоны (R7): **лог** (всё доступное место сверху), **статус** (строка над
вводом), **ввод** (последняя строка). Ответ модели дописывается в лог с `◯ `,
запрос — с `▸ `, ошибки — с `✖ `.

Клавиши:

| Клавиша | Действие |
|---|---|
| печатные символы | ввод в нижнюю зону (лимит 512 символов) |
| Backspace | удалить символ |
| Enter | отправить запрос в агентский цикл (R2/R3/R5 на R1 с R6 и песочницей R4) |
| Esc | выход (восстанавливает терминал) |
| Ctrl-C | отмена текущего запроса (терминал остаётся); в простое — выход с восстановлением терминала (R7) |
| Ctrl-T | переключить светлая/тёмная тема (hex-значения только из `src/theme.rs`) |
| Ctrl-L | очистить лог |
| Ctrl-U | очистить ввод |

### Headless (`--headless`, R8)

```sh
fai --headless --prompt "скажи привет" --workspace .
echo "скажи привет" | fai --headless
fai --headless "скажи привет"
fai --headless --help        # код 0, текст в stdout
fai --headless --version
```

stdout headless-прогона — ровно одна JSON-строка:

```json
{"result":"..."}   # успех   -> код 0
{"error":"..."}    # ошибка  -> код 1
{"error":"cancelled"} # отмена -> код 3
```

## ⚙️ Настройки провайдера (и не только)

Приоритет: **CLI-флаги > env (`FAI_*`) > конфиг-файл > дефолты.**

| Флаг | Env | Ключ файла | По умолчанию |
|---|---|---|---|
| `--client-id ID` | `FAI_CLIENT_ID` | `client_id` | — |
| `--client-secret SECRET` | `FAI_CLIENT_SECRET` | `client_secret` | — |
| `--auth-endpoint URL` | `FAI_AUTH_ENDPOINT` | `auth_endpoint` | `https://ngw.devices.sberbank.ru:9443/api/v2/oauth` |
| `--api-endpoint URL` | `FAI_API_ENDPOINT` | `api_endpoint` | `https://gigachat.devices.sberbank.ru/api/v1/chat/completions` |
| `--model NAME` | `FAI_MODEL` | `model` | `GigaChat-Pro` |
| `--temperature N` | `FAI_TEMPERATURE` | `temperature` | `0.7` |
| `--timeout SECS` | `FAI_TIMEOUT_SECS` | `timeout_secs` | `120` |
| `--leeway SECS` | `FAI_LEEWAY_SECS` | `leeway_secs` | `120` |
| `--workspace PATH` | `FAI_WORKSPACE` | `workspace` | текущий каталог |
| `--theme light\|dark` | `FAI_THEME` | `theme` | `light` |
| `--config PATH` | `FAI_CONFIG` | — | `./fai.conf`, `~/.fai/config` |

Формат файла (`fai.conf` / `~/.fai/config`): строки `ключ = значение`,
комментарии `#`/`;`, значения можно в кавычках. Без `client_id`/`client_secret`
провайдер честно падает `{"error":"oauth: ..."}` кодом 1 — не паника и не
зависание (таймаут reqwest рвёт зависший сетевой шаг, лимит R5 рвёт
зацикленную модель).

## 🗺️ Карта кода

```
src/
  main.rs      CLI: TUI по умолчанию / --headless; коды 0/1/3; справка и версия
  lib.rs       публичные типы крейта (re-export модулей)
  app.rs       TUI-цикл (R7 + живой агент): события, ввод, отрисовка, Ctrl-C/T/L/U
  agent.rs     цикл R2/R3/R5: Model/Tool трейт, MAX_AGENT_STEPS=40, ретраи=3
  provider.rs  GigaChat (R1): OAuth-обмен (настройки из Config) + SSE-стрим chat/completions
  tools.rs     read/write/list/bash (R6), песочница workspace (R4), отказ симлинкам
  tui.rs       TUI-примитивы (R7): 3 зоны, Rounded-рамки, Ctrl-C восстанавливает терминал
  theme.rs     🎨 палитра FAI (ФИИ МГУ): светлая по умолчанию + тёмная — только здесь цвета
  config.rs    настройки: CLI/env/файл/дефолты (R1/R8)
  session.rs   состояние диалога и отмена через CancellationToken
```

## 🧪 Тесты

Приёмочные тесты живут рядом с кодом (`#[cfg(test)]` в `src/*`, bin-тесты в
[`src/main.rs`](src/main.rs)) — по одному на каждое R1–R8:

- 🧪 mock-провайдер и SSE-фикстуры: нормальный ответ, битый JSON, обрыв стрима, отмена токена до сети
- 📁 песочница R4: `..`-выход, абсолютные пути, симлинки наружу, отказ без паники
- 🔁 R3: битые аргументы → текст ошибки в результат, ретрай ≤ 3, не паника
- 🧮 R5: зацикленная модель → выход по лимиту шагов кодом 1, не зависание (тест с таймаутом)
- 🖥️ R7: три зоны, Rounded-глифы, цвета из theme, Ctrl-C восстанавливает терминал
- 🧾 R8: `cargo test` сам собирает актуальный `target/debug/fai` и гоняет его без сети/секретов: пустой client_id → код 1 c одной JSON-строкой, битый флаг → код 1, `--help`/`--version` → код 0; плюс headless с пустым промптом → код 1
- ⚙️ config: дефолты, разбор файла (комментарии, кавычки, битые числа игнорируются), CLI бьёт env/файл, workspace пуст до `load`

## 📦 Публикация

После `git push` на GitHub динамические плашки загорятся сами:

- **CI** — [`.github/workflows/ci.yml`](.github/workflows/ci.yml): `cargo fmt --check` + `cargo build --all-targets` + `cargo test` на Ubuntu и Windows. Бейдж CI в шапке ведёт на `OWNER/REPO` — после push замени на свой путь (картинка статическая «cargo test» уже показывает 60 passed, так что README не битый и до этого).
- **crates.io / docs.rs** — загорятся после `cargo publish` (бейджи уже канонические).

## 📄 Лицензия

MIT — см. [LICENSE](LICENSE).
