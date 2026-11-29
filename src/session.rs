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

use crate::agent::Message;
use tokio_util::sync::CancellationToken;

/// Предел истории диалога (R2/R7): старые ходы отбрасываются, новые остаются.
pub const MAX_HISTORY_MESSAGES: usize = 64;

/// Диалог TUI (R7): история сообщений и токен отмены текущего запроса.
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
}
