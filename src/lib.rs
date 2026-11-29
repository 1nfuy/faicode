//! faicode — агентский цикл (R2/R3/R5), провайдер GigaChat (R1), инструменты
//! (R4/R6), TUI (R7), headless-режим (R8). Один крейт, без workspace.

pub mod agent;
pub mod app;
pub mod config;
pub mod headless;
pub mod provider;
pub mod session;
pub mod theme;
pub mod tools;
/// TUI (R7): три зоны (лог / ввод / статус), Rounded-рамки, цвета из theme,
/// Ctrl-C восстанавливает терминал.
pub mod tui;

/// Основные типы TUI (R7) в корне крейта — удобная точка входа для тестов
/// и headless-кода.
pub use tui::{
    check_cancel, check_cancellation, ctrl_c_cancels, dark_theme, draw, handle_ctrl_c,
    handle_event, is_ctrl_c, layout, on_ctrl_c, parse_color, restore_on_ctrl_c, restore_terminal,
    rounded, rounded_glyphs, run, split, split_log_status_input, terminal, theme, three_zones,
    zone_block, zone_rect, zones, zones_array, BorderSet, Color, Constraint, Direction, Event,
    Frame, KeyCode, KeyEventKind, KeyModifiers, Layout, Line, Margin, Modifier, Paragraph, Rect,
    Span, Style, Terminal as TuiTerminal, Text, Theme, Zone, Zones, BORDER_KIND, ROUNDED,
    ROUNDED_BORDERS, ROUNDED_GLYPHS,
};

/// Основные типы инструментов (R4/R6) в корне крейта — удобная точка входа
/// для тестов и headless-кода (R8).
pub use tools::{
    check_path, is_within, resolve_path, resolve_within, sandbox_path, tools, toolset, BashTool,
    FilesystemTools, FsTools, ListTool, ReadTool, ToolError, Tools, Toolset, WorkspaceTools,
    WriteTool, AVAILABLE_TOOLS, REFUSED_OUTSIDE, REFUSED_SYMLINK, SANDBOX_REFUSED, TOOLS,
    TOOL_NAMES,
};

/// Агентский цикл и его публичные типы (R2/R3/R5) — удобная точка входа для
/// тестов и headless-кода (R8).
pub use agent::{
    Agent, AgentError, Message, Model, StepResponse, ToolCall, ToolResult, MAX_AGENT_STEPS,
    MAX_ARGUMENT_RETRIES,
};

/// Headless-режим (R8): `run_headless` гоняет цикл и отдаёт JSON-строку для
/// stdout плюс код возврата 0 / 1 / 3; `format_headless_error` — общий JSON
/// сериализатор ошибок stdout (`{"error":"..."}`).
pub use headless::{format_headless_error, run_headless, HeadlessOutput};

/// TUI-приложение (R7 + живой агент): `run_app` запускает TUI-цикл с
/// агентским запросом на провайдере из конфига; `Config` — настройки
/// провайдера (env/файл/CLI, см. `config`).
pub use app::run_app;
pub use config::Config;

/// Провайдер GigaChat (R1) и его типы — удобная точка входа для headless-кода.
pub use provider::{GigaChatProvider, ProviderError, Result as ProviderResult, SseStream};
