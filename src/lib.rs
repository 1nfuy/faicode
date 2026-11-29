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
    BashTool, FilesystemTools, FsTools, ListTool, ReadTool, REFUSED_OUTSIDE, REFUSED_SYMLINK, ToolError,
    Toolset, Tools, WorkspaceTools, WriteTool, is_within, resolve_within, toolset, tools,
};
