# 🤖 faicode (русская версия)

🇬🇧 English version: [README.md](README.md).

<p>
  <!-- состояние -->
  <img src="https://img.shields.io/badge/checks-cargo%20test-brightgreen" alt="checks: cargo test">
  <img src="https://img.shields.io/badge/status-active-brightgreen" alt="status: active">
  <!-- публикация (загорятся после push/publish) -->
  <a href="https://crates.io/crates/faicode"><img src="https://img.shields.io/crates/v/faicode" alt="crates.io version"></a>
  <a href="https://docs.rs/faicode"><img src="https://img.shields.io/docsrs/faicode" alt="docs.rs"></a>
  <!-- стек и контракт -->
  <img src="https://img.shields.io/badge/rust-2021-orange?logo=rust" alt="Rust 2021">
  <img src="https://img.shields.io/badge/license-MIT-blue" alt="license MIT">
  <img src="https://img.shields.io/badge/tests-149%20passed-brightgreen" alt="tests: 149 passed">
  <img src="https://img.shields.io/badge/stdout-JSON%200%2F1%2F3-blueviolet" alt="stdout: one JSON line, exit 0/1/3">
  <img src="https://img.shields.io/badge/async-tokio-blue" alt="async: tokio">
  <img src="https://img.shields.io/badge/platform-windows%20%7C%20linux%20%7C%20macos-informational" alt="platform: windows | linux | macos">
</p>

> **TUI-агент на Rust**: три зоны (лог / ввод / статус) с Rounded-рамками и
> шестью палитрами в стиле ФИИ МГУ (светлая FAI, лавандовая, тёплая paper,
> тёмная FAI, midnight, Nord) — Ctrl-T переключает их на ходу. Фон каждой зоны
> залит `theme.bg` — текст читаем на светлой и тёмной палитре, набираемый
> промпт виден сразу в зоне «ввод». Ввод
> уходит в живой агентский цикл «модель → вызов тула → результат → продолжение»
> поверх **GigaChat** (OAuth + настоящий SSE-стрим, включая сборку потокового
> `function_call`) **или любого OpenAI-совместимого chat/completions API**
> (OpenAI, OpenRouter, Ollama, LM Studio, vLLM, llama.cpp — Bearer-ключ,
> `tools`/`tool_calls`), инструменты read/write/list/bash заперты в песочнице
> workspace, история диалога переживает запросы (ограничена, только целые
> ходы), Ctrl-C отменяет запрос и восстанавливает терминал. Reasoning каждого
> шага сворачивается в `◇ Thinking` (Ctrl-R раскрывает все блоки), вызовы тулов
> идут строками `⚙`, результаты — одной компактной строкой `↳`, а ответы
> рендерят подмножество Markdown. UI остаётся
> отзывчивым, пока модель думает (`tokio::select!` по клавишам, завершению
> агента и тику спиннера). Скорость — async Rust (tokio): ни одного
> блокирующего IO в async-путях.
>
> Headless-режим (`--headless`) остался: одна JSON-строка в stdout и коды
> возврата 0 / 1 / 3. Один крейт, без workspace. Бинарник — `faicode`.

---

## ✨ Возможности

| # | Требование | Реализация |
|---|---|---|
| R1 | OAuth-токен GigaChat и SSE-стрим текста по кускам; плюс любой OpenAI-совместимый chat/completions | [`src/provider.rs`](src/provider.rs) (`ensure_token`, `stream_text`, `Model::step` с function calling), [`src/openai.rs`](src/openai.rs) (`OpenAiProvider`) |
| R2 | Цикл «вызов тула → результат → продолжение» | [`src/agent.rs`](src/agent.rs) (`Agent::run_conversation`), вживую в TUI [`src/app.rs`](src/app.rs) с историей диалога [`src/session.rs`](src/session.rs) |
| R3 | Битый JSON в аргументах тула → ретрай с текстом ошибки, максимум 3, не паника | [`src/agent.rs`](src/agent.rs) (`MAX_ARGUMENT_RETRIES`) |
| R4 | Путь вне workspace или симлинк наружу → отказ | [`src/tools.rs`](src/tools.rs) (`check_path`, `resolve_within`, async `resolve_within_async`) |
| R5 | Лимит 40 шагов → чистый выход, не зависание | [`src/agent.rs`](src/agent.rs) (`MAX_AGENT_STEPS`) |
| R6 | Инструменты read, write, list, bash | [`src/tools.rs`](src/tools.rs) |
| R7 | TUI: три зоны, Rounded-рамки, цвета из theme, Ctrl-C восстанавливает терминал | [`src/tui.rs`](src/tui.rs) + [`src/theme.rs`](src/theme.rs) |
| R8 | Headless-режим, JSON в stdout, коды 0 / 1 / 3 | [`src/headless.rs`](src/headless.rs), [`src/main.rs`](src/main.rs) |

Принципы (`AGENTS.md`): никаких `unwrap`/`expect` вне тестов, никакого
блокирующего IO в async (только `tokio::fs` / `tokio::process` / `tokio::io`),
цвета — только в `src/theme.rs`, отмена — `CancellationToken`. Не понял
требование — остановился и спросил, не гадаю.

Профили: секции `[profile.NAME]` в конфиге задают провайдера, модель и ключи
по имени — `--profile NAME`, `FAI_PROFILE` или `profile = NAME`; список —
`--list-profiles`. Сессии TUI автосохраняются по workspace и переживают
перезапуск (`--new` — начать заново).

Фон зон и текста заливается
`theme.bg` в [`src/tui.rs`](src/tui.rs) (`draw`), чтобы никакая клетка не
оставалась «терминально-чёрной» (тёмный текст на чёрном фоне нечитаем).

## 🚀 Быстрый старт

```sh
cargo build              # debug: target/debug/faicode
cargo build --release    # оптимизированный: target/release/faicode
cargo test               # 149 тестов: unit + приёмочные на бинарнике
```

Как ещё можно собрать — см. [Сборка](#сборка).

### TUI (режим по умолчанию)

```sh
faicode                       # запуск TUI, ввод промпта в нижней зоне
faicode "привет"              # позиционный аргумент — автоотправка при старте
faicode --prompt "привет"     # то же через флаг
faicode --theme midnight      # тёмная палитра; Ctrl-T листает все шесть
FAI_CLIENT_ID=... FAI_CLIENT_SECRET=... faicode   # GigaChat настроен из env
faicode --provider openai --api-endpoint https://api.openai.com/v1 \
        --api-key "$OPENAI_API_KEY" --model gpt-4o-mini
faicode --provider openai --api-endpoint http://localhost:11434/v1 --model llama3.1
faicode --profile work        # провайдер/модель из [profile.work]
faicode --list-profiles       # доступные имена профилей
faicode --new                 # не загружать сохранённую сессию
```

Зоны (R7): **лог** (всё доступное место сверху; при старте — многострочный
ASCII-баннер FAICODE; длинные строки переносятся, вид автопрокручивается к
последнему сообщению, пока вы не прокрутите вверх), **статус** (строка над
вводом; активный профиль, если выбран, провайдер, модель, workspace, спиннер и
секунды запроса, пока он идёт; при прокрутке — `↑ N lines · Esc to follow`),
**ввод** (последняя строка —
набираемый текст виден сразу, акцентный цвет на фоне темы). Первая строка
ответа модели получает `◯ `, запроса — `▸ `, ошибки — `✖ `; продолжения
строк идут с отступом в два пробела без глифа, пустые строки остаются
пустыми, а реплики диалога разделяются пустой строкой. Reasoning шага
пишется свёрнутым блоком `◇ Thinking (N lines) ▸`; Ctrl-R раскрывает все
блоки сразу (с отступом, без `◇` на каждой строке, Markdown рендерится) и
прокручивает к самому новому, повторный Ctrl-R сворачивает все и возвращает
follow. Вызовы тулов — `⚙ имя аргументы` (до 80 символов), результаты —
одна строка `↳ первая строка` (до 120 символов, при нескольких строках
`… N more lines`), ошибки тулов — `✖`. Ctrl-сочетания работают и на русской
раскладке (`Ctrl-к` = Ctrl-R и т.д.), Ctrl с непривязанной клавишей не
вводит текст. Reasoning, преамбулы и прогресс
тулов display-only: сохраняются в логе сессии, но не возвращаются в контекст
модели (см. ADR 0003). Headless-вывод не изменился. Диалог многоходовый:
предыдущие вопросы и ответы уходят со следующим запросом (история ограничена
и всегда начинается с сообщения `user`).

Клавиши:

| Клавиша | Действие |
|---|---|
| печатные символы | ввод в позицию курсора (лимит 512 символов) |
| Left / Right / Home / End | перемещение курсора ввода |
| Backspace / Delete | удалить символ перед курсором / под курсором |
| Ctrl-P / Ctrl-N | предыдущий / следующий отправленный промпт (как в readline) |
| Up / Down | прокрутить лог на одну визуальную строку (follow отключается) |
| PgUp / PgDn | прокрутить лог на страницу |
| Enter | отправить запрос в агентский цикл (R2/R3/R5 на R1 с R6 и песочницей R4); лог возвращается в follow |
| Esc | вернуть лог в follow, если прокручен; иначе выход (восстанавливает терминал) |
| Ctrl-C | отмена текущего запроса (терминал остаётся); в простое — выход с восстановлением терминала (R7) |
| Ctrl-T | переключить тему по кругу (шесть палитр; hex-значения только из `src/theme.rs`) |
| Ctrl-R | раскрыть или свернуть все блоки `◇ Thinking` (при раскрытии вид прокручивается к самому новому; при сворачивании — follow) |
| Ctrl-L | очистить лог (баннер возвращается) |
| Ctrl-U | очистить ввод |

Ответы и преамбулы рендерят подмножество Markdown: `**жирный**`,
`*курсив*`/`_курсив_`, `` `код` ``, `~~зачёркнутый~~`, заголовки `#`, списки,
цитаты `>` и блоки кода в ```; цвета берутся только из ролей темы.
### 💾 Сессии

Один диалог на workspace сохраняется автоматически в
`$HOME/.fai/sessions/<fnv1a-hex>.json` (`%USERPROFILE%\.fai\sessions\` на
Windows): контекст модели (64 сообщения), типизированный лог TUI (10 000
записей; reasoning-блоки восстанавливаются свёрнутыми, старые строковые логи
по-прежнему загружаются) и до 100 промптов на профиль для Ctrl-P/Ctrl-N. Файл пишется после каждого
завершённого хода и ещё раз при чистом выходе, атомарно (временный файл +
rename); неудачное сохранение добавляет в лог одну строку `✖`. Ключ — только
канонический путь workspace, поэтому один диалог продолжается при смене
профиля или модели.

Запуск в том же каталоге восстанавливает диалог: в логе появляется
`── restored from previous session ──`, в статусе — `restored · N messages`.
Если активный профиль отличается от сохранённого, лог пишет
`session: N messages · saved with profile "X" · active "Y"` и
`── profile: Y ──`; при том же профиле смена модели даёт
`note: session saved with model X · now Y`. Ничего не блокируется — решать,
продолжать старый контекст или очистить, вам.

`--new` пропускает загрузку и перезаписывает сохранённую сессию после первого
завершённого хода. Headless-прогоны сессии не читают и не пишут. Нет домашнего
каталога, файл битый или неизвестная версия формата — просто чистая сессия.

### Headless (`--headless`, R8)

```sh
faicode --headless --prompt "скажи привет" --workspace .
echo "скажи привет" | faicode --headless
faicode --headless "скажи привет"
faicode --headless --help        # код 0, текст в stdout
faicode --headless --version
```

stdout headless-прогона — ровно одна JSON-строка:

```json
{"result":"..."}   # успех   -> код 0
{"error":"..."}    # ошибка  -> код 1
{"error":"cancelled"} # отмена -> код 3
```

## 🔨 Сборка

Debug — не единственный вариант: это обычный однострочный (single-crate) пакет
Rust, работают все стандартные сборки cargo:

| Что | Команда | Результат |
|---|---|---|
| debug-сборка | `cargo build` | `target/debug/faicode` (по умолчанию) |
| release-сборка | `cargo build --release` | `target/release/faicode` — оптимизированный, для выкладывания |
| все таргеты | `cargo build --all-targets` | бинарник + lib + артефакты тестов одним проходом |
| запуск без установки | `cargo run` / `cargo run --release` | запускает debug/release сборку прямо из workspace |
| запуск с флагами | `cargo run -- --headless --prompt hi` | всё после `--` уходит в CLI `faicode` |
| установка локально | `cargo install --path .` | кладёт `faicode` в `~/.cargo/bin` (добавить в PATH) |
| установка из реестра | `cargo install faicode` | заработает после `cargo publish` на crates.io |
| тесты | `cargo test` | 149 тестов (unit + приёмочные на бинарнике) |
| проверка форматирования | `cargo fmt --check` | проверка стиля кода |

Кросс-компиляция — как для любого Rust-бинарника: добавить таргет и собрать:

```sh
rustup target add x86_64-unknown-linux-gnu      # Linux (пример)
rustup target add x86_64-pc-windows-msvc        # Windows (пример)
rustup target add aarch64-apple-darwin          # macOS (пример)
cargo build --release --target x86_64-unknown-linux-gnu
cargo build --release --target x86_64-pc-windows-msvc
cargo build --release --target aarch64-apple-darwin
```

`theme.rs` — единственное место с hex-значениями цветов (шесть палитр, светлая
FAI по умолчанию); зоны TUI заливают `theme.bg`, так что контраст не зависит от
фона терминала.

### 🎨 Темы

Все цвета живут в [`src/theme.rs`](src/theme.rs), остальной код работает только
с семантическими ролями. Ctrl-T переключает темы по кругу, а зона статуса
показывает активную палитру.

| Тема | Тон | Основа |
|---|---|---|
| `fai` (по умолчанию) | светлая | палитра интерфейса ФИИ МГУ с [ai.msu.ru](https://ai.msu.ru) |
| `violet` | светлая | лавандовые и небесные токены сайта с фиолетовым акцентом |
| `paper` | светлая | тёплый бумажный фон с синим FAI |
| `fai-dark` | тёмная | глубокий синий ФИИ МГУ |
| `midnight` | тёмная | почти чёрный вариант фиолетового градиента сайта |
| `nord` | тёмная | нейтральная палитра [Nord](https://www.nordtheme.com) |

Выбор: `--theme NAME`, `FAI_THEME=NAME` или `theme = NAME` в конфиге. Алиасы
`light`, `dark`, `lavender` соответствуют `fai`, `fai-dark`, `violet`.
Неизвестное значение в файле или env игнорируется; неизвестный `--theme` —
ошибка CLI.

## ⚙️ Настройки провайдера (и не только): за что отвечает каждая переменная

Приоритет: **CLI-флаги > env (`FAI_*`) > конфиг-файл > дефолты.** С профилями
уровень файла раскладывается на **глобальный top-level → глобальный профиль →
проектный top-level → проектный профиль** (см. [Профили](#-профили)).

| Переменная окружения | Флаг CLI | Ключ файла | За что отвечает | По умолчанию |
|---|---|---|---|---|
| `FAI_PROVIDER` | `--provider NAME` | `provider` | Провайдер (R1): `gigachat` или `openai` — любой OpenAI-совместимый chat/completions. Алиасы: `sber`, `openai-compatible`, `compatible`. Неизвестное значение в файле/env игнорируется, неизвестный `--provider` — ошибка CLI | `gigachat` |
| `FAI_API_KEY` | `--api-key KEY` | `api_key` | Bearer-ключ для `openai`-провайдера. Пустой — заголовок `Authorization` не отправляется (локальные серверы без ключа) | — |
| `FAI_CLIENT_ID` | `--client-id ID` | `client_id` | OAuth `client_id` GigaChat: идентификатор приложения, которым подписывается обмен токена (R1). Без него провайдер честно падает `{"error":"oauth: ..."}` кодом 1 | — |
| `FAI_CLIENT_SECRET` | `--client-secret SECRET` | `client_secret` | OAuth `client_secret` GigaChat: секрет приложения в паре с client_id для Basic-auth при обмене токена (R1) | — |
| `FAI_AUTH_ENDPOINT` | `--auth-endpoint URL` | `auth_endpoint` | URL OAuth-эндпоинта GigaChat, куда уходит POST со scope для получения `access_token` (R1; для `openai` не используется) | `https://ngw.devices.sberbank.ru:9443/api/v2/oauth` |
| `FAI_API_ENDPOINT` | `--api-endpoint URL` | `api_endpoint` | Базовый URL (`https://host/v1`) или полный `chat/completions`-эндпоинт: для `gigachat` — SSE-стрим текста, для `openai` — суффикс `/chat/completions` добавляется сам (R1) | `gigachat`: `https://gigachat.devices.sberbank.ru/api/v1/chat/completions`; `openai`: `https://api.openai.com/v1/chat/completions` |
| `FAI_MODEL` | `--model NAME` | `model` | Имя модели в теле запроса `chat/completions` (R1) | `gigachat`: `GigaChat-Pro`; `openai`: `gpt-4o-mini` |
| `FAI_TEMPERATURE` | `--temperature N` | `temperature` | `temperature` в теле запроса (R1): 0.0–2.0, креативность генерации | `0.7` |
| `FAI_TIMEOUT_SECS` | `--timeout SECS` | `timeout_secs` | Таймаут одного сетевого запроса reqwest (R1/R8): рвёт зависшее соединение чистым `Err`, не зависание | `120` |
| `FAI_LEEWAY_SECS` | `--leeway SECS` | `leeway_secs` | Запас до истечения токена (сек), при котором `ensure_token` обновляет токен заранее (R1) | `120` |
| `FAI_WORKSPACE` | `--workspace PATH` | `workspace` | Корень песочницы инструментов (R4): read/write/list/bash работают только внутри; путь вне или симлинк наружу → отказ | текущий каталог |
| `FAI_THEME` | `--theme NAME` | `theme` | Тема TUI (R7): `fai`, `violet`, `paper`, `fai-dark`, `midnight`, `nord` (алиасы `light`, `dark`, `lavender`). Hex-значения палитр — только в `src/theme.rs` | `fai` |
| `FAI_PROFILE` | `--profile NAME` | `profile` | Активная секция `[profile.NAME]` (CLI > env > файл) | — |
| `FAI_CONFIG` | `--config PATH` | — | Явный путь к конфиг-файлу настроек (обходит поиск `./fai.conf` и `~/.fai/config`) | — |
| — | `--list-profiles` | — | Вывести имена профилей по одному в строке, код 0 | — |

Файлы: сначала глобальный `$HOME/.fai/config` (`%USERPROFILE%\.fai\config` на
Windows), затем проектный `./fai.conf`; ключи сливаются по одному, проектный
побеждает. `--config PATH` или `$FAI_CONFIG` — **только этот файл**. Строки
`ключ = значение`, комментарии `#`/`;`, значения можно в кавычках; неизвестные
ключи и битые числа молча игнорируются (валидные применяются).

```ini
# GigaChat (по умолчанию)
provider = gigachat
client_id = "..."
client_secret = "..."
model = GigaChat-Pro

# или любой OpenAI-совместимый сервер
# provider = openai
# api_endpoint = https://api.openai.com/v1
# api_key = "..."
# model = gpt-4o-mini

temperature = 0.7
timeout_secs = 120
workspace = .
theme = midnight
```

В конфиге может лежать API-ключ: держите его вне системы контроля версий
(`~/.fai/config` или неотслеживаемый `fai.conf`) либо передавайте через
`FAI_API_KEY` / `--api-key`.

Без `client_id`/`client_secret` GigaChat честно падает
`{"error":"oauth: ..."}` кодом 1 — не паника и не зависание (таймаут reqwest
рвёт зависший сетевой шаг, лимит R5 рвёт зацикленную модель).

### 🎭 Профили

Держите глобальный конфиг с ключами и именованными пресетами в
`~/.fai/config`, а в командной строке указывайте только имя:

```ini
# ~/.fai/config — top-level значения действуют для всех профилей
timeout_secs = 120

[profile.work]
provider = openai
api_endpoint = https://api.openai.com/v1
api_key = "..."
model = gpt-4o-mini

[profile.local]
provider = openai
api_endpoint = http://localhost:11434/v1
model = llama3.1

[profile.sber]
client_id = "..."
client_secret = "..."
model = GigaChat-Pro
```

```sh
faicode --profile local
FAI_PROFILE=work faicode
faicode --list-profiles
```

Выбор: `--profile NAME` > `FAI_PROFILE` > top-level `profile = NAME` в файле
(проектный файл бьёт глобальный). Имя обрезается по пробелам, регистр значим
(`work` ≠ `Work`), допустимы буквы, цифры, `_`, `-`, `.`. Недопустимое имя
секции в файле игнорируется; недопустимый `--profile` или `FAI_PROFILE` —
JSON-строка ошибки и код 1.

Ключи профиля: `provider`, `api_endpoint`, `auth_endpoint`, `api_key`,
`client_id`, `client_secret`, `model`, `temperature`, `timeout_secs`,
`leeway_secs`. `workspace` и `theme` — глобальные и внутри профиля
игнорируются. Приоритет по ключу: дефолты → глобальный top-level → глобальный
профиль → проектный top-level → проектный профиль → env → CLI. Статус
показывает активный профиль (`ready · work · openai · …`); сохранённая сессия
привязана к workspace, а не к профилю (см. [Сессии](#-сессии)).

### 🧩 Провайдеры

`--provider gigachat` (по умолчанию) говорит на диалекте GigaChat OAuth +
`function_call`. `--provider openai` говорит на диалекте OpenAI
chat/completions (`tools`/`tool_calls`, `role: tool`) и работает с любым
сервером, который его реализует:

```sh
# OpenAI
faicode --provider openai --api-endpoint https://api.openai.com/v1 \
        --api-key "$OPENAI_API_KEY" --model gpt-4o-mini

# OpenRouter
faicode --provider openai --api-endpoint https://openrouter.ai/api/v1 \
        --api-key "$OPENROUTER_API_KEY" --model openai/gpt-4o-mini

# Ollama / LM Studio / llama.cpp / vLLM локально (ключ не нужен)
faicode --provider openai --api-endpoint http://localhost:11434/v1 --model llama3.1
```

`--api-endpoint` принимает и базовый URL (`…/v1` — суффикс
`/chat/completions` добавляется автоматически), и полный эндпоинт. Если сервер
поддерживает стрим, ответ читается по SSE; если он вернул обычный JSON —
ответ разбирается и так. Неизвестный `--provider` — ошибка CLI; неизвестное
значение в файле или env игнорируется.

## 🗺️ Карта кода

```
src/
  main.rs    CLI: TUI по умолчанию / --headless; коды 0/1/3; справка и версия; --bin faicode
  lib.rs     публичные типы крейта (re-export модулей)
  app.rs     TUI-цикл (R7 + живой агент): select! по клавишам/агенту/спиннеру,
             редактирование ввода, история промптов, прокрутка лога, автосохранение
             сессии, Ctrl-C/T/R/L/U, баннер, защита от устаревших результатов
  agent.rs   цикл R2/R3/R5: Model/Tool трейт, многоходовая история, отмена,
             MAX_AGENT_STEPS=40, ретраи=3
  provider.rs GigaChat (R1): OAuth-обмен + настоящий SSE-стрим (Bearer),
             сборка потокового function_call -> StepResponse::ToolCalls,
             выбор провайдера (build_model)
  openai.rs  OpenAI-совместимый провайдер: Bearer-ключ, стрим tool_calls,
             fallback на обычный JSON, маппинг сообщений chat/completions
  tools.rs   read/write/list/bash (R6), песочница workspace (R4), async-резолв
             путей, отказ симлинкам, отмена шелла, лимит вывода 64 КиБ
  tui.rs     TUI-примитивы (R7): 3 зоны, Rounded-рамки, theme.bg, перенос,
             автопрокрутка, курсор, Ctrl-C
  theme.rs   🎨 шесть палитр (FAI светлая/тёмная, violet, paper, midnight,
             Nord) — только здесь есть цвета
  config.rs  настройки: CLI/env/файл/дефолты (R1/R8), слои [profile.NAME]
             и приоритет, глобальный+проектный конфиг, валидация
  session.rs ограниченная многоходовая история, хелпер отмены и сохранённая
             сессия workspace ($HOME/.fai/sessions, атомарная запись)
```

## 🧪 Тесты

Приёмочные тесты живут рядом с кодом (`#[cfg(test)]` в `src/*`, bin-тесты в
[`src/main.rs`](src/main.rs)) — по одному на каждое R1–R8:

- 🧪 mock-провайдер и SSE-фикстуры: Bearer-авторизация, нормальный ответ, битый JSON, обрыв стрима, отмена токена до/во время сети, кэш `expires_at` в миллисекундах, сборка function_call
- 🌐 OpenAI-провайдер: склейка базового URL и полного пути, тело запроса с `tools`, стрим нескольких `tool_calls` по `index`, legacy `function_call`, обычный JSON без стрима, 401 при неверном Bearer, отмена токена, mock-HTTP без сети
- 📁 песочница R4: `..`-выход, абсолютные пути, симлинки наружу, отказ без паники (в т.ч. через async-резолвер)
- 🔁 R3: битые аргументы → текст ошибки в результат, ретрай ≤ 3, не паника
- 🧮 R5/R2: зацикленная модель → выход по лимиту шагов кодом 1; отмена прерывает шаг модели, игнорирующий токен; многоходовая история дописывается корректно
- 🧰 R6: round-trip write/list, JSON-экранирование имён, отмена шелла реально убивает процесс, маркер лимита вывода
- 🖥️ R7: три зоны, Rounded-глифы, цвета из theme, заливка фона, автопрокрутка, клампинг курсора, Ctrl-C восстанавливает терминал, Ctrl-T обходит все шесть тем по кругу
- 🧾 R8: `cargo test` сам собирает актуальный `target/debug/faicode` и гоняет его без сети/секретов: пустой client_id → код 1 c одной JSON-строкой, битый флаг → код 1, `--help`/`--version` → код 0; headless с пустым промптом → код 1
- ⚙️ config: дефолты, разбор файла (комментарии, кавычки, битые числа игнорируются), CLI бьёт env/файл, `FAI_CONFIG`, NaN temperature / нулевой timeout отвергаются, workspace пуст до `load`, имена тем и алиасы нормализуются, неизвестная тема игнорируется, алиасы провайдера и дефолты OpenAI не затирают явные endpoint/model
- 🎭 профили: `[profile.NAME]` сливаются по ключам (проект бьёт глобальный, проектный top-level бьёт глобальный профиль), `workspace`/`theme` в профиле игнорируются, недопустимые имена секций и значений `profile` отбрасываются, `--profile`/`FAI_PROFILE` валидируются, `--list-profiles` читает явный `--config`; в TUI статус показывает активный профиль
- 🧠 session: ограничение истории сохраняет целые ходы; snapshot/restore лога и промптов; round-trip через диск, битый файл и чужая версия — `None`; уведомления о смене профиля/модели; TUI игнорирует устаревшие результаты отменённых прогонов

## 📦 Публикация

CI-воркфлоу пока нет — те же проверки запускаются локально перед push:

```sh
cargo fmt --check
cargo build --all-targets
cargo test
```

CI и релизный воркфлоу появятся вместе с релизным конвейером. До этого плашки
в шапке статические, поэтому README не бывает битым. **crates.io / docs.rs**
загорятся после `cargo publish` (бейджи уже канонические).

## 📄 Лицензия

MIT — см. [LICENSE](LICENSE).
