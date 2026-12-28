# faicode Specification

## 1. Overview and scope

faicode is a terminal coding agent written in Rust. It connects a language model to a workspace through a small set of tools, runs an agent loop until the model answers or a limit is reached, and presents either an interactive terminal UI (TUI, default) or a single-shot headless run.

Terminology used in this document is defined in [`GLOSSARY.md`](GLOSSARY.md). Architecture decisions are recorded under [`docs/adr/`](docs/adr/).

### In scope

- Two chat providers: GigaChat (OAuth + SSE `function_call` streaming) and an OpenAI-compatible provider (Bearer token, `tool_calls`, plain-JSON fallback).
- An agent loop with tool execution, bounded argument retries, a step limit, and cancellation.
- Four tools: `read`, `write`, `list`, `bash`, with a workspace path guard for the path-based tools.
- Interactive TUI with log, status, and input zones, six themes, scrolling, input editing, and prompt history.
- Headless mode with one JSON line on stdout and exit codes `0` / `1` / `3`.
- Configuration through defaults, global and project files, named profiles, `FAI_*` environment variables, and CLI flags.
- One saved conversation per workspace, used by the TUI only.

### Out of scope

- OS-level sandboxing of shell commands (see R6 and ADR 0001).
- Live token-by-token rendering in the TUI (see R1).
- Multiple saved sessions per workspace or concurrent sessions.
- Secret storage, credential encryption, or an interactive OAuth login flow.

## 2. Requirements index

| ID | Title |
|----|-------|
| R1 | Provider: GigaChat OAuth and SSE streaming |
| R2 | Agent loop: tool call -> result -> continuation |
| R3 | Broken tool arguments: retry with error text, maximum 3 attempts, no panic |
| R4 | Tools: path outside workspace or outward symlink is refused |
| R5 | Agent: 40-step limit exits cleanly instead of hanging |
| R6 | Tools: `read`, `write`, `list`, `bash` |
| R7 | TUI: three zones, Rounded borders, theme colors, Ctrl-C restores terminal |
| R8 | CLI: headless mode, JSON on stdout, exit codes 0 / 1 / 3 |
| R9 | Provider: OpenAI-compatible chat/completions |
| R10 | Configuration: files, profiles, environment, CLI |
| R11 | Session persistence per workspace |
| R12 | TUI interaction: editing, history, scrolling, status, themes |

## 3. Functional requirements

### R1 — Provider: GigaChat OAuth and SSE streaming

**Behavior**

- Before calling the API, obtain an access token from `auth_endpoint` using HTTP Basic authentication (`client_id:client_secret`, base64) and a form body with `scope=GIGACHAT_API_PERS` and a generated `RqUID`. Parse `access_token` and `expires_at` (milliseconds are normalized to seconds; a missing or zero expiry defaults to 1800 seconds). An empty token is an error.
- Cache the token in memory. Refresh it when `now + leeway_secs >= expires_at`; `leeway_secs` defaults to 120.
- Send `POST` requests to `api_endpoint` with `Authorization: Bearer <token>`, `Content-Type: application/json`, and `Accept: text/event-stream`. The body contains `model`, `messages`, `stream: true`, `temperature`, and, when the agent supplies tools, `functions`.
- Consume the response as Server-Sent Events:
  - `data:` lines carry JSON chunks; `[DONE]` ends the stream.
  - Empty lines, comments, and service lines that are not JSON data are ignored.
  - A chunk containing an `error` object is surfaced as an error.
  - Malformed JSON in a data line is surfaced as an SSE error.
  - Lines split across network chunks are reassembled; a final line without a trailing newline is processed.
- Expose two consumption forms:
  - A text-chunk stream that yields each non-empty `delta.content` piece as it arrives, and ends on `[DONE]`, clean EOF, or channel close. An error terminates it with an error.
  - An agent step (`Model::step`) that consumes the whole stream and returns either accumulated text or one assembled tool call. Text deltas are concatenated; `function_call` name and argument deltas are concatenated; empty arguments become `"{}"`. GigaChat supplies at most one `function_call` per response.
- Every network await is cancellable through a `CancellationToken`; cancellation returns a clean cancellation error and does not panic.
- Requests use the configured per-request timeout (default 120 seconds).

**Clarification:** streaming is provider-level. The TUI receives and renders the assembled final response for each agent step, not individual text deltas. README and UI copy must not claim that text is rendered as it arrives.

**Edge cases**

- Non-success HTTP responses include the response body in the error.
- An interrupted stream keeps the chunks received so far and closes cleanly.
- A cancelled step stops before or during the OAuth request or the API stream.
- Empty text output is valid; an empty tool-call argument string becomes `"{}"`.

**Acceptance criteria**

- A mock OAuth server returns a token; a mock API server returns SSE text, SSE `function_call`, errors, and malformed data.
- The token is cached and refreshed according to expiry and leeway; an empty token fails.
- Text is streamed in chunks in order; the assembled agent step returns the full text or the tool call with parsed arguments.
- Cancellation is honoured before and during network work.
- Tests live in `src/provider.rs`.

---

### R2 — Agent loop: tool call -> result -> continuation

**Behavior**

- The agent owns a conversation history of model messages, a model implementation, and a tool registry.
- A run starts from the provided history, appends the user prompt, and repeats agent steps:
  1. Check cancellation.
  2. Enforce the step limit (R5).
  3. Call the model with the current messages and cancellation token.
  4. If the model returns text, append it as the assistant message and finish.
  5. If the model returns tool calls:
     - Append one assistant message containing the serialized list of tool calls.
     - Execute the called tools in order, checking cancellation before each call.
     - Append one tool message per result, in order, carrying the serialized tool result.
     - Continue to the next step.
- An unknown tool name produces an error tool result with content `unknown tool: <name>`; the loop continues so the model can recover.
- A model error terminates the run with a model error.
- Cancellation at any await point terminates the run with a cancellation error.
- A completed run returns the final assistant text and leaves the full conversation history available to the caller.

**Edge cases**

- Multiple tool calls in one model response are all executed in order and all results are appended.
- Tool errors are not fatal to the loop; they are returned to the model as error results.
- The history passed in by the TUI or a session is preserved and appended to.

**Acceptance criteria**

- A scripted model requesting a tool produces the tool call, the result, and a continuation step ending in text.
- Unknown tools yield an error result and a continuation.
- Model errors and cancellation end the run cleanly.
- Tests live in `src/agent.rs`.

---

### R3 — Broken tool arguments: retry with error text, maximum 3 attempts, no panic

**Behavior**

- Tool arguments are validated as JSON before execution. Invalid JSON is recorded as an argument error with the text `arguments: invalid json: <error>`.
- For each tool call, the agent attempts execution at most 3 times (`MAX_ARGUMENT_RETRIES = 3`):
  - Check cancellation before each attempt.
  - Call the tool with the original arguments under cancellation.
  - If the call succeeds and the arguments are valid, return the success result.
  - Otherwise record the failure (preferring the argument-validation error when present) and try again.
  - A cancellation during a call returns a cancelled tool result.
- If all 3 attempts fail, return an error tool result with content `tool error after 3 attempts: <detail>`, where `<detail>` is the recorded argument error if any, otherwise the last tool error.
- The error result is sent back to the model as the tool result for that call; the model may issue a corrected call in the next agent step. The agent does not rewrite arguments itself.
- Malformed arguments, tool failures, and exhausted retries never panic and never hang.

**Edge cases**

- Invalid JSON calls the same tool 3 times with the same arguments, then returns `tool error after 3 attempts: arguments: invalid json: ...`.
- A tool that fails twice and succeeds on the third attempt returns the success result.
- A tool that always fails returns the error result after 3 calls.
- Cancellation before or during an attempt stops retries.

**Acceptance criteria**

- A recording tool is invoked exactly 3 times for broken JSON and for persistent tool failure.
- The returned error content contains both the argument error text (when applicable) and `tool error after 3 attempts`.
- The model receives the error result and the loop continues.
- Tests live in `src/agent.rs`.

---

### R4 — Tools: path outside workspace or outward symlink is refused

**Behavior**

- Applies to the path-based tools `read`, `write`, and `list`.
- A relative path is resolved against the workspace root. `.` and `..` components are normalized lexically.
- If the normalized path lies outside the workspace, the tool refuses with `refused (отказ): access denied - path outside workspace`.
- The workspace root is canonicalized when possible (falling back to a lexical fallback). For the target path, the deepest existing prefix is canonicalized and the remaining components are appended, so a symlink anywhere in the path that points outside the workspace is detected. Such a target is refused with `refused (отказ): access denied - symlink points outside workspace`.
- Path comparison is component-aware; on Windows it is case-insensitive.
- The refusal is returned as a tool error result so the model sees it and can adapt.

**Scope note:** `bash` is not subject to this guard (see R6 and ADR 0001).

**Edge cases**

- `../outside.txt`, absolute paths outside the workspace, and nested `a/../../outside` are refused.
- A symlink inside the workspace pointing to a file or directory outside is refused.
- A non-existent path inside the workspace is allowed through resolution so the tool can report its own not-found error (for example, `write` can create it).
- Workspace-relative paths with `.` or `..` that stay inside resolve to the normalized path.

**Acceptance criteria**

- Tests cover lexical escapes, symlink escapes (file and directory), paths that stay inside, and missing paths.
- Tests live in `src/tools.rs`.

---

### R5 — Agent: 40-step limit exits cleanly instead of hanging

**Behavior**

- The default maximum is 40 model steps (`MAX_AGENT_STEPS = 40`).
- Each model call increments the step counter. If the limit is exceeded, the run ends with a `MaxSteps` error that carries the configured limit.
- Setting the limit to 0 disables the limit (used by tests).
- Reaching the limit is a clean error return, not a panic and not a hang.
- In headless mode, `MaxSteps` is reported as an error JSON line with exit code 1.
- Cancellation also exits cleanly at any point.

**Edge cases**

- A model that requests tools forever stops after 40 model calls.
- The error identifies the 40-step limit.

**Acceptance criteria**

- A scripted model always requesting tools triggers the limit and the test observes exactly 40 model calls.
- Configured limits override the default; 0 disables it.
- Tests live in `src/agent.rs`.

---

### R6 — Tools: `read`, `write`, `list`, `bash`

**Behavior**

All tools accept JSON object arguments, check cancellation before work, and return a success string or an error (including `arguments: invalid json: <error>` for malformed JSON).

- **`read`**
  - Arguments: `path` (required string).
  - Resolves through the R4 guard.
  - Reads a UTF-8 file and returns its content. A missing path is an error; a directory is an error (`not a file`).
- **`write`**
  - Arguments: `path` (required string), `content` (optional string, default empty).
  - Resolves through the R4 guard, creates missing parent directories, writes the file, and returns `wrote <path>`.
- **`list`**
  - Arguments: `path` (optional string; empty or absent means the workspace root).
  - Resolves through the R4 guard; requires a directory.
  - Returns a JSON array of entries sorted by name, each with `name`, and `type` equal to `dir`, `file`, or `symlink`. The result is serialized with JSON escaping.
- **`bash`**
  - Arguments: `command` (required, non-empty string; missing command is an error).
  - Runs the command through `sh -c` on Unix and `cmd /C` on Windows, with the workspace as working directory, standard input closed, and stdout/stderr captured.
  - Output starts with `exit code: <code>` (or `exit code: -1` when no code is available). Non-empty stdout and stderr are included in labelled sections.
  - Each of stdout and stderr is capped at 64 KiB (`MAX_TOOL_OUTPUT_BYTES`); truncation appends a marker (`… (output truncated)`) and preserves valid UTF-8 boundaries.
  - Cancellation kills the spawned child process rather than orphaning it.

**Scope note:** `bash` runs in the workspace directory but is not an OS-level sandbox. Shell commands can still access absolute paths outside the workspace; hard isolation requires a container or VM, as recorded in ADR 0001.

**Edge cases**

- Missing `path` or `command` produces an error result.
- `read` on a directory; `list` on a file; `bash` with a non-zero exit code still returns output with the exit code.
- Large command output is truncated per stream at 64 KiB.
- Cancellation during a long-running shell command terminates the child.

**Acceptance criteria**

- Tests cover read/write/list/bash behavior, path refusal, Unicode content, output truncation, invalid arguments, exit codes, and cancellation.
- Tests live in `src/tools.rs`.

---

### R7 — TUI: three zones, Rounded borders, theme colors, Ctrl-C restores terminal

**Behavior**

- The TUI is the default mode when neither `--headless` nor `--tui` is specified.
- The layout has three zones in top-to-bottom order: **log**, **status**, **input**. Each zone has a Rounded border on all sides with a themed title:
  - log: flexible height (minimum 3 rows);
  - status: height 3 rows;
  - input: height 3 rows.
- The terminal must be at least 12 columns by 10 rows; below that the frame shows a too-small placeholder instead of the zones.
- Colors come only from `src/theme.rs` through semantic roles:
  - borders use the theme border color; titles use the accent color in bold; backgrounds use the theme background;
  - log lines: error `✖` in bold error style; prompt `▸` in bold emphasis; system `◯` in foreground color; banner in accent bold; other text in foreground;
  - status text uses muted color; input placeholder uses muted color; typed input uses emphasis color.
- The log wraps long lines by character width, preserves blank lines, and scrolls to follow the newest entry unless the user has scrolled back (R12).
- The cursor is rendered at the input cursor position; the visible input window scrolls horizontally to keep the cursor in view.
- Ctrl-C handling:
  - While a request is running, Ctrl-C cancels the current request and keeps the TUI open; the next request can start.
  - When idle, Ctrl-C exits the TUI.
  - On every exit path (normal exit, error, cancellation, panic-safe guard drop), the terminal is restored (raw mode and alternate screen disabled, cursor shown).
- Six themes exist only in `src/theme.rs`: `fai` (default light), `violet`, `paper`, `fai-dark`, `midnight`, `nord`, with aliases `light`, `dark`, `lavender`. Ctrl-T cycles them in order.

**Edge cases**

- Small terminals show the placeholder instead of panicking.
- A cancelled request leaves the interface usable and reports cancellation in the log/status.
- ASCII and multi-byte characters in log lines and input render without panicking.

**Acceptance criteria**

- Layout tests verify the zone order, sizes, and rounded borders.
- Render tests verify theme colors are applied via semantic roles and never hardcoded outside `src/theme.rs`.
- Snapshot/render tests cover empty state, log content, and small-terminal placeholder.
- Terminal restoration is covered by the guard logic and exit paths.
- Tests live in `src/tui.rs`.

---

### R8 — CLI: headless mode, JSON on stdout, exit codes 0 / 1 / 3

**Behavior**

- **Mode selection:** the default is the TUI. `--headless` selects headless mode. `--tui` explicitly selects the TUI and wins when both `--headless` and `--tui` are present.
- **Flags:**
  - `--headless`, `--tui`, `--new`
  - `--profile NAME`, `--list-profiles`
  - `--prompt TEXT`, plus one optional positional prompt argument
  - `--workspace PATH`, `--config PATH`
  - `--provider NAME`, `--api-key KEY`, `--client-id ID`, `--client-secret SECRET`, `--auth-endpoint URL`, `--api-endpoint URL`, `--model NAME`, `--temperature N`, `--timeout SECS`, `--leeway SECS`, `--theme NAME`
  - `--help` / `-h`, `--version` / `-V`
- A duplicate prompt (positional plus `--prompt`, or two positionals), unknown flag, missing flag value, or invalid value is a CLI error.
- `--prompt` supplies the prompt in either mode. In the TUI it is submitted automatically on startup. In headless mode, if no prompt is given, stdin is read to EOF and lines are joined with `\n`; an empty prompt is allowed and is not an error.
- **Headless output:** on completion, headless mode prints exactly one JSON line to stdout:
  - success: `{"result":"<assistant text>"}`
  - error: `{"error":"<message>"}`
  - cancellation: `{"error":"cancelled"}`
  Diagnostics may go to stderr; stdout contains only that single JSON line.
- **Exit codes:**
  - `0` — success;
  - `1` — any error, including CLI/config errors, missing credentials, provider errors, tool failure that ends the run, step limit, and headless run timeout (300 seconds);
  - `3` — cancelled.
- **Informational flags:** `--help` and `--version` print plain text to stdout and exit `0` without loading configuration or running the agent. `--list-profiles` prints plain text to stdout and exits `0`. These flags keep plain-text output even when `--headless` is also present.
- **Errors by mode:**
  - CLI and configuration errors detected before mode execution print one JSON error line to stdout plus a diagnostic on stderr, with exit code `1` (both TUI and headless invocations).
  - TUI startup errors (for example terminal initialization failure) print text to stderr and exit `1`; stdout is not used for JSON in that case.
- Headless runs never read or write saved sessions.

**Edge cases**

- `--headless --prompt "hello"` with missing credentials yields one JSON error line and exit 1 quickly.
- An unknown flag yields one JSON error line and exit 1.
- A hanging provider request is bounded by the run timeout and exits 1.
- Ctrl-C / cancellation in headless mode yields exit 3.
- Reading an empty stdin in headless mode is valid and proceeds to the model call.

**Acceptance criteria**

- Unit tests cover token parsing and flag validation.
- Binary acceptance tests run the built `faicode` binary and verify: one JSON line and exit 1 on missing credentials, JSON error on unknown flag, `--list-profiles` output, `--help` / `--version` output and exit 0, and headless stdin/empty-prompt behavior.
- Tests live in `src/main.rs` and `src/headless.rs`.

---

### R9 — Provider: OpenAI-compatible chat/completions

**Behavior**

- Selected with `provider = openai` (aliases `open-ai`, `oai`, `openai-compatible`, `compatible`, case-insensitive).
- Defaults for this provider: endpoint `https://api.openai.com/v1/chat/completions`, model `gpt-4o-mini`, temperature `0.7`, timeout `120` seconds. If the provider is selected while the endpoint and model still hold GigaChat defaults, the OpenAI defaults are applied; explicit endpoint/model values are kept.
- The endpoint may be a base URL (for example `https://host/v1`, to which `/chat/completions` is appended) or a full `chat/completions` URL.
- Sends `POST` with `Authorization: Bearer <api_key>` when `api_key` is non-empty and omits the header when it is empty. The body includes `model`, `messages`, `stream: true`, `temperature`, and tools wrapped as `{"type":"function","function":{...}}`.
- Message mapping:
  - assistant tool calls become `{"role":"assistant","content":null,"tool_calls":[{"id","type":"function","function":{"name","arguments"}}]}`;
  - tool results become `{"role":"tool","tool_call_id":...,"content":...}`;
  - other messages keep their role and content.
- Streaming response:
  - `delta.content` chunks are accumulated;
  - `delta.tool_calls` chunks are accumulated by index (id, function name, function arguments); legacy `delta.function_call` is also supported;
  - empty tool arguments become `"{}"`;
  - multiple tool calls in one response are returned in index order;
  - `[DONE]` ends the stream; an `error` object is surfaced as an error.
- Plain-JSON fallback: if the response has a non-empty `Content-Type` that is not `text/event-stream`, parse a non-streaming completion (content, `tool_calls`, legacy `function_call`, or an `error` object) instead.
- Tool calls without an ID receive a stable synthetic ID (`call_<index>` or a generated ID for legacy calls).
- Every network await is cancellable and bounded by the configured timeout.

**Edge cases**

- SSE split across TCP chunks, `[DONE]` without trailing newline, empty content, malformed SSE data.
- Multiple parallel tool calls with interleaved argument fragments.
- Non-streaming JSON response, error responses with bodies, missing API key.
- Cancellation before or during the request.

**Acceptance criteria**

- Local mock server tests cover SSE text, SSE tool calls (including multiple and split chunks), plain-JSON fallback, message mapping, error responses, and cancellation.
- Tests live in `src/openai.rs`.

---

### R10 — Configuration: files, profiles, environment, CLI

**Behavior**

- **Precedence (lowest to highest):** defaults -> global config top-level -> global config selected profile -> project config top-level -> project config selected profile -> environment (`FAI_*`) -> CLI flags.
- **Files:**
  - Global: `$HOME/.fai/config` (`$USERPROFILE` fallback).
  - Project: `./fai.conf` in the current directory.
  - A missing file is not an error; an unreadable file is an error.
  - `--config PATH` (or `FAI_CONFIG`) selects exactly that one file instead of the default pair.
- **Profile selection:** `--profile NAME` > `FAI_PROFILE` > top-level `profile = NAME` in files (project file wins over global).
  - An invalid profile name from CLI or environment is an error.
  - An invalid name from a file is ignored.
  - An unknown profile name selects no `[profile.NAME]` section and is not an error.
  - Valid names are trimmed, non-empty, case-sensitive, and contain only ASCII letters, digits, `_`, `-`, and `.`.
- **Keys:** `provider`, `api_key`, `client_id`, `client_secret`, `auth_endpoint`, `api_endpoint`, `model`, `temperature`, `timeout_secs`, `leeway_secs`, `workspace`, `theme`, and top-level `profile`.
- **Profile sections:** `[profile.NAME]` accepts `provider`, `api_endpoint`, `auth_endpoint`, `api_key`, `client_id`, `client_secret`, `model`, `temperature`, `timeout_secs`, and `leeway_secs`. `workspace` and `theme` are not applied from profile sections.
- **File format:** lines with blank, `#`, or `;` prefixes are ignored; entries are `key = value`; a pair of matching single or double quotes around the value is stripped. Unknown keys are ignored. Invalid numbers, out-of-range temperatures (`0.0`–`2.0`), zero timeouts, unknown providers, or unknown themes in files are ignored (the lower-precedence value stands).
- **Defaults:** provider `gigachat`; GigaChat auth endpoint `https://ngw.devices.sberbank.ru:9443/api/v2/oauth`; GigaChat API endpoint `https://gigachat.devices.sberbank.ru/api/v1/chat/completions`; GigaChat model `GigaChat-Pro`; temperature `0.7`; timeout `120` seconds; leeway `120` seconds; workspace current directory; theme `fai`.
- **Environment variables:** `FAI_PROVIDER`, `FAI_API_KEY`, `FAI_CLIENT_ID`, `FAI_CLIENT_SECRET`, `FAI_AUTH_ENDPOINT`, `FAI_API_ENDPOINT`, `FAI_MODEL`, `FAI_TEMPERATURE`, `FAI_TIMEOUT_SECS`, `FAI_LEEWAY_SECS`, `FAI_WORKSPACE`, `FAI_THEME`, `FAI_PROFILE`, `FAI_CONFIG`. Invalid provider/theme/temperature/timeout/leeway values in the environment are ignored; an invalid `FAI_PROFILE` is an error.
- **CLI validation:** invalid provider, theme, temperature (non-numeric, non-finite, or outside `0.0`–`2.0`), timeout (non-numeric or `0`), leeway (non-numeric), or profile name is a hard error (JSON error line, exit 1).
- Provider normalization: `gigachat`, `giga`, `sber`, `sberbank` map to GigaChat; `openai`, `open-ai`, `oai`, `openai-compatible`, `compatible` map to OpenAI-compatible. Theme aliases are listed in R7.
- `--list-profiles` lists profiles discovered from the configuration layers in plain text.

**Edge cases**

- Missing config files yield defaults.
- Profile sections with `workspace`/`theme` do not override those top-level values.
- CLI/profile/env layering applies each higher layer over the lower one.
- Invalid file values are skipped silently rather than failing startup.

**Acceptance criteria**

- Tests cover parse errors, all layers and precedence, profiles (CLI/env/file), invalid names, provider/theme normalization, provider default switching, and list-profiles.
- Tests live in `src/config.rs`.

---

### R11 — Session persistence per workspace

**Behavior**

- The TUI saves one conversation per workspace. Headless runs never read or write sessions.
- Storage: a JSON file per canonical workspace path under `$HOME/.fai/sessions/`, named by a FNV-1a hash of the workspace key. The saved schema has `version: 1`, workspace, profile, model, model messages, log lines, and per-profile prompt history.
- **Load (TUI startup):**
  - Skipped when `--new` is given.
  - A missing, unreadable, corrupt, or foreign-version file yields a clean empty session (it is ignored, not an error).
  - A missing home directory also yields a clean empty session.
  - Restored messages, log lines, and prompt history are loaded; a separator line (`── restored from previous session ──`) is appended to the log.
  - If the saved profile or model differs from the active one, the TUI shows a notification. The conversation continues in the same session (ADR 0002).
- **Bounds:**
  - Model history keeps at most 64 messages (`MAX_HISTORY_MESSAGES`), trimming whole turns from the front so the retained history starts at a user message when possible.
  - Log keeps at most 10,000 lines, dropping the oldest.
  - Prompt history keeps at most 100 prompts per profile.
- **Save:** after each completed turn and on clean exit, write the session atomically (temporary file in the same directory, then rename). Save failures are shown as an error line in the TUI and do not crash the app.
- The session key is the workspace only, not the profile or model.

**Edge cases**

- Corrupt JSON, wrong version, or missing file: start clean.
- Restoring a session with more than 64 messages trims to the newest whole turns from a user message.
- Switching profiles keeps the conversation and notifies the user.
- Save failure does not lose the running TUI.

**Acceptance criteria**

- Tests cover round-trip save/load, trimming, separator insertion, corrupt/foreign-version handling, atomic save failure behavior, and per-profile prompt persistence.
- Tests live in `src/session.rs` and `src/app.rs`.

---

### R12 — TUI interaction: editing, history, scrolling, status, themes

**Behavior**

- **Input editing:**
  - Printable characters insert at the cursor up to 512 characters (`MAX_INPUT_CHARS`); cursor movement respects UTF-8 character boundaries.
  - Left/Right move by character; Home/End jump to the start/end; Backspace deletes before the cursor; Delete deletes at the cursor.
  - The input view scrolls horizontally to keep the cursor visible.
  - Ctrl-U clears the input.
- **Prompt history:**
  - Ctrl-P selects the previous prompt, Ctrl-N the next; browsing preserves the current draft until a new prompt is recorded.
  - Consecutive duplicate prompts are not stored; history is capped at 100 per profile and persisted with the session.
  - Editing a recalled prompt exits history browsing.
- **Log scrolling:**
  - Up/Down scroll by one visual line; PgUp/PgDn scroll by a page.
  - Scrolling up detaches follow mode; new lines do not move the view, and the status shows `↑ N lines · Esc to follow`.
  - Esc returns to follow mode when scrolled; when not scrolled and idle, Esc exits the TUI.
  - Ctrl-L clears the log and restores the banner.
- **Status line:**
  - Idle: `ready` indicators including provider, model, workspace, active profile when set, and shortcut hints (`Ctrl-T` theme, `Ctrl-L` clear, `Esc` exit).
  - Running: spinner plus current activity (`request to model…`) and elapsed seconds.
  - Completed: `done · N messages in history`; cancellation, errors, and restored sessions have their own status text.
- **Submission:**
  - Enter submits the trimmed prompt only when idle and non-empty; it clears the input, resets log follow, echoes the prompt in the log, and sends it to the agent.
  - Submission while a request is running is rejected and the input is preserved.
  - Results from a superseded/cancelled run are ignored via a run identifier.
  - A `--prompt` argument is submitted automatically on start.
- **Themes:** Ctrl-T cycles the six themes in `THEME_NAMES` order, updates the UI immediately, and reports `theme: <name>` in the status line.
- **Session integration:** restoring and saving follow R11; log entries include prompts (`▸`), responses, errors (`✖`), and system notices (`◯`).

**Edge cases**

- Submitting whitespace only does nothing.
- Multi-byte text editing and scrolling do not panic or split characters.
- Scrolling while a request runs keeps the anchor until Esc.
- Theme cycling wraps around.
- A stale result does not append to the log after cancellation.

**Acceptance criteria**

- Tests cover editing, cursor and window math, history navigation and deduplication, scrolling and follow, key handling, submission, stale-run handling, theme cycling, status text, and session integration.
- Tests live in `src/app.rs`, `src/tui.rs`, and `src/session.rs`.

## 4. Cross-cutting and non-functional requirements

- **No panics in library behavior:** no `unwrap` or `expect` outside tests. Malformed input, IO failures, network failures, invalid JSON, and cancellation return errors.
- **Async hygiene:** no blocking filesystem, network, or process IO in async code. Synchronous `std::env` reads and `current_dir` are permitted.
- **Cancellation:** long-running operations use a `CancellationToken`. Cancellation propagates through providers, agent steps, tool retries, tool execution, and shell child processes (killed, not orphaned).
- **Theming:** all colors are defined only in `src/theme.rs`; UI code uses semantic theme roles.
- **Bounds:** agent step limit 40; argument retries 3; input 512 characters; history 64 messages; prompt history 100 per profile; log 10,000 lines; tool output 64 KiB per stream; headless run timeout 300 seconds; per-request HTTP timeout default 120 seconds.
- **Testing:** the test suite is offline (local mock HTTP servers and SSE fixtures, no external credentials). Definition of done is `cargo test` green. At the time of writing there are 137 tests: 131 unit tests and 6 binary acceptance tests.
- **Portability:** Linux, macOS, and Windows are supported; the shell tool selects `sh -c` or `cmd /C`; TLS uses rustls (no system OpenSSL requirement).

## 5. Known limitations

1. **`bash` is not an OS sandbox.** The workspace guard covers `read`, `write`, and `list` only; shell commands can access paths outside the workspace. Use a container or VM for untrusted tasks (ADR 0001).
2. **Streaming is provider-level.** SSE chunks are reassembled into complete text or tool calls per agent step before the TUI renders them; the TUI does not show tokens live.
3. **One session per workspace.** Conversations are keyed by workspace path only; switching profile or model continues the same session with a notification (ADR 0002).
4. **Credentials are plain configuration.** API keys and OAuth secrets are read from files, environment, or CLI flags without encryption or secret storage; there is no interactive login flow.
5. **No OS keychain integration or multi-session UI.** Only one session per workspace is loaded and saved.

## 6. Traceability

| Requirement | Implementation | Test location |
|-------------|----------------|---------------|
| R1 GigaChat OAuth + SSE | `src/provider.rs` | `src/provider.rs` |
| R2 Agent loop | `src/agent.rs` | `src/agent.rs` |
| R3 Argument retry | `src/agent.rs`, `src/tools.rs` | `src/agent.rs` |
| R4 Workspace guard | `src/tools.rs` | `src/tools.rs` |
| R5 Step limit | `src/agent.rs` | `src/agent.rs` |
| R6 Tools | `src/tools.rs` | `src/tools.rs` |
| R7 TUI frame and restore | `src/tui.rs`, `src/theme.rs`, `src/app.rs` | `src/tui.rs`, `src/app.rs` |
| R8 Headless CLI | `src/main.rs`, `src/headless.rs` | `src/main.rs` (unit + binary), `src/headless.rs` |
| R9 OpenAI-compatible provider | `src/openai.rs`, `src/provider.rs` | `src/openai.rs` |
| R10 Configuration | `src/config.rs` | `src/config.rs` |
| R11 Sessions | `src/session.rs`, `src/app.rs` | `src/session.rs`, `src/app.rs` |
| R12 TUI interaction | `src/app.rs`, `src/tui.rs` | `src/app.rs`, `src/tui.rs` |
