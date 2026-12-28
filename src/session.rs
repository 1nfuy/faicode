//! Session (R2/R7): состояние диалога TUI и отмена через CancellationToken.
//!
//! Сессия хранит историю сообщений между запросами, чтобы TUI был настоящим
//! многоходовым диалогом: каждый следующий промпт уходит модели вместе с
//! предыдущими ходами (R2 «результат -> продолжение»). История ограничена
//! `MAX_HISTORY_MESSAGES`, чтобы долгая сессия не росла бесконечно и не
//! раздувала запрос; обрезаем с начала, но всегда оставляем целые ходы
//! (первым сообщением истории остаётся `user`, а не висячий `tool`).
//!
//! Отмена — снаружи, через [`CancellationToken`] агентского цикла; сессия
//! только хранит данные и ничего не блокирует.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::agent::Message;
use crate::tui::LogEntry;
use tokio_util::sync::CancellationToken;

/// Предел истории диалога (R2/R7): старые ходы отбрасываются, новые остаются.
pub const MAX_HISTORY_MESSAGES: usize = 64;

/// Версия формата файла сессии.
pub const SESSION_VERSION: u32 = 1;

/// Строка-разделитель между прошлым запуском и текущим логом.
pub const SESSION_SEPARATOR: &str = "── restored from previous session ──";

/// Сохранённая сессия рабочего каталога: контекст модели, лог TUI и история
/// промптов по профилям. Ключ файла — только workspace (один диалог на
/// каталог), профиль и модель записаны для информационного уведомления.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    /// Версия формата; чужую версию не загружаем.
    pub version: u32,
    /// Канонический путь workspace (он же определяет имя файла).
    pub workspace: String,
    /// Профиль последнего запуска (пусто — профиль не выбран).
    pub profile: String,
    /// Модель последнего запуска.
    pub model: String,
    /// Контекст модели (ограничен `MAX_HISTORY_MESSAGES`).
    #[serde(default)]
    pub messages: Vec<Message>,
    /// Записи лога TUI (строки старого формата читаются как `Legacy`).
    #[serde(default)]
    pub log: Vec<LogEntry>,
    /// История промптов по профилям (`Ctrl-P` / `Ctrl-N`).
    #[serde(default)]
    pub prompts: BTreeMap<String, Vec<String>>,
}

/// Каталог сессий: `$HOME/.fai/sessions` (`%USERPROFILE%` на Windows).
/// `None` — домашнего каталога нет, сохранение просто отключается.
pub fn sessions_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".fai").join("sessions"))
}

/// Стабильный ключ workspace (FNV-1a 64) — одинаковый между запусками.
pub fn workspace_key(workspace: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in workspace.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Путь к файлу сессии workspace внутри каталога сессий.
pub fn session_file(dir: &Path, workspace: &Path) -> PathBuf {
    dir.join(format!("{}.json", workspace_key(workspace)))
}

/// Загрузить сессию: нет файла, битый JSON или чужая версия — `None`
/// (стартуем с чистого листа), без паники.
pub async fn load_session(dir: &Path, workspace: &Path) -> Option<SavedSession> {
    let path = session_file(dir, workspace);
    let text = tokio::fs::read_to_string(&path).await.ok()?;
    let saved: SavedSession = serde_json::from_str(&text).ok()?;
    if saved.version != SESSION_VERSION {
        return None;
    }
    Some(saved)
}

/// Сохранить сессию атомарно: временный файл рядом + rename, чтобы обрыв
/// записи не оставил битый JSON. Последний записавший выигрывает.
pub async fn save_session(dir: &Path, saved: &SavedSession) -> Result<(), String> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("sessions dir {}: {e}", dir.display()))?;
    let path = session_file(dir, Path::new(&saved.workspace));
    let text = serde_json::to_string(saved).map_err(|e| format!("session json: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    tokio::fs::write(&tmp, text.as_bytes())
        .await
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|e| format!("rename {}: {e}", path.display()))
}

/// Диалог TUI (R7): история сообщений между запросами.
#[derive(Debug, Default, Clone)]
pub struct Session {
    messages: Vec<Message>,
}

impl Session {
    /// Пустая сессия.
    pub fn new() -> Self {
        Self::default()
    }

    /// История в порядке «старые -> новые».
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Копия истории для передачи в агентский таск (таск не должен трогать
    /// состояние UI, пока запрос не завершился успешно).
    pub fn snapshot(&self) -> Vec<Message> {
        self.messages.clone()
    }

    /// Сколько сообщений в истории.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// История пуста?
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Начать новый диалог.
    pub fn clear(&mut self) {
        self.messages.clear();
    }

    /// Восстановить диалог из сохранённой истории с теми же ограничениями
    /// (лимит сообщений и первый ход — `user`).
    pub fn restore(messages: Vec<Message>) -> Self {
        let mut session = Self::new();
        session.replace(messages);
        session
    }

    /// Сохранить историю успешного прогона (уже с ответом ассистента) и
    /// применить лимит: отбрасываем самые старые сообщения, но не оставляем
    /// в начале `assistant`/`tool` без соответствующего `user`.
    pub fn replace(&mut self, mut messages: Vec<Message>) {
        if messages.len() > MAX_HISTORY_MESSAGES {
            let cut = messages.len() - MAX_HISTORY_MESSAGES;
            messages.drain(..cut);
        }
        // Первый ход должен начинаться с пользователя: результат тула или
        // ответ ассистента без вопроса модели бессмысленны и ломают провайдера.
        if let Some(first_user) = messages.iter().position(|m| m.role == "user") {
            if first_user > 0 {
                messages.drain(..first_user);
            }
        } else {
            messages.clear();
        }
        self.messages = messages;
    }

    /// Дописать сообщение пользователя (локальный эхо-лог без прогона).
    pub fn push_user(&mut self, content: impl Into<String>) {
        self.messages.push(Message {
            role: "user".to_string(),
            content: content.into(),
        });
        self.enforce_limit();
    }

    /// Дописать ответ ассистента.
    pub fn push_assistant(&mut self, content: impl Into<String>) {
        self.messages.push(Message {
            role: "assistant".to_string(),
            content: content.into(),
        });
        self.enforce_limit();
    }

    fn enforce_limit(&mut self) {
        if self.messages.len() > MAX_HISTORY_MESSAGES {
            let cut = self.messages.len() - MAX_HISTORY_MESSAGES;
            self.messages.drain(..cut);
            if let Some(first_user) = self.messages.iter().position(|m| m.role == "user") {
                self.messages.drain(..first_user);
            }
        }
    }
}

/// Отменить текущий запрос сессии (R7): чистый `cancel` токена. Отдельная
/// функция, чтобы вызывающий код не держал токен в нескольких местах.
pub fn cancel(token: &CancellationToken) {
    token.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, content: &str) -> Message {
        Message {
            role: role.to_string(),
            content: content.to_string(),
        }
    }

    #[test]
    fn session_starts_empty_and_push_keeps_order() {
        let mut s = Session::new();
        assert!(s.is_empty());
        s.push_user("hello");
        s.push_assistant("hi");
        assert_eq!(s.len(), 2);
        assert_eq!(s.messages()[0].role, "user");
        assert_eq!(s.messages()[1].role, "assistant");
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn session_replace_trims_oldest_and_keeps_whole_turn() {
        let mut s = Session::new();
        let mut history = Vec::new();
        for i in 0..(MAX_HISTORY_MESSAGES) {
            history.push(msg(
                if i % 2 == 0 { "user" } else { "assistant" },
                &format!("m{i}"),
            ));
        }
        history.push(msg("tool", "orphan"));
        s.replace(history);
        assert!(s.len() <= MAX_HISTORY_MESSAGES);
        assert_eq!(s.messages()[0].role, "user");
        // Последние (новые) сообщения сохраняются.
        assert!(s
            .messages()
            .iter()
            .any(|m| m.content == format!("m{}", MAX_HISTORY_MESSAGES - 1)));
    }

    #[test]
    fn session_replace_without_user_message_clears() {
        let mut s = Session::new();
        s.replace(vec![msg("assistant", "orphan"), msg("tool", "orphan")]);
        assert!(s.is_empty());
    }

    #[test]
    fn session_snapshot_is_independent_copy() {
        let mut s = Session::new();
        s.push_user("q");
        let mut snap = s.snapshot();
        snap.push(msg("assistant", "extra"));
        assert_eq!(s.len(), 1);
        assert_eq!(snap.len(), 2);
    }

    #[test]
    fn session_cancel_cancels_token() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        cancel(&token);
        assert!(token.is_cancelled());
    }

    #[test]
    fn workspace_key_is_stable_and_distinguishes_paths() {
        let a = workspace_key(Path::new("C:\\work\\alpha"));
        let b = workspace_key(Path::new("C:\\work\\alpha"));
        let c = workspace_key(Path::new("C:\\work\\beta"));
        assert_eq!(a, b, "ключ стабилен между запусками");
        assert_ne!(a, c, "разные каталоги — разные файлы");
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    #[test]
    fn restore_applies_the_same_history_limit() {
        let mut messages = Vec::new();
        for i in 0..(MAX_HISTORY_MESSAGES + 10) {
            messages.push(msg(
                if i % 2 == 0 { "user" } else { "assistant" },
                &format!("m{i}"),
            ));
        }
        let session = Session::restore(messages);
        assert!(session.len() <= MAX_HISTORY_MESSAGES);
        assert_eq!(session.messages()[0].role, "user");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("faicode-{tag}-{}-{nanos}", std::process::id()))
    }

    fn snapshot() -> SavedSession {
        let mut prompts = BTreeMap::new();
        prompts.insert(String::new(), vec!["one".to_string()]);
        SavedSession {
            version: SESSION_VERSION,
            workspace: "C:\\work\\alpha".to_string(),
            profile: String::new(),
            model: "GigaChat-Pro".to_string(),
            messages: vec![msg("user", "hi"), msg("assistant", "hello")],
            log: vec![
                LogEntry::Legacy("▸ hi".to_string()),
                LogEntry::Legacy("◯ hello".to_string()),
            ],
            prompts,
        }
    }

    #[tokio::test]
    async fn session_round_trips_through_disk() {
        let dir = temp_dir("session-roundtrip");
        let saved = snapshot();
        save_session(&dir, &saved).await.expect("save");
        let loaded = load_session(&dir, Path::new(&saved.workspace))
            .await
            .expect("load");
        assert_eq!(loaded, saved);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn typed_log_round_trips_and_legacy_string_log_still_loads() {
        let dir = temp_dir("session-typed-log");
        let mut saved = snapshot();
        saved.workspace = "C:\\work\\gamma".to_string();
        saved.log = vec![
            LogEntry::Plain("model: test".to_string()),
            LogEntry::Prompt("hi".to_string()),
            LogEntry::Reasoning("step one\nstep two".to_string()),
            LogEntry::Preamble("let me read".to_string()),
            LogEntry::ToolCall {
                name: "read".to_string(),
                arguments: r#"{"path":"a.txt"}"#.to_string(),
            },
            LogEntry::ToolResult {
                content: "hello".to_string(),
                is_error: false,
            },
            LogEntry::Answer("**bold** answer".to_string()),
            LogEntry::Error("boom".to_string()),
        ];
        save_session(&dir, &saved).await.expect("save");
        let loaded = load_session(&dir, Path::new(&saved.workspace))
            .await
            .expect("load");
        assert_eq!(loaded, saved);

        // Старый v1-файл со строками в log читается как Legacy.
        let legacy_path = session_file(&dir, Path::new("C:\\work\\legacy"));
        let legacy = serde_json::json!({
            "version": SESSION_VERSION,
            "workspace": "C:\\work\\legacy",
            "profile": "",
            "model": "GigaChat-Pro",
            "messages": [],
            "log": ["▸ hi", "◯ hello", "◇ Thinking (1 lines) ▸"],
            "prompts": {}
        });
        tokio::fs::write(&legacy_path, legacy.to_string())
            .await
            .expect("write");
        let loaded = load_session(&dir, Path::new("C:\\work\\legacy"))
            .await
            .expect("legacy load");
        assert_eq!(
            loaded.log,
            vec![
                LogEntry::Legacy("▸ hi".to_string()),
                LogEntry::Legacy("◯ hello".to_string()),
                LogEntry::Legacy("◇ Thinking (1 lines) ▸".to_string()),
            ]
        );
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn broken_or_foreign_session_file_loads_as_none() {
        let dir = temp_dir("session-broken");
        let workspace = Path::new("C:\\work\\beta");
        tokio::fs::create_dir_all(&dir).await.expect("mkdir");
        let path = session_file(&dir, workspace);
        tokio::fs::write(&path, b"not json").await.expect("write");
        assert!(load_session(&dir, workspace).await.is_none());

        // Чужая версия формата не загружается.
        let mut saved = snapshot();
        saved.workspace = workspace.to_string_lossy().into_owned();
        saved.version = SESSION_VERSION + 1;
        save_session(&dir, &saved).await.expect("save");
        assert!(load_session(&dir, workspace).await.is_none());
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
