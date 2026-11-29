# 🤖 faicode

<p>
  <!-- status -->
  <a href="https://github.com/OWNER/REPO/actions/workflows/ci.yml"><img src="https://img.shields.io/badge/CI-cargo%20test-brightgreen?logo=githubactions&label=CI" alt="CI: cargo test"></a>
  <img src="https://img.shields.io/badge/status-active-brightgreen" alt="status: active">
  <!-- publishing (light up after push/publish) -->
  <a href="https://crates.io/crates/faicode"><img src="https://img.shields.io/crates/v/faicode" alt="crates.io version"></a>
  <a href="https://docs.rs/faicode"><img src="https://img.shields.io/docsrs/faicode" alt="docs.rs"></a>
  <!-- stack and contract -->
  <img src="https://img.shields.io/badge/rust-2021-orange?logo=rust" alt="Rust 2021">
  <img src="https://img.shields.io/badge/license-MIT-blue" alt="license MIT">
  <img src="https://img.shields.io/badge/tests-89%20passed-brightgreen" alt="tests: 89 passed">
  <img src="https://img.shields.io/badge/stdout-JSON%200%2F1%2F3-blueviolet" alt="stdout: one JSON line, exit 0/1/3">
  <img src="https://img.shields.io/badge/async-tokio-blue" alt="async: tokio">
  <img src="https://img.shields.io/badge/platform-windows%20%7C%20linux%20%7C%20macos-informational" alt="platform: windows | linux | macos">
</p>

🇷🇺 Russian version: [README.ru.md](README.ru.md).

> **TUI agent in Rust**: three zones (log / input / status) with Rounded borders
> and colors from the FAI palette. Every zone's background is filled with
> `theme.bg`, so text is readable on both palettes and the prompt you type is
> visible right away in the "input" zone. The input goes into a live agent loop
> "model → tool call → result → continuation" on top of the **GigaChat**
> provider (OAuth + real SSE streaming, including streaming `function_call`
> assembly); read/write/list/bash tools are locked inside the workspace
> sandbox; the dialog keeps its history between prompts (bounded, whole turns
> only), and Ctrl-C cancels the request and restores the terminal. The UI stays
> responsive while the model thinks (`tokio::select!` over keys, agent
> completion and a spinner tick). Speed is async Rust (tokio): not a single
> blocking IO in the async paths.
>
> The headless mode (`--headless`) is still there: one JSON line on stdout and
> exit codes 0 / 1 / 3. One crate, no workspace. Binary — `faicode`.

---

## ✨ Features

| # | Requirement | Implementation |
|---|---|---|
| R1 | GigaChat OAuth token and SSE text stream by chunks | [`src/provider.rs`](src/provider.rs) (`ensure_token`, `stream_text`, `Model::step` with function calling) |
| R2 | Loop "tool call → result → continuation" | [`src/agent.rs`](src/agent.rs) (`Agent::run_conversation`), live in the TUI [`src/app.rs`](src/app.rs) with dialog history [`src/session.rs`](src/session.rs) |
| R3 | Broken JSON in tool arguments → retry with error text, max 3, no panic | [`src/agent.rs`](src/agent.rs) (`MAX_ARGUMENT_RETRIES`) |
| R4 | Path outside workspace or symlink pointing out → refusal | [`src/tools.rs`](src/tools.rs) (`check_path`, `resolve_within`, async `resolve_within_async`) |
| R5 | 40-step limit → clean exit, no hang | [`src/agent.rs`](src/agent.rs) (`MAX_AGENT_STEPS`) |
| R6 | Tools read, write, list, bash | [`src/tools.rs`](src/tools.rs) |
| R7 | TUI: three zones, Rounded borders, colors from theme, Ctrl-C restores terminal | [`src/tui.rs`](src/tui.rs) + [`src/theme.rs`](src/theme.rs) |
| R8 | Headless mode, JSON on stdout, codes 0 / 1 / 3 | [`src/headless.rs`](src/headless.rs), [`src/main.rs`](src/main.rs) |

Principles (`AGENTS.md`): no `unwrap`/`expect` outside tests, no blocking IO in
async (only `tokio::fs` / `tokio::process` / `tokio::io`), colors only in
`src/theme.rs`, cancellation via `CancellationToken`. If a requirement is
unclear — stop and ask, don't guess. Zone and text backgrounds are filled with
`theme.bg` in [`src/tui.rs`](src/tui.rs) (`draw`) so no cell stays
"terminal-black" (dark text on a black background is unreadable).

## 🚀 Quick start

```sh
cargo build              # debug: target/debug/faicode
cargo build --release    # optimized: target/release/faicode
cargo test               # 89 tests: unit + acceptance tests on the binary
```

How else you can build — see [Build](#build).

### TUI (default mode)

```sh
faicode                       # start the TUI, type the prompt in the bottom zone
faicode "hi"                  # positional argument — auto-submit on start
faicode --prompt "hi"         # same via flag
FAI_CLIENT_ID=... FAI_CLIENT_SECRET=... faicode   # provider configured from env
```

Zones (R7): **log** (all available space at the top; the multi-line ASCII banner
"faicode" on start; long lines wrap and the view auto-scrolls to the newest
message), **status** (line above the input; model, workspace, spinner and
elapsed seconds while a request is in flight), **input** (last line — the text
you type is visible immediately, accent color on the theme background). The
model's answer is appended to the log with `◯ `, the request with `▸ `, errors
with `✖ `. The dialog is multi-turn: previous questions and answers are sent
with the next request (history is bounded and always starts at a `user`
message).

Keys:

| Key | Action |
|---|---|
| printable characters | type into the bottom zone (512-char limit) |
| Backspace | delete a character |
| Enter | send the request to the agent loop (R2/R3/R5 on R1 with R6 and the R4 sandbox) |
| Esc | quit (restores the terminal) |
| Ctrl-C | cancel the current request (terminal stays); when idle — quit with terminal restored (R7) |
| Ctrl-T | toggle light/dark theme (hex values only from `src/theme.rs`) |
| Ctrl-L | clear the log (the banner comes back) |
| Ctrl-U | clear the input |

### Headless (`--headless`, R8)

```sh
faicode --headless --prompt "say hi" --workspace .
echo "say hi" | faicode --headless
faicode --headless "say hi"
faicode --headless --help        # code 0, text on stdout
faicode --headless --version
```

stdout of a headless run is exactly one JSON line:

```json
{"result":"..."}   # success  -> code 0
{"error":"..."}    # error    -> code 1
{"error":"cancelled"} # cancelled -> code 3
```

## 🔨 Build

Debug is not the only option — the project is a plain single-crate Rust package,
so every standard cargo build works:

| What | Command | Result |
|---|---|---|
| debug build | `cargo build` | `target/debug/faicode` (default) |
| release build | `cargo build --release` | `target/release/faicode` — optimized, for distribution |
| all targets | `cargo build --all-targets` | binary + lib + test/CI artifacts in one pass (mirrors CI) |
| run without installing | `cargo run` / `cargo run --release` | runs the debug/release build straight from the workspace |
| run with flags | `cargo run -- --headless --prompt hi` | everything after `--` goes to `faicode`'s CLI |
| install locally | `cargo install --path .` | places `faicode` in `~/.cargo/bin` (add it to PATH) |
| install published | `cargo install faicode` | works after `cargo publish` to crates.io |
| tests | `cargo test` | 89 tests (unit + binary acceptance tests) |
| format check | `cargo fmt --check` | what CI runs |

Cross-compilation works like for any Rust binary — pick the target and build:

```sh
rustup target add x86_64-unknown-linux-gnu      # Linux (example)
rustup target add x86_64-pc-windows-msvc        # Windows (example)
rustup target add aarch64-apple-darwin          # macOS (example)
cargo build --release --target x86_64-unknown-linux-gnu
cargo build --release --target x86_64-pc-windows-msvc
cargo build --release --target aarch64-apple-darwin
```

`theme.rs` holds the only color values (light default + dark) — the TUI zones
fill `theme.bg` so contrast does not depend on the terminal's own background.

## ⚙️ Settings (provider and more): what each environment variable controls

Priority: **CLI flags > env (`FAI_*`) > config file > defaults.**

| Environment variable | CLI flag | File key | What it controls | Default |
|---|---|---|---|---|
| `FAI_CLIENT_ID` | `--client-id ID` | `client_id` | OAuth `client_id` for GigaChat: the application id the token exchange is signed with (R1). Without it the provider fails honestly with `{"error":"oauth: ..."}` exit code 1 | — |
| `FAI_CLIENT_SECRET` | `--client-secret SECRET` | `client_secret` | OAuth `client_secret` for GigaChat: the application secret paired with client_id for Basic-auth in the token exchange (R1) | — |
| `FAI_AUTH_ENDPOINT` | `--auth-endpoint URL` | `auth_endpoint` | URL of the OAuth endpoint the POST with scope goes to in order to obtain `access_token` (R1) | `https://ngw.devices.sberbank.ru:9443/api/v2/oauth` |
| `FAI_API_ENDPOINT` | `--api-endpoint URL` | `api_endpoint` | URL of the SSE `chat/completions` endpoint the text chunks are streamed from (R1) | `https://gigachat.devices.sberbank.ru/api/v1/chat/completions` |
| `FAI_MODEL` | `--model NAME` | `model` | The model name in the `chat/completions` request body (R1) | `GigaChat-Pro` |
| `FAI_TEMPERATURE` | `--temperature N` | `temperature` | `temperature` in the request body (R1): 0.0–2.0, generation creativity | `0.7` |
| `FAI_TIMEOUT_SECS` | `--timeout SECS` | `timeout_secs` | Timeout of a single reqwest network request (R1/R8): tears a stuck connection down with a clean `Err`, not a hang | `120` |
| `FAI_LEEWAY_SECS` | `--leeway SECS` | `leeway_secs` | How many seconds before token expiry `ensure_token` refreshes the token early (R1) | `120` |
| `FAI_WORKSPACE` | `--workspace PATH` | `workspace` | Root of the tools sandbox (R4): read/write/list/bash work only inside; a path outside or a symlink pointing out → refusal | current directory |
| `FAI_THEME` | `--theme light\|dark` | `theme` | TUI theme (R7): the hex palette values live only in `src/theme.rs`, this only selects light/dark | `light` |
| `FAI_CONFIG` | `--config PATH` | — | Explicit path to the settings config file (skips the `./fai.conf` / `~/.fai/config` search) | — |

File format (`fai.conf` next to the launch, `~/.fai/config`, or `--config PATH`):
`key = value` lines, `#`/`;` comments, values may be quoted; unknown keys and
bad numbers are silently ignored (valid ones apply). Without `client_id` /
`client_secret` the provider fails honestly with `{"error":"oauth: ..."}` exit
code 1 — no panic, no hang (the reqwest timeout tears down a stuck network
step; the R5 limit tears down a looping model).

## 🗺️ Code map

```
src/
  main.rs     CLI: TUI by default / --headless; codes 0/1/3; help & version; --bin faicode
  lib.rs      public crate types (module re-exports)
  app.rs      TUI loop (R7 + live agent): select! over keys/agent/spinner, input,
              drawing, Ctrl-C/T/L/U, ASCII banner, stale-result protection
  agent.rs    R2/R3/R5 loop: Model/Tool traits, multi-turn history, cancellation,
              MAX_AGENT_STEPS=40, retries=3
  provider.rs GigaChat (R1): OAuth exchange + true SSE streaming (Bearer auth),
              streaming function_call assembly -> StepResponse::ToolCalls
  tools.rs    read/write/list/bash (R6), workspace sandbox (R4), async path
              resolution, symlink refusal, shell cancellation, 64 KiB output cap
  tui.rs      TUI primitives (R7): 3 zones, Rounded borders, theme.bg fill, wrap,
              autoscroll, cursor, Ctrl-C
  theme.rs    🎨 FAI palette (MSU FII): light default + dark — colors live here only
  config.rs   settings: CLI/env/file/defaults (R1/R8), FAI_CONFIG, validation
  session.rs  bounded multi-turn dialog history + cancellation token helper
```

## 🧪 Tests

Acceptance tests live next to the code (`#[cfg(test)]` in `src/*`, binary tests
in [`src/main.rs`](src/main.rs)) — one per R1–R8:

- 🧪 mock provider and SSE fixtures: Bearer auth, normal answer, broken JSON, stream cut, token cancellation before/during network, millisecond `expires_at` caching, function-call assembly
- 📁 R4 sandbox: `..` escape, absolute paths, symlinks pointing out, refusal without panic (also through the async resolver)
- 🔁 R3: broken arguments → error text in the result, retry ≤ 3, no panic
- 🧮 R5/R2: looping model → exit by step limit with code 1; cancellation interrupts a model step that ignores the token; multi-turn history is appended correctly
- 🧰 R6: write/list round-trip, JSON-escaped names, shell cancellation actually kills the child, output cap marker
- 🖥️ R7: three zones, Rounded glyphs, colors from theme, background fill, autoscroll, cursor clamping, Ctrl-C restores the terminal
- 🧾 R8: `cargo test` itself builds the current `target/debug/faicode` and runs it without network/secrets: empty client_id → code 1 with one JSON line, broken flag → code 1, `--help`/`--version` → code 0; headless with an empty prompt → code 1
- ⚙️ config: defaults, file parsing (comments, quotes, bad numbers ignored), CLI beats env/file, `FAI_CONFIG`, NaN temperature / zero timeout rejected, workspace empty until `load`
- 🧠 session: bounded history trimming keeps whole turns; TUI ignores stale results from cancelled runs

## 📦 Publishing

After `git push` to GitHub the dynamic badges light up on their own:

- **CI** — [`.github/workflows/ci.yml`](.github/workflows/ci.yml): `cargo fmt --check` + `cargo build --all-targets` + `cargo test` on Ubuntu and Windows. The CI badge in the header points at `OWNER/REPO` — after the push replace it with your path (the static "cargo test" picture already shows 89 passed, so the README isn't broken before that either).
- **crates.io / docs.rs** — light up after `cargo publish` (the badges are already canonical).

## 📄 License

MIT — see [LICENSE](LICENSE).
