//! fai — агентский цикл (R2/R3/R5), провайдер GigaChat (R1), инструменты
//! (R4/R6), TUI (R7), headless-режим (R8). Один крейт, без workspace.

pub mod agent;
pub mod provider;
pub mod session;
pub mod theme;
pub mod tools;
pub mod tui;

/// Основные типы инструментов (R4/R6) в корне крейта — удобная точка входа
/// для тестов и headless-кода (R8).
pub use tools::{
    AVAILABLE_TOOLS, BashTool, FilesystemTools, FsTools, ListTool, ReadTool, REFUSED_OUTSIDE,
    REFUSED_SYMLINK, SANDBOX_REFUSED, TOOL_NAMES, TOOLS, ToolError, Toolset, Tools,
    WorkspaceTools, WriteTool, check_path, is_within, resolve_path, resolve_within, sandbox_path,
    toolset, tools,
};

/// Агентский цикл и его публичные типы (R2/R3/R5) — удобная точка входа для
/// тестов и headless-кода (R8).
pub use agent::{
    Agent, AgentError, MAX_AGENT_STEPS, MAX_ARGUMENT_RETRIES, Message, Model, StepResponse,
    ToolCall, ToolResult,
};

/// Провайдер GigaChat (R1) и его типы — удобная точка входа для headless-кода.
pub use provider::{GigaChatProvider, ProviderError, Result as ProviderResult, SseStream};
