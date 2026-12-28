//! faicode — agent loop (R2/R3/R5), GigaChat provider (R1), tools (R4/R6),
//! TUI (R7), headless mode (R8). One crate, no workspace.

pub mod agent;
pub mod app;
pub mod config;
pub mod headless;
pub mod openai;
pub mod provider;
pub mod session;
pub mod theme;
pub mod tools;
/// TUI (R7): three zones (log / input / status), Rounded borders, colors from
/// theme, Ctrl-C restores the terminal.
pub mod tui;

/// Core TUI types (R7) at the crate root — a convenient entry point for tests
/// and headless code.
pub use tui::{
    check_cancel, check_cancellation, ctrl_c_cancels, dark_theme, draw, draw_entries,
    entries_visual_line_count, entry_visual_line_count, handle_ctrl_c, handle_event, input_cursor,
    input_window, is_ctrl_c, layout, on_ctrl_c, parse_color, restore_on_ctrl_c, restore_terminal,
    rounded, rounded_glyphs, run, split, split_log_status_input, terminal, theme, three_zones,
    visual_line_count, wrap_log_line, zone_block, zone_inner, zone_rect, zones, zones_array,
    BorderSet, Color, Constraint, Direction, Event, Frame, KeyCode, KeyEventKind, KeyModifiers,
    Layout, Line, LogEntry, Margin, Modifier, Paragraph, Rect, Span, Style,
    Terminal as TuiTerminal, Text, Theme, Wrap, Zone, Zones, BORDER_KIND, INPUT_PLACEHOLDER,
    MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH, ROUNDED, ROUNDED_BORDERS, ROUNDED_GLYPHS,
    ZONE_BORDERED_HEIGHT,
};

/// Core tools types (R4/R6) at the crate root — a convenient entry point for
/// tests and headless code (R8).
pub use tools::{
    check_path, is_within, resolve_path, resolve_within, resolve_within_async, sandbox_path, tools,
    toolset, BashTool, FilesystemTools, FsTools, ListTool, ReadTool, ToolError, Tools, Toolset,
    WorkspaceTools, WriteTool, AVAILABLE_TOOLS, MAX_TOOL_OUTPUT_BYTES, REFUSED_OUTSIDE,
    REFUSED_SYMLINK, SANDBOX_REFUSED, TOOLS, TOOL_NAMES,
};

/// Agent loop and its public types (R2/R3/R5) — a convenient entry point for
/// tests and headless code (R8).
pub use agent::{
    Agent, AgentError, AgentEvent, Message, Model, StepOutput, StepResponse, ToolCall, ToolResult,
    MAX_AGENT_STEPS, MAX_ARGUMENT_RETRIES,
};

/// Headless mode (R8): `run_headless` drives the loop and returns a JSON line
/// for stdout plus an exit code 0 / 1 / 3; `format_headless_error` is the shared
/// JSON serializer for stdout errors (`{"error":"..."}`).
pub use headless::{format_headless_error, run_headless, HeadlessOutput};

/// TUI application (R7 + live agent): `run_app` starts the TUI loop with an
/// agent request on the provider from the config; `Config` holds the provider
/// settings (env/file/CLI, see `config`).
pub use app::run_app;
pub use config::{
    list_profiles, normalize_profile_name, CliOverrides, Config, FileLayer, PROFILE_KEYS,
};
pub use session::{
    load_session, save_session, session_file, sessions_dir, workspace_key, SavedSession, Session,
    MAX_HISTORY_MESSAGES, SESSION_SEPARATOR, SESSION_VERSION,
};

/// Providers: GigaChat (R1) by default, plus any OpenAI-compatible
/// chat/completions endpoint via `build_model` / `OpenAiProvider`.
pub use openai::{OpenAiError, OpenAiProvider};
pub use provider::{
    build_model, GigaChatProvider, ProviderError, Result as ProviderResult, SseStream,
};
