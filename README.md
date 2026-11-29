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
  <img src="https://img.shields.io/badge/tests-51%20passed-brightgreen" alt="tests: 51 passed">
  <img src="https://img.shields.io/badge/stdout-JSON%200%2F1%2F3-blueviolet" alt="stdout: one JSON line, exit 0/1/3">
  <img src="https://img.shields.io/badge/async-tokio-blue" alt="async: tokio">
  <img src="https://img.shields.io/badge/platform-windows%20%7C%20linux%20%7C%20macos-informational" alt="platform: windows | linux | macos">
</p>

> **Headless-агент на Rust**: цикл «модель → вызов тула → результат → продолжение» поверх провайдера **GigaChat** (OAuth + SSE-стрим по кускам), песочница инструментов на workspace, TUI с тремя зонами и headless-режим — **ровно одна JSON-строка в stdout** и коды возврата **0 / 1 / 3**.
>
> Один крейт, без workspace. Бинарник — `fai`.

---

## ✨ Возможности

- 🔑 **R1** — OAuth-обмен `client_id:client_secret` на `access_token` GigaChat (кэш в памяти, досрочное обновление) + SSE-стрим `chat/completions` текстом по кускам (`src/provider.rs`)
- 🔄 **R2** — агентский цикл «модель → вызов тула → результат → продолжение», пока модель не вернёт финальный текст (`src/agent.rs`)
- 🧱 **R3** — битый JSON в аргументах тула не валит цикл: ретрай с текстом ошибки, максимум **3**, не паника (`MAX_ARGUMENT_RETRIES`)
- 📁 **R4** — песочница: путь вне workspace (абсолют, `..`, другой диск) или симлинк наружу → **отказ** (`src/tools.rs`)
- 🛑 **R5** — лимит **40 шагов** → чистый выход `MaxSteps`, не зависание (`MAX_AGENT_STEPS`)
- 🛠️ **R6** — инструменты **read / write / list / bash**, всё на tokio (без блокирующего IO), отмена через `CancellationToken`
- 🖥️ **R7** — TUI: три зоны (лог / ввод / статус), только **Rounded**-рамки, цвета только из `src/theme.rs`, Ctrl-C восстанавливает терминал (`src/tui.rs`)
- 🧪 **R8** — headless: одна JSON-строка в stdout (`{"result":"..."}` / `{"error":"..."}`), коды **0** успех / **1** ошибка / **3** отмена (`src/headless.rs`, `src/main.rs`)

Принципы (`AGENTS.md`): никаких `unwrap`/`expect` вне тестов, никакого блокирующего IO в async (только `tokio::fs` / `tokio::process` / `tokio::io`), цвета — только в `src/theme.rs`, отмена — `CancellationToken`. Не понял требование — остановился и спросил.

## 🚀 Быстрый старт

```sh
cargo build   # target/debug/fai
cargo test    # 51 тест: 44 unit + 7 приёмочных на бинарнике
```

### Headless (R8)

```sh
# промпт аргументом
fai --prompt "скажи привет" --workspace .

# промпт позиционно
fai "скажи привет"

# промпт из stdin
echo "скажи привет" | fai

# справка / версия — код 0, это не прогон
fai --help
fai --version
```

stdout headless-прогона — **ровно одна** JSON-строка:

```json
{"result":"..."}   // успех   -> код 0
{"error":"..."}    // ошибка  -> код 1
{"error":"cancelled"} // отмена -> код 3
```

### Переменные окружения

| Переменная | Назначение |
|---|---|
| `FAI_CLIENT_ID` | OAuth `client_id` GigaChat (R1) |
| `FAI_CLIENT_SECRET` | OAuth `client_secret` GigaChat (R1) |

Без них провайдер честно падает `{"error":"oauth: ..."}` кодом 1 — не паника и не зависание (таймаут reqwest рвёт зависший сетевой шаг, лимит R5 рвёт зацикленную модель).

## 🗺️ Карта SPEC → код

| # | Требование | Где |
|---|---|---|
| R1 | OAuth-токен GigaChat + SSE-стрим по кускам | [`src/provider.rs`](src/provider.rs) |
| R2 | Цикл вызов тула → результат → продолжение | [`src/agent.rs`](src/agent.rs) |
| R3 | Битый JSON в аргументах → ретрай ×3, не паника | [`src/agent.rs`](src/agent.rs) |
| R4 | Путь/симлинк вне workspace → отказ | [`src/tools.rs`](src/tools.rs) |
| R5 | Лимит 40 шагов → чистый выход | [`src/agent.rs`](src/agent.rs) |
| R6 | read, write, list, bash | [`src/tools.rs`](src/tools.rs) |
| R7 | TUI: 3 зоны, Rounded, цвета theme, Ctrl-C | [`src/tui.rs`](src/tui.rs) + [`src/theme.rs`](src/theme.rs) |
| R8 | Headless: JSON в stdout, коды 0/1/3 | [`src/headless.rs`](src/headless.rs), [`src/main.rs`](src/main.rs) |

## 🧪 Тесты

Приёмочные тесты живут рядом с кодом (`#[cfg(test)]` в `src/*`, bin-тесты в [`src/main.rs`](src/main.rs)) — по одному на каждое R1–R8:

- 🧪 mock-провайдер и SSE-фикстуры: нормальный ответ, **битый JSON**, **обрыв стрима**, отмена токена до сети
- 📁 песочница R4: `..`-выход, абсолютные пути, **симлинки наружу**, отказ без паники
- 🔁 R3: битые аргументы → текст ошибки в результат, ретрай ≤ 3, не паника
- 🧮 R5: зацикленная модель → выход по лимиту шагов кодом 1, не зависание (тест с таймаутом)
- 🖥️ R7: три зоны, Rounded-глифы, цвета из theme, Ctrl-C восстанавливает терминал
- 🧾 R8: `cargo test` сам собирает актуальный `target/debug/fai` и гоняет его **без сети и секретов**: пустой client_id → код 1 c одной JSON-строкой, битый флаг → код 1, `--help`/`--version` → код 0

## 📁 Структура

```
src/
  main.rs      headless-точка входа (R8): CLI → одна JSON-строка в stdout → exit 0/1/3
  lib.rs       публичные типы крейта (re-export модулей)
  agent.rs     цикл R2/R3/R5: Model/Tool трейт, MAX_AGENT_STEPS=40, ретраи=3
  provider.rs  GigaChat (R1): OAuth-обмен + SSE-стрим chat/completions
  tools.rs     read/write/list/bash (R6), песочница workspace (R4), отказ симлинкам
  tui.rs       TUI (R7): 3 зоны, Rounded-рамки, Ctrl-C восстанавливает терминал
  theme.rs     🎨 палитра FAI (ФИИ МГУ): светлая по умолчанию + тёмная — только здесь цвета
  session.rs   состояние диалога и отмена через CancellationToken
```

## 📦 Публикация

После `git push` на GitHub динамические плашки загорятся сами:

- **CI** — [`.github/workflows/ci.yml`](.github/workflows/ci.yml): `cargo fmt --check` + `cargo build --all-targets` + `cargo test` на Ubuntu и Windows. Бейдж CI в шапке указывает на `OWNER/REPO` — замени на свой путь (или оставь статический бейдж «cargo test», он уже показывает 51 passed).
- **crates.io / docs.rs** — загорятся после `cargo publish` (бейджи уже канонические).

## 📄 Лицензия

MIT — см. [LICENSE](LICENSE).
