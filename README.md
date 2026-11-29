# fai

Headless-агент на Rust: агентский цикл «модель → вызов тула → результат →
продолжение» поверх провайдера GigaChat (OAuth + SSE-стрим), песочница
инструментов на workspace, TUI с тремя зонами и headless-режим с одной
JSON-строкой в stdout.

Один крейт, без workspace. Бинарник — `fai`.

## Возможности (SPEC R1–R8)

| # | Требование | Реализация |
|---|---|---|
| R1 | OAuth-токен GigaChat и SSE-стрим текста по кускам | `src/provider.rs` (`GigaChatProvider`: `ensure_token`, `stream_text`) |
| R2 | Цикл «вызов тула → результат → продолжение» | `src/agent.rs` (`Agent::run`) |
| R3 | Битый JSON в аргументах тула → ретрай с текстом ошибки, максимум 3, не паника | `agent.rs` (`MAX_ARGUMENT_RETRIES`) |
| R4 | Путь вне workspace или симлинк наружу → отказ | `src/tools.rs` (`check_path`, `resolve_within`) |
| R5 | Лимит 40 шагов → чистый выход, не зависание | `agent.rs` (`MAX_AGENT_STEPS`) |
| R6 | Инструменты read, write, list, bash | `src/tools.rs` (`ReadTool`, `WriteTool`, `ListTool`, `BashTool`) |
| R7 | TUI: три зоны (лог / ввод / статус), Rounded-рамки, цвета из theme, Ctrl-C восстанавливает терминал | `src/tui.rs` + `src/theme.rs` |
| R8 | Headless-режим, JSON в stdout, коды возврата 0 / 1 / 3 | `src/headless.rs` + `src/main.rs` |

Принципы (AGENTS.md): никаких `unwrap`/`expect` вне тестов, никакого
блокирующего IO в async (только tokio::fs / tokio::process / tokio::io),
цвета — только в `src/theme.rs`, отмена — через `CancellationToken`.

## Сборка

```sh
cargo build        # target/debug/fai
cargo test         # 51 тест, зелёный
```

## Запуск (headless, R8)

```sh
# промпт аргументом
fai --prompt "скажи привет" --workspace .

# промпт позиционно
fai "скажи привет"

# промпт из stdin
echo "скажи привет" | fai

# справка и версия (код 0, не прогон)
fai --help
fai --version
```

stdout headless-прогона — ровно одна JSON-строка:

```json
{"result":"..."}   # успех, код 0
{"error":"..."}    # ошибка, код 1 / отмена, код 3
```

## Переменные окружения

| Переменная | Назначение |
|---|---|
| `FAI_CLIENT_ID` | OAuth `client_id` GigaChat (R1) |
| `FAI_CLIENT_SECRET` | OAuth `client_secret` GigaChat (R1) |

Без них провайдер честно падает с `{"error":"oauth: ..."}` и кодом 1 — не
паника и не зависание (таймаут reqwest рвёт зависший сетевой шаг).

## Структура

```
src/
  main.rs      headless-точка входа (R8): CLI, одна JSON-строка в stdout, exit 0/1/3
  lib.rs       публичные типы крейта
  agent.rs     цикл R2/R3/R5 (Model/Tool трейт, MAX_AGENT_STEPS=40, ретраи=3)
  provider.rs  GigaChat: OAuth-обмен + SSE-стрим chat/completions (R1)
  tools.rs     read/write/list/bash, песочница workspace, отказ симлинкам наружу (R4/R6)
  tui.rs       TUI: три зоны, Rounded-рамки, Ctrl-C восстанавливает терминал (R7)
  theme.rs     палитра FAI (ФИИ МГУ): светлая по умолчанию, тёмная; только здесь цвета
  session.rs   состояние диалога и отмена через CancellationToken
```

## Тесты

Приёмочные тесты живут рядом с кодом (`#[cfg(test)]` в `src/*` и bin-тесты в
`src/main.rs`): по одному на каждое R1–R8 — mock-провайдер, SSE-фикстуры
(нормальный ответ, битый JSON, обрыв стрима), песочница (`..`, абсолютные
пути, симлинки наружу), лимит шагов, восстановление терминала по Ctrl-C,
одна JSON-строка и коды 0/1/3 в headless.

`cargo test` собирает актуальный `target/debug/fai` и гоняет бинарник без
сети/секретов: провайдер честно падает кодом 1, битый аргумент — код 1,
`--help`/`--version` — код 0.

## Лицензия

MIT — см. [LICENSE](LICENSE).
