//! fai — headless entry point (R8): JSON в stdout, коды возврата 0 / 1 / 3.
//!
//! Минимальная точка входа: реальный цикл живёт в `fai::Agent` (R2/R3/R5),
//! инструменты — в `fai::Tools`/конкретных тулах (R4/R6). Здесь только
//! связываем крейт с bin, чтобы публичный API собирался без dead_code
//! предупреждений; headless-цикл (R8) поверх этих же API добавляется позже.

use fai::{BashTool, ListTool, ReadTool, Tools, WriteTool};

fn main() {
    // Тулы (R6) с песочницей workspace (R4).
    let tools = Tools::new(std::env::temp_dir());
    let _read: ReadTool = ReadTool::new(std::env::temp_dir());
    let _write: WriteTool = WriteTool::new(std::env::temp_dir());
    let _list: ListTool = ListTool::new(std::env::temp_dir());
    let _bash: BashTool = BashTool::new(std::env::temp_dir());

    // Публичные имена и свободные конструкторы (R6).
    let _ = fai::TOOL_NAMES;
    let _ = fai::toolset(std::env::temp_dir());
    let _ = fai::tools(std::env::temp_dir());
    let _ = fai::is_within(std::env::temp_dir().as_path(), "a.txt");
    let _ = fai::check_path(std::env::temp_dir().as_path(), "a.txt");
    let _ = fai::resolve_path(std::env::temp_dir().as_path(), "a.txt");
    let _ = fai::sandbox_path(std::env::temp_dir().as_path(), "a.txt");
    let _ = fai::REFUSED_OUTSIDE;
    let _ = fai::REFUSED_SYMLINK;
    let _ = fai::SANDBOX_REFUSED;
    let _ = fai::TOOLS;
    let _ = fai::AVAILABLE_TOOLS;
    let _ = fai::MAX_AGENT_STEPS;
    let _ = fai::MAX_ARGUMENT_RETRIES;
    let _ = tools.workspace();
    let _ = fai::Agent::new;
}
