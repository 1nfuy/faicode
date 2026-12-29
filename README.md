# faicode

**A coding agent in your terminal.** Rust TUI with three live zones, a real
agent loop on top of **GigaChat** (OAuth + SSE) or **any OpenAI-compatible
chat/completions API**, workspace-guarded tools, and a scriptable headless mode.

<p>
  <img src="https://img.shields.io/badge/tests-149%20passing-brightgreen" alt="tests: 149 passing">
  <img src="https://img.shields.io/badge/rust-edition%202021-orange?logo=rust" alt="Rust 2021">
  <img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-informational" alt="platforms: Windows, Linux, macOS">
  <img src="https://img.shields.io/badge/stdout-one%20JSON%20line-6f42c1" alt="stdout: one JSON line">
  <img src="https://img.shields.io/badge/async-tokio-0aa1dd" alt="async: tokio">
</p>

🇷🇺 Русская версия: [README.ru.md](README.ru.md).

```
┌─ log ────────────────────────────────────────┐
│ ▸ list the files in src                      │
│                                              │
│ ◯ Here are the files:                        │
│   src/main.rs — CLI entry point              │
│   src/agent.rs — tool loop                   │
│   src/tools.rs — sandboxed tools             │
├─ status ─────────────────────────────────────┤
│ ⠹ GigaChat-Pro · working · 2s                │
├─ input ──────────────────────────────────────┤
│ add a bash cancellation test                 │
└──────────────────────────────────────────────┘
```

Type a prompt in the bottom zone; watch the model call tools and answer in the
log zone while the status zone shows the spinner and elapsed time. The dialog
keeps its history between prompts. Ctrl-C cancels the request; the terminal is
always restored.

The same binary runs headless: one JSON line on stdout, exit codes `0` / `1` /
`3`, prompts from `--prompt`, a positional argument, or stdin.

## Contents

- [What you get](#what-you-get)
- [Requirements](#requirements)
- [Install](#install)
- [Quick start](#quick-start)
- [TUI mode](#tui-mode)
- [Headless mode](#headless-mode)
- [Configuration](#configuration)
- [How it works](#how-it-works)
- [Sandboxing and safety](#sandboxing-and-safety)
- [Spec coverage](#spec-coverage)
- [Code map](#code-map)
- [Development](#development)
- [CI and publishing](#ci-and-publishing)
- [License](#license)

## What you get

- **Live agent loop** — the model can call `read`, `write`, `list` and `bash`,
  see the results, and continue until the task is done (max 40 steps).
- **Two providers** — GigaChat (OAuth + its `function_call` streaming) and any
  OpenAI-compatible chat/completions server (OpenAI, OpenRouter, Ollama, LM
  Studio, vLLM, llama.cpp). Pick one with `--provider openai`.
- **Named profiles** — `[profile.NAME]` sections in the config give each
  provider/model/credential set a name; `--profile work` (or `FAI_PROFILE`)
  picks one, `--list-profiles` lists them.
- **Real streaming** — responses are consumed as SSE chunks, including
  incrementally assembled tool-call arguments; the provider reassembles each
  response (text or tool calls) before the agent loop and TUI consume it.
- **Live reasoning and tool progress** — each model step's reasoning appears
  as a collapsed `◇ Thinking` block (Ctrl-R toggles all of them), tool calls
  show as `⚙` lines, results as one compact `↳` line (errors `✖`), and
  answers/preambles render a Markdown subset (bold, italic, inline code,
  headings, lists, quotes, fenced code blocks).
- **Three-zone TUI** — log, status and input with Rounded borders; six palettes
  (FAI MSU light/dark, lavender, warm paper, midnight, Nord) live only in
  `src/theme.rs`, and Ctrl-T cycles them.
- **Grounded tools** — every path tool resolves inside the workspace and
  refuses `..` escapes and symlinks pointing out; shell output is capped at
  64 KiB.
- **Cancellation everywhere** — Ctrl-C cancels the running model request or
  tool (`CancellationToken`; a spawned bash child is killed, not orphaned).
- **Headless contract** — exactly one JSON line on stdout, diagnostics on
  stderr, exit codes `0` / `1` / `3`. Easy to pipe into `jq`, CI, or another
  agent.
- **Sessions that survive restarts** — one conversation per workspace is
  auto-saved to `$HOME/.fai/sessions/` and restored on the next launch, with
  the display log and prompt history; `--new` starts over.
- **Async all the way down** — tokio for HTTP, files, processes, stdin and
  signals; no blocking IO in async paths.
- **Offline test suite** — 149 tests, including acceptance tests that run the
  actual binary; no network or credentials required.

## Requirements

- A recent stable Rust toolchain (edition 2021). No system OpenSSL: TLS is
  `rustls`.
- One of: GigaChat credentials (`client_id` + `client_secret`), or an
  OpenAI-compatible endpoint (base URL or full `/chat/completions` URL) plus an
  API key if that server requires one.
- A terminal at least **12×10**; 80×24 or larger is comfortable.

## Install

```sh
# from this directory
cargo install --path .

# or just build and run in place
cargo build --release
./target/release/faicode --version
```

The binary is named `faicode`. On Windows the built file is
`target\release\faicode.exe`.

## Quick start

```sh
export FAI_CLIENT_ID="<your client id>"
export FAI_CLIENT_SECRET="<your client secret>"

faicode                                   # TUI
faicode "explain the agent loop"          # positional prompt, auto-submitted
faicode --headless "list the files in src"   # one JSON line, then exit
```

OpenAI-compatible provider (OpenAI, OpenRouter, Ollama, LM Studio, vLLM…):

```sh
faicode --provider openai --api-endpoint https://api.openai.com/v1 \
        --api-key "$OPENAI_API_KEY" --model gpt-4o-mini

# local server without a key
faicode --provider openai --api-endpoint http://localhost:11434/v1 --model llama3.1
```

Windows PowerShell:

```powershell
$env:FAI_CLIENT_ID = "<your client id>"
$env:FAI_CLIENT_SECRET = "<your client secret>"
faicode
```

Credentials can also live in a config file — see
[Configuration](#configuration). Without them the provider fails honestly with
`{"error":"..."}` and exit code `1` (no panic, no hang).

## TUI mode

TUI is the default. If both `--tui` and `--headless` are given, `--tui` wins.

```sh
faicode
faicode "review src/tools.rs"
faicode --prompt "write a test for resolve_within" --workspace ./project
faicode --model GigaChat --theme midnight
faicode --provider openai --api-endpoint http://localhost:1234/v1 --model local
faicode --profile work                      # provider/model from [profile.work]
faicode --list-profiles                     # available profile names
faicode --new                               # ignore the saved session
```

Zones:

| Zone | What it shows |
|---|---|
| **log** | ASCII banner on start, `▸` requests, collapsed `◇ Thinking` blocks, `⚙` tool calls, single-line `↳` tool results (errors `✖`), `◯` answers/preambles rendered as a Markdown subset (first line only carries the glyph; continuation and blank lines carry none), `✖` errors; blank lines separate conversational replies, long lines wrap with a two-space continuation indent, and the view follows the newest line until you scroll up |
| **status** | idle: `ready · profile · provider · model · workspace · Ctrl-T theme · Ctrl-R thinking · Ctrl-L clear · Esc exit` (the profile is omitted when none is selected); running: spinner, current activity (`request to model…` / `running <tool>…`) and elapsed seconds; scrolled: `↑ N lines · Esc to follow` (takes precedence) |
| **input** | the prompt you are typing (512 characters max), cursor placed where you type |

Keys:

| Key | Action |
|---|---|
| printable characters | insert at the cursor |
| Left / Right / Home / End | move the input cursor |
| Backspace / Delete | delete the character before / under the cursor |
| Ctrl-P / Ctrl-N | recall the previous / next submitted prompt (readline-style) |
| Up / Down | scroll the log one visual line (detaches follow) |
| PgUp / PgDn | scroll the log one page |
| Enter | send the prompt to the agent loop; returns the log to follow |
| Esc | return the log to follow when scrolled; otherwise quit when idle (ignored while a request is running) |
| Ctrl-C | cancel the running request; quit when idle — the terminal is restored in both cases |
| Ctrl-T | cycle through all six themes |
| Ctrl-R | expand or collapse all `◇ Thinking` blocks (expanding scrolls the newest into view; collapsing returns to follow) |
| Ctrl-L | clear the log (the banner comes back) |
| Ctrl-U | clear the input |

Ctrl shortcuts work on the Russian keyboard layout too (`Ctrl-к` = Ctrl-R, `Ctrl-е` = Ctrl-T, `Ctrl-д` = Ctrl-L, `Ctrl-с` = Ctrl-C, `Ctrl-г` = Ctrl-U, `Ctrl-з` = Ctrl-P, `Ctrl-т` = Ctrl-N), and Ctrl + any unbound key never inserts text into the input.

While a request runs, each step's reasoning is appended collapsed as
`◇ Thinking (N lines) ▸`; Ctrl-R expands all blocks at once (muted, indented
two spaces, Markdown rendered), scrolls the newest block into view, and a
second Ctrl-R collapses them and returns to follow. Tool calls show as
`⚙ name args` (newlines escaped, arguments previewed up to 80 characters);
results are one line `↳ first line` (truncated to 120 characters, with
`… N more lines` when there are more lines), failed results use `✖`. Answers
and preambles render a Markdown subset with a single `◯` on the first line;
continuation lines are indented two spaces without a glyph and blank lines stay
empty. One blank line separates conversational entries (`▸`, `◯`, `✖`).
Reasoning, preambles and tool progress are display-only: they are saved in the
session log but never replayed into the model's context (see ADR 0003).
Headless output is unchanged.

Each prompt and answer is appended to a bounded dialog history (64 messages,
whole turns only), so follow-up questions keep context without growing forever.

### Sessions

One conversation per workspace is saved automatically to
`$HOME/.fai/sessions/<fnv1a-hex>.json` (`%USERPROFILE%\.fai\sessions\` on
Windows): the model context (64 messages), the typed display log (10,000
entries; reasoning blocks restore collapsed and old string-only logs still
load), and up to 100 prompts per profile for Ctrl-P/Ctrl-N. The file is written after
every completed turn and once more on a clean exit, atomically (temp file +
rename); a failed save only adds one `✖` line to the log. The key is the
canonical workspace path only, so the same dialog continues across profiles and
models.

Starting in the same directory restores the conversation with a
`── restored from previous session ──` separator and `restored · N messages` in
the status line. If the active profile differs from the saved one, the log
shows `session: N messages · saved with profile "X" · active "Y"` followed by
`── profile: Y ──`; within the same profile a model change adds
`note: session saved with model X · now Y`. Nothing blocks — you decide whether
to continue the old context or clear it.

`--new` skips loading and overwrites the saved session at the next completed
turn. Headless runs never read or write sessions. No home directory, a corrupt
file, or an unknown format version simply starts a clean session.

## Headless mode

```sh
faicode --headless --prompt "say hi"
faicode --headless "say hi"                 # positional prompt
echo "say hi" | faicode --headless          # prompt from stdin
faicode --headless --help                   # text on stdout, exit 0
faicode --headless --version
```

A headless run writes **exactly one JSON line** to stdout:

```json
{"result":"..."}
{"error":"..."}
```

The informational flags `--help` and `--version` are the exception: they print
plain text to stdout and exit `0` without running the agent.

| Exit code | Meaning |
|---|---|
| `0` | success (`{"result":...}`) |
| `1` | error, including invalid CLI arguments and missing credentials |
| `3` | cancelled (Ctrl-C while the request is running) |

Diagnostics (if any) go to stderr, never mixing with the JSON. Example:

```sh
faicode --headless --prompt "summarize README.md" | jq -r '.result // .error'
```

## Configuration

Priority: **CLI flags > environment (`FAI_*`) > config file > defaults.** With
profiles the file layer expands to **global top-level → global profile →
project top-level → project profile** (see [Profiles](#profiles)).

| Environment variable | CLI flag | File key | Default | Purpose |
|---|---|---|---|---|
| `FAI_PROVIDER` | `--provider NAME` | `provider` | `gigachat` | `gigachat` or `openai` (any OpenAI-compatible chat/completions; aliases `sber`, `openai-compatible`, `compatible`) |
| `FAI_API_KEY` | `--api-key KEY` | `api_key` | — | Bearer key for the OpenAI-compatible provider; empty = no `Authorization` header |
| `FAI_CLIENT_ID` | `--client-id ID` | `client_id` | — | OAuth application id for GigaChat |
| `FAI_CLIENT_SECRET` | `--client-secret SECRET` | `client_secret` | — | OAuth application secret (Basic auth in the token exchange) |
| `FAI_AUTH_ENDPOINT` | `--auth-endpoint URL` | `auth_endpoint` | `https://ngw.devices.sberbank.ru:9443/api/v2/oauth` | OAuth endpoint |
| `FAI_API_ENDPOINT` | `--api-endpoint URL` | `api_endpoint` | GigaChat `…/chat/completions` when `gigachat`; OpenAI `https://api.openai.com/v1/chat/completions` when `openai` | Base URL (`https://host/v1`) or full `chat/completions` URL |
| `FAI_MODEL` | `--model NAME` | `model` | `GigaChat-Pro` (`gigachat`) / `gpt-4o-mini` (`openai`) | Model name in the request body |
| `FAI_TEMPERATURE` | `--temperature N` | `temperature` | `0.7` | Generation temperature, `0.0`–`2.0` |
| `FAI_TIMEOUT_SECS` | `--timeout SECS` | `timeout_secs` | `120` | Per-request network timeout; must be greater than zero |
| `FAI_LEEWAY_SECS` | `--leeway SECS` | `leeway_secs` | `120` | Refresh the token this many seconds before expiry |
| `FAI_WORKSPACE` | `--workspace PATH` | `workspace` | current directory | Root of the tools sandbox |
| `FAI_THEME` | `--theme NAME` | `theme` | `fai` | TUI palette: `fai`, `violet`, `paper`, `fai-dark`, `midnight`, `nord` (aliases: `light`, `dark`, `lavender`) |
| `FAI_PROFILE` | `--profile NAME` | `profile` | — | Active `[profile.NAME]` section (CLI > env > file) |
| `FAI_CONFIG` | `--config PATH` | — | — | Explicit config file, skips the default search |
| — | `--list-profiles` | — | — | Print profile names, one per line, exit `0` |

Config files: `$HOME/.fai/config` (global) is read first and `./fai.conf`
(project) second; keys merge per key with the project winning. `--config PATH`
or `$FAI_CONFIG` means **that file only** (`%USERPROFILE%\.fai\config` on
Windows for the global file).

Format: `key = value` lines; `#` and `;` start comments; values may be quoted.

```ini
# GigaChat (default)
provider = gigachat
client_id = "..."
client_secret = "..."
model = GigaChat-Pro

# or any OpenAI-compatible server
# provider = openai
# api_endpoint = https://api.openai.com/v1
# api_key = "..."
# model = gpt-4o-mini

temperature = 0.7
timeout_secs = 120
workspace = .
theme = midnight
```

The config file may contain an API key: keep it out of version control
(`~/.fai/config` or an untracked `fai.conf`), or use `FAI_API_KEY` /
`--api-key` instead.

### Profiles

Keep a global config with credentials and named presets in
`~/.fai/config`, then just pick a name on the command line:

```ini
# ~/.fai/config — top-level values are the defaults for every profile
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

Selection: `--profile NAME` > `FAI_PROFILE` > top-level `profile = NAME` in a
config file (the project file wins over the global one). Names are trimmed,
case-sensitive (`work` ≠ `Work`) and may contain letters, digits, `_`, `-` and
`.`; an invalid section name in a file is ignored, while an invalid `--profile`
or `FAI_PROFILE` prints a JSON error line and exits `1`.

Allowed profile keys: `provider`, `api_endpoint`, `auth_endpoint`, `api_key`,
`client_id`, `client_secret`, `model`, `temperature`, `timeout_secs`,
`leeway_secs`. `workspace` and `theme` stay global and are ignored inside a
profile. Precedence per key: defaults → global top-level → global profile →
project top-level → project profile → env → CLI. The status line shows the
active profile (`ready · work · openai · …`); the saved session is keyed by
workspace, not by profile (see [Sessions](#sessions)).

### Providers

`--provider gigachat` (default) speaks GigaChat's OAuth + `function_call`
dialect. `--provider openai` speaks the OpenAI chat/completions dialect
(`tools`/`tool_calls`, `role: tool`) and works with any server that implements
it:

```sh
# OpenAI
faicode --provider openai --api-endpoint https://api.openai.com/v1 \
        --api-key "$OPENAI_API_KEY" --model gpt-4o-mini

# OpenRouter
faicode --provider openai --api-endpoint https://openrouter.ai/api/v1 \
        --api-key "$OPENROUTER_API_KEY" --model openai/gpt-4o-mini

# Ollama / LM Studio / llama.cpp / vLLM on this machine (no key needed)
faicode --provider openai --api-endpoint http://localhost:11434/v1 --model llama3.1
```

`--api-endpoint` accepts either a base URL (`…/v1`, the suffix
`/chat/completions` is added) or the full endpoint. Streaming is used when the
server supports it; if it answers with a plain JSON completion instead, that
reply is parsed too. Unknown `--provider` values are a CLI error; an unknown
value in the config file or environment is ignored.

### Themes

Every color value lives in [`src/theme.rs`](src/theme.rs); the rest of the code
only refers to semantic roles. Ctrl-T cycles the same list at runtime, and the
status zone shows the active palette.

| Theme | Tone | Inspiration |
|---|---|---|
| `fai` (default) | light | FAI MSU interface palette from [ai.msu.ru](https://ai.msu.ru) |
| `violet` | light | site surface, sky and lavender tokens with violet accents |
| `paper` | light | warm paper background with FAI blue |
| `fai-dark` | dark | FAI MSU deep navy |
| `midnight` | dark | near-black variant of the site's violet gradient |
| `nord` | dark | neutral [Nord](https://www.nordtheme.com) palette |

Select a theme with `--theme NAME`, `FAI_THEME=NAME`, or `theme = NAME`.
Aliases `light`, `dark` and `lavender` map to `fai`, `fai-dark` and `violet`.
An unknown value in the config file or environment is ignored; an unknown
`--theme` is a CLI error.

Invalid file values (unknown keys, unparsable numbers, temperature outside
`0..=2`, zero timeout) are ignored, so the rest of the file still applies.
Invalid **numeric CLI** values (`--temperature`, `--timeout`) are hard errors:
the program prints a JSON error line and exits with code `1`.

## How it works

```
prompt
  │
  ▼
model step ── GigaChat (OAuth, cached) or OpenAI-compatible (Bearer) + SSE stream
  │
  ├─ text ───────────────────────────────▶ answer, done
  │
  └─ function calls
        │
        ├─ read / write / list / bash  (workspace guard)
        ├─ broken JSON arguments? retry with the error text, max 3
        ▼
     tool results ──▶ next model step (max 40 steps)
```

- **GigaChat auth (R1):** Basic auth with `client_id:client_secret`, a UUID
  `RqUID`, `scope=GIGACHAT_API_PERS`; the token is cached until `expires_at`
  (milliseconds) minus the configurable leeway.
- **OpenAI-compatible auth:** `Authorization: Bearer <api_key>` (omitted when
  the key is empty, so local servers work); the endpoint is a base URL or a
  full `/chat/completions` path.
- **Streaming (R1):** SSE `data:` chunks are decoded incrementally; `[DONE]`
  ends the stream. Tool-call name and argument deltas are accumulated into
  complete calls (GigaChat `function_call` and OpenAI `tool_calls`, several
  calls distinguished by `index`). A plain JSON completion is accepted as a
  fallback.
- **Tool loop (R2/R3/R5):** the agent appends assistant/tool messages and keeps
  going until the model returns plain text or the 40-step limit is reached.
  Broken tool arguments are fed back as an error result, up to 3 attempts.
- **Cancellation:** every await point that can be long-running is selected
  against `CancellationToken`, including a bash child, so Ctrl-C returns
  promptly instead of waiting for the network or the shell.

## Sandboxing and safety

- `read`, `write` and `list` resolve paths with lexical normalization plus
  canonicalization of the deepest existing prefix. `..` escapes, absolute paths
  outside the workspace and symlinks pointing out are refused with a clear
  error, not a panic.
- `list` returns JSON-safe entries (`{"name":..., "type":"dir"|"file"|"symlink"}`).
- `bash` starts in the workspace, receives no stdin, and its child is killed on
  cancellation. Its output is capped at 64 KiB with a truncation marker.
- **`bash` is a real shell, not an OS-level sandbox.** It can still address
  absolute paths; the path guard applies to the dedicated file tools. Run
  `faicode` in a container or VM if you need hard isolation from untrusted
  commands.
- Network calls have a timeout, and a stuck provider cannot hang the TUI.
- No `unwrap`/`expect` outside tests; async paths use `tokio::fs`,
  `tokio::io`, `tokio::process`, `tokio::signal`.
- Colors are centralized in `src/theme.rs`; the TUI fills each zone with
  `theme.bg`, so text stays readable on light and dark terminals.

## Spec coverage

| # | Requirement | Where |
|---|---|---|
| R1 | GigaChat OAuth and SSE streaming by chunks (plus any OpenAI-compatible chat/completions) | `src/provider.rs`, `src/openai.rs` |
| R2 | Loop “tool call → result → continuation” | `src/agent.rs`, `src/app.rs`, `src/session.rs` |
| R3 | Broken JSON arguments → retry with error text, max 3, no panic | `src/agent.rs` |
| R4 | Path outside the workspace or escaping symlink → refusal | `src/tools.rs` |
| R5 | 40-step limit → clean exit, no hang | `src/agent.rs` |
| R6 | Tools `read`, `write`, `list`, `bash` | `src/tools.rs` |
| R7 | Three zones, Rounded borders, theme colors, Ctrl-C restores the terminal | `src/tui.rs`, `src/theme.rs`, `src/app.rs` |
| R8 | Headless mode, one JSON line on stdout, exit codes 0 / 1 / 3 | `src/headless.rs`, `src/main.rs` |

## Code map

```
src/
  main.rs     CLI and process entry: TUI by default, --headless contract,
              exit codes 0/1/3, help/version
  lib.rs      public crate surface (module re-exports)
  app.rs      live TUI loop: select! over keys, agent completion and spinner;
              input editing, prompt history, log scroll, session autosave,
              stale-result guard, Ctrl-C/T/R/L/U
  agent.rs    R2/R3/R5: model/tool traits, multi-turn loop, 40 steps, 3 retries
  provider.rs R1: GigaChat OAuth, SSE streaming, function-call assembly,
              provider selection (build_model)
  openai.rs   OpenAI-compatible provider: Bearer auth, tool_calls streaming,
              plain-JSON fallback, provider-agnostic message mapping
  tools.rs    R4/R6: read/write/list/bash, async path resolution, output cap
  tui.rs      R7 primitives: three zones, Rounded borders, wrap, autoscroll,
              cursor, background fill, terminal restore
  headless.rs R8: one JSON line, exit-code mapping, cancellation
  config.rs   CLI/env/file/defaults, [profile.NAME] layers and precedence,
              validation, global+project config discovery
  session.rs  bounded dialog history, cancellation-token helper, and the
              per-workspace saved session ($HOME/.fai/sessions, atomic write)
  theme.rs    🎨 six palettes (FAI MSU light/dark, violet, paper, midnight,
              Nord) — the only color values in the crate
```

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets          # 149 tests: 137 unit + 12 binary acceptance
cargo build --release
```

The suite is offline: provider tests use a local mock HTTP server and SSE
fixtures, while the binary tests build the current `faicode` and check the
headless contract with empty credentials (fast `{"error":...}`, exit `1`).

Common build commands:

| Goal | Command | Result |
|---|---|---|
| debug build | `cargo build` | `target/debug/faicode` |
| optimized build | `cargo build --release` | `target/release/faicode` |
| everything | `cargo build --all-targets` | binary, lib and test artifacts |
| run in place | `cargo run -- --headless "hi"` | runs the debug build with CLI flags |
| install | `cargo install --path .` | `faicode` in `~/.cargo/bin` |

Cross-compilation works as usual (rustls means no OpenSSL toolchain to fight):

```sh
rustup target add x86_64-unknown-linux-gnu
cargo build --release --target x86_64-unknown-linux-gnu
```

Project principles (`AGENTS.md`): one requirement at a time, `cargo test` green
is “done”, no `unwrap`/`expect` outside tests, no blocking IO in async, colors
only in `src/theme.rs`, cancellation through `CancellationToken`.

## Checks and publishing

There is no CI workflow for now. Run the same checks locally before pushing:

```sh
cargo fmt --check
cargo build --all-targets
cargo test
```

A CI and release workflow will be added together with the release pipeline.
Until then the header badges are static, so they never render broken. After
`cargo publish`, add the canonical crates.io and docs.rs badges to the header.

## License

MIT — see [LICENSE](LICENSE).
