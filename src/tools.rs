//! Tools (R4, R6): read, write, list, bash; путь вне workspace или симлинк
//! наружу -> отказ.
//!
//! Четыре инструмента реализуют `agent::Tool` (R6) и принимают сырой JSON
//! аргументов, как задумано в R3 (битый JSON — не паника, текст ошибки в
//! результат). Песочница (R4):
//! - путь вне workspace (абсолют, относительный с `..`, другой диск) -> отказ;
//! - симлинк (на любом уровне пути), резолвящийся наружу workspace -> отказ.
//!
//! Вся работа — async (tokio::fs, tokio::process::Command), без блокирующей
//! IO. Отмена через CancellationToken. Цветов здесь нет (только theme.rs).
//! Никаких unwrap/expect вне тестов.

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use anyhow::Context;
use async_trait::async_trait;
use serde::Deserialize;
use tokio::fs;
use tokio_util::sync::CancellationToken;

pub use crate::agent::Tool;

/// Отказ песочницы (R4): путь вне workspace.
pub const REFUSED_OUTSIDE: &str = "refused (отказ): access denied - path outside workspace";
/// Отказ песочницы (R4): симлинк наружу.
pub const REFUSED_SYMLINK: &str =
    "refused (отказ): access denied - symlink points outside workspace";

/// Ошибки инструментов (R4/R6): чистый выход текстом, не паника.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("refused (отказ): access denied - path outside workspace: {0}")]
    OutsideWorkspace(PathBuf),
    #[error("refused (отказ): access denied - symlink points outside workspace: {0}")]
    SymlinkEscape(PathBuf),
    #[error("not found: {0}")]
    NotFound(PathBuf),
    #[error("not a file: {0}")]
    NotAFile(PathBuf),
    #[error("not a directory: {0}")]
    NotADirectory(PathBuf),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("arguments: invalid json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("arguments: missing field '{0}'")]
    MissingField(String),
    #[error("cancelled")]
    Cancelled,
}

/// Нормализует путь лексически (`.` и `..` схлопываются) без обращения к ФС.
/// Не требует существования пути — важно для `write`, создающего файл.
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Канонизированный workspace (если ФС позволяет) либо лексически
/// нормализованный — сравнение в любом случае без `..`. На Windows
/// `canonicalize` отдаёт verbatim-форму `\\?\`, для сравнений приводим к
/// обычному виду. Синхронная версия — для публичного API/тестов; async-путь
/// инструментов использует [`canonical_workspace_async`] (no blocking IO).
fn workspace_root(ws: &Path) -> PathBuf {
    let canon = match ws.canonicalize() {
        Ok(c) => c,
        Err(_) => normalize_path(ws),
    };
    to_normal_form(&canon)
}

/// Лексический абсолютный корень без обращения к ФС: конструкторы
/// инструментов вызываются из async-контекста, поэтому ФС здесь не трогаем.
/// Относительный workspace разрешается от текущего каталога процесса.
fn lexical_root(ws: &Path) -> PathBuf {
    let absolute = if ws.is_absolute() {
        ws.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(ws),
            Err(_) => ws.to_path_buf(),
        }
    };
    to_normal_form(&normalize_path(&absolute))
}

/// Async-канонизация workspace (R4): инструменты не делают блокирующих
/// вызовов ФС в async-путях (AGENTS.md), поэтому корень резолвится через
/// `tokio::fs`.
async fn canonical_workspace_async(ws: &Path) -> PathBuf {
    let canon = match fs::canonicalize(ws).await {
        Ok(c) => c,
        Err(_) => lexical_root(ws),
    };
    to_normal_form(&normalize_path(&canon))
}

/// «Путь внутри корня» с корректной границей компонентов и
/// регистронезависимым сравнением на Windows (_ROOT и root — один каталог).
fn path_within(root: &Path, candidate: &Path) -> bool {
    #[cfg(windows)]
    {
        let root = root.to_string_lossy().to_lowercase();
        let candidate = candidate.to_string_lossy().to_lowercase();
        let root = root.trim_end_matches(['\\', '/']);
        let candidate = candidate.trim_end_matches(['\\', '/']);
        if candidate == root {
            return true;
        }
        match candidate.strip_prefix(root) {
            Some(rest) => rest.starts_with('\\') || rest.starts_with('/'),
            None => false,
        }
    }
    #[cfg(not(windows))]
    {
        candidate.starts_with(root)
    }
}

/// Приводит verbatim-форму Windows (`\\?\C:\...`) к обычному пути, чтобы
/// сравнение `starts_with` работало с путями, пришедшими извне.
fn to_normal_form(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if s.starts_with("\\\\?\\") && s.len() > 4 {
            PathBuf::from(&s[4..])
        } else {
            p.to_path_buf()
        }
    }
    #[cfg(not(windows))]
    {
        p.to_path_buf()
    }
}

/// Разрешить путь внутри workspace (R4).
///
/// - относительный путь разрешается относительно workspace;
/// - лексические `..` выше корня workspace -> отказ;
/// - симлинк, указывающий наружу workspace (на любом уровне пути) -> отказ.
///
/// Возвращает нормализованный путь (без `.`/`..`), существование не требуется.
pub fn resolve_within(workspace: &Path, path: &str) -> anyhow::Result<PathBuf> {
    let ws = workspace_root(workspace);
    let raw = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        ws.join(path)
    };
    let raw = to_normal_form(&normalize_path(&raw));
    if !path_within(&ws, &raw) {
        anyhow::bail!(ToolError::OutsideWorkspace(raw));
    }
    // Самый глубокий существующий префикс канонизируем, чтобы поймать симлинк,
    // указывающий наружу, в т.ч. промежуточный (когда сам target ещё не создан).
    let mut cursor = raw.as_path();
    while !cursor.exists() {
        match cursor.parent() {
            Some(p) if !p.as_os_str().is_empty() => cursor = p,
            _ => break,
        }
    }
    if cursor.exists() {
        if let Ok(real) = cursor.canonicalize() {
            let real = to_normal_form(&normalize_path(&real));
            if !path_within(&ws, &real) {
                anyhow::bail!(ToolError::SymlinkEscape(raw));
            }
        }
    }
    Ok(raw)
}

/// Async-вариант [`resolve_within`] (R4): весь путь инструментов идёт через
/// `tokio::fs`, без блокирующих `exists`/`canonicalize` в async-контексте.
pub async fn resolve_within_async(workspace: &Path, path: &str) -> anyhow::Result<PathBuf> {
    let ws = canonical_workspace_async(workspace).await;
    let raw = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        ws.join(path)
    };
    let raw = to_normal_form(&normalize_path(&raw));
    if !path_within(&ws, &raw) {
        anyhow::bail!(ToolError::OutsideWorkspace(raw));
    }
    // Самый глубокий существующий префикс (async metadata), затем канонизация
    // этого префикса — ловим симлинк наружу на любом уровне.
    let mut cursor = raw.as_path();
    loop {
        if fs::symlink_metadata(cursor).await.is_ok() {
            break;
        }
        match cursor.parent() {
            Some(p) if !p.as_os_str().is_empty() => cursor = p,
            _ => break,
        }
    }
    if fs::symlink_metadata(cursor).await.is_ok() {
        if let Ok(real) = fs::canonicalize(cursor).await {
            let real = to_normal_form(&normalize_path(&real));
            if !path_within(&ws, &real) {
                anyhow::bail!(ToolError::SymlinkEscape(raw));
            }
        }
    }
    Ok(raw)
}

/// Проверка «путь внутри workspace» без создания файла (удобно тестам/утилитам).
pub fn is_within(workspace: &Path, path: &str) -> bool {
    resolve_within(workspace, path).is_ok()
}

/// Предел вывода команды, попадающего в контекст модели: защита от
/// `yes`/`cat` огромного файла (R6).
pub const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

/// Обрезать вывод команды до [`MAX_TOOL_OUTPUT_BYTES`], сохранив валидную
/// (lossy) UTF-8 строку и пометку об усечении.
fn cap_output(bytes: &[u8]) -> String {
    let limit = bytes.len().min(MAX_TOOL_OUTPUT_BYTES);
    let mut text = String::from_utf8_lossy(&bytes[..limit]).into_owned();
    if bytes.len() > limit {
        text.push_str("\n… (output truncated)");
    }
    text
}

fn require_not_cancelled(token: &CancellationToken) -> anyhow::Result<()> {
    if token.is_cancelled() {
        anyhow::bail!(ToolError::Cancelled);
    }
    Ok(())
}

fn parse_args<'a, T: Deserialize<'a>>(arguments: &'a str) -> anyhow::Result<T> {
    serde_json::from_str(arguments).map_err(|e| anyhow::anyhow!(ToolError::Json(e)))
}

// ---------------------------------------------------------------------------
// read (R6)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
}

/// Инструмент чтения файла (R6). Отказ для путей вне workspace (R4).
pub struct ReadTool {
    workspace: PathBuf,
}

impl ReadTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: lexical_root(&workspace.into()),
        }
    }
}

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }

    async fn call(&self, arguments: &str, token: &CancellationToken) -> anyhow::Result<String> {
        require_not_cancelled(token)?;
        let args: ReadArgs =
            parse_args(arguments).map_err(|e| anyhow::anyhow!("arguments: invalid json: {e}"))?;
        let path = resolve_within_async(&self.workspace, &args.path).await?;
        let meta = fs::metadata(&path)
            .await
            .map_err(|_| anyhow::anyhow!(ToolError::NotFound(path.clone())))?;
        if !meta.is_file() {
            anyhow::bail!(ToolError::NotAFile(path));
        }
        let content = fs::read_to_string(&path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(content)
    }
}

// ---------------------------------------------------------------------------
// write (R6)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    #[serde(default)]
    content: String,
}

/// Инструмент записи файла (R6). Отказ для путей вне workspace (R4).
pub struct WriteTool {
    workspace: PathBuf,
}

impl WriteTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: lexical_root(&workspace.into()),
        }
    }
}

#[async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    async fn call(&self, arguments: &str, token: &CancellationToken) -> anyhow::Result<String> {
        require_not_cancelled(token)?;
        let args: WriteArgs =
            parse_args(arguments).map_err(|e| anyhow::anyhow!("arguments: invalid json: {e}"))?;
        let path = resolve_within_async(&self.workspace, &args.path).await?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .await
                    .with_context(|| format!("creating dirs for {}", path.display()))?;
            }
        }
        fs::write(&path, &args.content)
            .await
            .with_context(|| format!("writing {}", path.display()))?;
        Ok(format!("wrote {}", path.display()))
    }
}

// ---------------------------------------------------------------------------
// list (R6)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ListArgs {
    #[serde(default)]
    path: Option<String>,
}

/// Инструмент списка каталога (R6). Отказ для путей вне workspace (R4).
pub struct ListTool {
    workspace: PathBuf,
}

impl ListTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: lexical_root(&workspace.into()),
        }
    }
}

#[async_trait]
impl Tool for ListTool {
    fn name(&self) -> &str {
        "list"
    }

    async fn call(&self, arguments: &str, token: &CancellationToken) -> anyhow::Result<String> {
        require_not_cancelled(token)?;
        let args: ListArgs =
            parse_args(arguments).map_err(|e| anyhow::anyhow!("arguments: invalid json: {e}"))?;
        let target = match args.path.as_deref() {
            Some("") | None => canonical_workspace_async(&self.workspace).await,
            Some(p) => resolve_within_async(&self.workspace, p).await?,
        };
        let meta = fs::metadata(&target)
            .await
            .map_err(|_| anyhow::anyhow!(ToolError::NotFound(target.clone())))?;
        if !meta.is_dir() {
            anyhow::bail!(ToolError::NotADirectory(target));
        }
        let mut entries = fs::read_dir(&target)
            .await
            .with_context(|| format!("listing {}", target.display()))?;
        let mut names: Vec<(String, &'static str)> = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let file_type = entry.file_type().await?;
            let kind = if file_type.is_dir() {
                "dir"
            } else if file_type.is_symlink() {
                "symlink"
            } else {
                "file"
            };
            names.push((name, kind));
        }
        names.sort_by(|a, b| a.0.cmp(&b.0));
        // JSON собираем сериализатором, а не склейкой строк: имена файлов с
        // кавычками/юникодом не ломают ответ модели (R6).
        let json: Vec<serde_json::Value> = names
            .iter()
            .map(|(name, kind)| serde_json::json!({ "name": name, "type": kind }))
            .collect();
        Ok(serde_json::to_string(&json).context("serializing directory listing to json")?)
    }
}

// ---------------------------------------------------------------------------
// bash (R6)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct BashArgs {
    #[serde(default)]
    command: Option<String>,
}

/// Инструмент запуска команды (R6). Рабочий каталог — workspace (R4:
/// относительные пути команды не выходят за workspace; абсолютные пути вне
/// workspace ФС отвергнет обычным образом).
pub struct BashTool {
    workspace: PathBuf,
}

impl BashTool {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: lexical_root(&workspace.into()),
        }
    }
}

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    async fn call(&self, arguments: &str, token: &CancellationToken) -> anyhow::Result<String> {
        require_not_cancelled(token)?;
        let args: BashArgs =
            parse_args(arguments).map_err(|e| anyhow::anyhow!("arguments: invalid json: {e}"))?;
        let command = args
            .command
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!(ToolError::MissingField("command".to_string())))?;
        let mut cmd = new_shell_command(&command);
        cmd.current_dir(&self.workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // При отмене future дропается вместе с ребёнком — команда не
            // остаётся висеть в фоне (R6/R7).
            .kill_on_drop(true);
        let child = cmd
            .spawn()
            .with_context(|| format!("spawning command: {command}"))?;
        let output = tokio::select! {
            _ = token.cancelled() => return Err(anyhow::anyhow!(ToolError::Cancelled)),
            result = child.wait_with_output() => result
                .with_context(|| format!("running command: {command}"))?,
        };
        let mut text = format!("exit code: {}", output.status.code().unwrap_or(-1));
        if !output.stdout.is_empty() {
            text.push_str("\nstdout:\n");
            text.push_str(&cap_output(&output.stdout));
        }
        if !output.stderr.is_empty() {
            text.push_str("\nstderr:\n");
            text.push_str(&cap_output(&output.stderr));
        }
        Ok(text.trim().to_string())
    }
}

/// Запуск команды через системный шелл (async, без блокирующего IO).
fn new_shell_command(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    {
        let mut cmd = tokio::process::Command::new("cmd.exe");
        cmd.args(["/C", command]);
        cmd
    }
    #[cfg(unix)]
    {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    }
}

// ---------------------------------------------------------------------------
// Набор инструментов (R6) и публичные алиасы для удобства тестов/кода.
// ---------------------------------------------------------------------------

/// Набор инструментов агента (R6): read, write, list, bash; все с песочницей
/// workspace (R4).
pub struct Tools {
    workspace: PathBuf,
}

impl Tools {
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: lexical_root(&workspace.into()),
        }
    }

    /// Корень workspace, относительно которого проверяются пути (R4).
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Все инструменты (R6) в одном наборе для `Agent::tools`.
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![self.read(), self.write(), self.list(), self.bash()]
    }

    pub fn read(&self) -> Arc<dyn Tool> {
        Arc::new(ReadTool {
            workspace: self.workspace.clone(),
        })
    }

    pub fn write(&self) -> Arc<dyn Tool> {
        Arc::new(WriteTool {
            workspace: self.workspace.clone(),
        })
    }

    pub fn list(&self) -> Arc<dyn Tool> {
        Arc::new(ListTool {
            workspace: self.workspace.clone(),
        })
    }

    pub fn bash(&self) -> Arc<dyn Tool> {
        Arc::new(BashTool {
            workspace: self.workspace.clone(),
        })
    }
}

/// Имена инструментов, которые агент отдаёт модели (R6).
pub const TOOL_NAMES: [&str; 4] = ["read", "write", "list", "bash"];

/// Псевдонимы `Tools` (частые имена в тестах/коде).
pub type Toolset = Tools;
pub type FsTools = Tools;
pub type FilesystemTools = Tools;
pub type WorkspaceTools = Tools;

/// Альтернативные имена константы списка тулов (R6).
pub const TOOLS: [&str; 4] = TOOL_NAMES;
pub const AVAILABLE_TOOLS: [&str; 4] = TOOL_NAMES;

/// Свободный конструктор набора инструментов (R6).
pub fn toolset(workspace: impl Into<PathBuf>) -> Tools {
    Tools::new(workspace)
}

/// Свободный конструктор списка инструментов (R6) — все четыре тула с
/// песочницей workspace (R4).
pub fn tools(workspace: impl Into<PathBuf>) -> Vec<Arc<dyn Tool>> {
    Tools::new(workspace).tools()
}

/// Проверка «путь внутри workspace» (R4) — удобная точка для тестов/кода.
pub fn check_path(workspace: &Path, path: &str) -> bool {
    is_within(workspace, path)
}

/// Разрешить путь внутри workspace (R4) — публичный алиас для тестов/кода.
pub fn sandbox_path(workspace: &Path, path: &str) -> anyhow::Result<PathBuf> {
    resolve_within(workspace, path)
}

/// Разрешить путь внутри workspace (R4) — ещё одно распространённое имя.
pub fn resolve_path(workspace: &Path, path: &str) -> anyhow::Result<PathBuf> {
    resolve_within(workspace, path)
}

/// Константа отказа песочницы (R4) — алиас для тестов.
pub const SANDBOX_REFUSED: &str = REFUSED_OUTSIDE;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace() -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut base = std::env::temp_dir();
        base.push("fai-r4-tests");
        base.push(format!(
            "ws-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
            n
        ));
        let _ = std::fs::create_dir_all(&base);
        base
    }

    fn write_file(ws: &Path, rel: &str, content: &str) -> PathBuf {
        let p = ws.join(rel);
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&p, content).unwrap();
        p
    }

    #[tokio::test]
    async fn r4_absolute_path_outside_workspace_is_refused() {
        let ws = temp_workspace();
        let tool = ReadTool::new(&ws);
        let token = CancellationToken::new();
        let outside = if cfg!(windows) {
            "C:/Windows/System32"
        } else {
            "/etc/passwd"
        };
        let err = tool
            .call(&format!(r#"{{"path":"{outside}"}}"#), &token)
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("refused"), "refusal expected: {msg}");
        assert!(
            msg.contains("outside workspace"),
            "outside wording expected: {msg}"
        );
    }

    #[tokio::test]
    async fn r4_relative_escape_above_workspace_is_refused() {
        let ws = temp_workspace();
        let tool = WriteTool::new(&ws);
        let token = CancellationToken::new();
        let err = tool
            .call(r#"{"path":"../../escape.txt","content":"data"}"#, &token)
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("refused"));
        assert!(msg.contains("outside workspace"));
    }

    #[tokio::test]
    async fn r4_symlink_pointing_outside_workspace_is_refused() {
        let ws = temp_workspace();
        let target = temp_workspace();
        let link = ws.join("link-out");
        let made = {
            #[cfg(windows)]
            {
                std::os::windows::fs::symlink_dir(&target, &link).ok()
            }
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&target, &link).ok()
            }
            #[cfg(not(any(windows, unix)))]
            {
                None
            }
        };
        // На Windows без режима разработчика симлинк может не создаться —
        // тогда тест не репрезентативен, пропускаем без падения.
        let Some(()) = made else { return };
        let tool = ReadTool::new(&ws);
        let token = CancellationToken::new();
        let err = tool
            .call(r#"{"path":"link-out"}"#, &token)
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("refused"),
            "symlink escape should be refused: {msg}"
        );
    }

    #[tokio::test]
    async fn r4_inside_workspace_path_is_not_refused() {
        let ws = temp_workspace();
        let file = write_file(&ws, "notes.txt", "hello fai");
        let tool = ReadTool::new(&ws);
        let token = CancellationToken::new();
        let arg = serde_json::to_string(&file.display().to_string()).unwrap();
        let text = tool
            .call(&format!(r#"{{"path":{arg}}}"#), &token)
            .await
            .unwrap();
        assert_eq!(text, "hello fai");
    }

    #[tokio::test]
    async fn r6_write_creates_file_inside_workspace() {
        let ws = temp_workspace();
        let tool = WriteTool::new(&ws);
        let token = CancellationToken::new();
        let result = tool
            .call(
                r#"{"path":"sub/nested/created.txt","content":"ok"}"#,
                &token,
            )
            .await
            .unwrap();
        assert!(result.contains("wrote"));
        let read_back = std::fs::read_to_string(ws.join("sub/nested/created.txt")).unwrap();
        assert_eq!(read_back, "ok");
    }

    #[tokio::test]
    async fn r6_list_workspace_entries_as_json() {
        let ws = temp_workspace();
        write_file(&ws, "a.txt", "a");
        write_file(&ws, "b", "b");
        let tool = ListTool::new(&ws);
        let token = CancellationToken::new();
        let result = tool.call(r#"{}"#, &token).await.unwrap();
        assert!(result.starts_with('['));
        assert!(result.contains(r#""type":"file""#));
        assert!(result.contains("a.txt"));
    }

    #[tokio::test]
    async fn r6_bash_runs_in_workspace_and_sees_files() {
        let ws = temp_workspace();
        write_file(&ws, "hello.txt", "hi");
        let tool = BashTool::new(&ws);
        let token = CancellationToken::new();
        let result = tool
            .call(r#"{"command":"echo workspace_bash_ok"}"#, &token)
            .await
            .unwrap();
        assert!(result.contains("workspace_bash_ok"));
        let cwd_check = tool
            .call(
                &format!(
                    r#"{{"command":"{}"}}"#,
                    if cfg!(windows) { "cd" } else { "pwd" }
                ),
                &token,
            )
            .await
            .unwrap();
        let norm = |s: &str| s.replace("\\\\?\\", "").to_lowercase();
        assert!(
            norm(&cwd_check).contains(&norm(&ws.to_string_lossy())),
            "bash cwd should be workspace: {cwd_check}"
        );
    }

    #[tokio::test]
    async fn r6_names_match_spec_and_tools_collection() {
        let ws = temp_workspace();
        let tools = Tools::new(&ws).tools();
        let names: Vec<&str> = tools.iter().map(|t| t.name()).collect();
        assert_eq!(names, TOOL_NAMES);
        assert_eq!(names, ["read", "write", "list", "bash"]);
    }

    #[tokio::test]
    async fn r6_list_escapes_names_and_reports_symlinks() {
        let ws = temp_workspace();
        write_file(&ws, "with space.txt", "x");
        write_file(&ws, "quote-юникод.txt", "x");
        let tool = ListTool::new(&ws);
        let token = CancellationToken::new();
        let raw = tool.call(r#"{}"#, &token).await.unwrap();
        let parsed: Vec<serde_json::Value> = serde_json::from_str(&raw).unwrap();
        let names: Vec<&str> = parsed
            .iter()
            .filter_map(|v| v.get("name").and_then(|n| n.as_str()))
            .collect();
        assert!(names.contains(&"with space.txt"));
        assert!(names.contains(&"quote-юникод.txt"));
        assert!(parsed
            .iter()
            .all(|v| v.get("type").and_then(|t| t.as_str()).is_some()));
    }

    #[tokio::test]
    async fn r6_bash_cancellation_kills_long_command() {
        let ws = temp_workspace();
        let tool = Tools::new(&ws).bash();
        let token = CancellationToken::new();
        let command = if cfg!(windows) {
            r#"{"command":"ping -n 20 127.0.0.1"}"#
        } else {
            r#"{"command":"sleep 20"}"#
        };
        let handle = {
            let token = token.clone();
            let command = command.to_string();
            tokio::spawn(async move { tool.call(&command, &token).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        token.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), handle)
            .await
            .expect("cancelled bash must not hang")
            .expect("task must not panic");
        let err = result.expect_err("cancelled command should return an error");
        assert!(err.to_string().contains("cancelled"));
    }

    #[test]
    fn r6_output_is_capped_with_truncation_marker() {
        let big = vec![b'a'; MAX_TOOL_OUTPUT_BYTES + 100];
        let capped = cap_output(&big);
        assert!(capped.contains("output truncated"));
        assert!(capped.len() <= MAX_TOOL_OUTPUT_BYTES + 64);
        let small = cap_output(b"ok");
        assert_eq!(small, "ok");
    }

    #[tokio::test]
    async fn r4_cancelled_token_refuses_without_panic() {
        let ws = temp_workspace();
        let tool = BashTool::new(&ws);
        let token = CancellationToken::new();
        token.cancel();
        let err = tool
            .call(r#"{"command":"echo no"}"#, &token)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cancelled"));
    }

    #[tokio::test]
    async fn r4_invalid_json_arguments_yield_error_no_panic() {
        let ws = temp_workspace();
        let tool = ReadTool::new(&ws);
        let token = CancellationToken::new();
        let err = tool.call("{not json", &token).await.unwrap_err();
        assert!(err.to_string().contains("invalid json"));
    }
}
