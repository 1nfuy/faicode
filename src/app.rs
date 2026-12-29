//! TUI-приложение (R7 + агент вживую): основной режим бинарника `faicode`.
//!
//! Три зоны (лог / ввод / статус) с Rounded-рамками, цвета из theme; ввод
//! печатных символов в позицию курсора, стрелки Left/Right и Home/End,
//! Backspace/Delete, Enter/Esc, Ctrl-P/Ctrl-N (история отправленных промптов),
//! Up/Down/PgUp/PgDn (прокрутка лога; follow отключается, Esc возвращает),
//! Ctrl-C (отмена работающего запроса или выход в простое), Ctrl-T
//! (циклическое переключение тем), Ctrl-L (очистить лог), Ctrl-U (очистить
//! ввод). Запрос уходит в агентский цикл R2/R3/R5 на
//! провайдере R1 с инструментами R6 и песочницей workspace R4; ответ
//! дописывается в лог. История диалога переживает запросы (Session, R2/R7),
//! каждый следующий промпт уходит вместе с предыдущими ходами.
//!
//! Цикл TUI — `tokio::select!` по событиям терминала, завершению агентского
//! таска и тику спиннера: UI перерисовывается и принимает клавиши, пока
//! модель думает, а готовый ответ появляется без нажатия клавиш.
//!
//! События терминала читаются отдельным потоком (блокирующий crossterm —
//! не async-путь), канал — tokio mpsc. Никакого unwrap/expect, никакого
//! блокирующего IO в async.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

use crate::agent::{Agent, AgentError, AgentEvent, Message};
use crate::config::Config;
use crate::provider::build_model;
use crate::session::{self, SavedSession, Session, SESSION_SEPARATOR, SESSION_VERSION};
use crate::tools::Tools;
use crate::tui;
use crate::tui::{LogEntry, FAICODE_BANNER};

/// Кадры спиннера, пока идёт запрос.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Период перерисовки спиннера/статуса.
const TICK: Duration = Duration::from_millis(120);
/// Предел длины ввода (в символах, не байтах).
const MAX_INPUT_CHARS: usize = 512;
/// Сколько отправленных промптов помнит Ctrl-P / Ctrl-N.
const MAX_PROMPT_HISTORY: usize = 100;
/// Предел лога в памяти: старые строки отбрасываются.
const MAX_LOG_LINES: usize = 10_000;

/// Готовый ответ агента вместе с историей диалога после прогона.
#[derive(Debug, Clone)]
struct ConversationDone {
    text: String,
    history: Vec<Message>,
}

/// Событие от агентского таска к циклу отрисовки. `id` — номер запроса,
/// чтобы поздний результат отменённого/устаревшего прогона не попал в UI.
enum AppEvent {
    Progress {
        id: u64,
        event: AgentEvent,
    },
    AgentDone {
        id: u64,
        result: Result<ConversationDone, String>,
    },
}

/// Прогнать один агентский запрос (R2/R3/R5 поверх R1 с инструментами R6 и
/// песочницей R4) с историей диалога. Чистая async-функция: только async шаги,
/// без блокирующего IO. Отмена через `token` — чистый выход, не зависание.
#[cfg(test)]
async fn run_agent_request(
    config: &Config,
    prompt: &str,
    history: Vec<Message>,
    token: &CancellationToken,
) -> Result<ConversationDone, String> {
    run_agent_request_with_events(config, prompt, history, token, None).await
}

/// Как [`run_agent_request`], но с живым потоком display-only событий R13.
/// Пересылка событий завершается до возврата, поэтому `AgentDone` в TUI
/// приходит после всех `Progress` строго в порядке генерации.
async fn run_agent_request_with_events(
    config: &Config,
    prompt: &str,
    history: Vec<Message>,
    token: &CancellationToken,
    progress: Option<(UnboundedSender<AppEvent>, u64)>,
) -> Result<ConversationDone, String> {
    let model = build_model(config).map_err(|e| format!("provider: {e}"))?;
    let tools = Tools::new(config.workspace.clone()).tools();
    let mut agent = Agent::new(model, tools);
    let forward = if let Some((app_tx, id)) = progress {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AgentEvent>();
        agent = agent.with_events(event_tx);
        Some(tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                if app_tx.send(AppEvent::Progress { id, event }).is_err() {
                    break;
                }
            }
        }))
    } else {
        None
    };
    let mut messages = history;
    let result = agent.run_conversation(&mut messages, prompt, token).await;
    drop(agent);
    if let Some(handle) = forward {
        let _ = handle.await;
    }
    match result {
        Ok(text) => Ok(ConversationDone {
            text,
            history: messages,
        }),
        Err(AgentError::Cancelled) => Err("cancelled".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Состояние TUI: лог, ввод, статус, текущий запрос и история диалога.
struct UiState {
    log: Vec<LogEntry>,
    /// Раскрыты ли все reasoning-блоки сразу (Ctrl-R; не сохраняется).
    expand_reasoning: bool,
    input: String,
    /// Позиция курсора ввода в символах (не байтах), 0..=длина.
    cursor: usize,
    /// Отправленные промпты в порядке «старые → новые» (Ctrl-P / Ctrl-N).
    history: Vec<String>,
    /// Истории промптов всех профилей из сохранённой сессии.
    history_by_profile: BTreeMap<String, Vec<String>>,
    /// Позиция в истории, пока идёт листание; `None` — обычный ввод.
    history_pos: Option<usize>,
    /// Текст, набранный до входа в историю: возвращается за её концом.
    draft: String,
    /// Насколько визуальных строк лог прокручен вверх от конца (0 — follow).
    scroll: usize,
    /// Ширина внутренней области лога на последнем кадре (для переносов).
    log_width: u16,
    /// Высота внутренней области лога на последнем кадре (размер страницы).
    log_page: usize,
    /// Канонический workspace — ключ файла сессии.
    session_workspace: PathBuf,
    /// Модель текущего запуска (для уведомления при восстановлении).
    model: String,
    /// Активный профиль (пусто — профиль не выбран).
    profile: String,
    status: String,
    running: bool,
    token: Option<CancellationToken>,
    started: Option<Instant>,
    session: Session,
    active_run: Option<u64>,
    next_run_id: u64,
    spinner: usize,
}

impl UiState {
    fn new(config: &Config) -> Self {
        let mut log: Vec<LogEntry> = FAICODE_BANNER
            .iter()
            .map(|s| LogEntry::Plain((*s).to_string()))
            .collect();
        log.push(LogEntry::Plain(format!(
            "model: {} · workspace: {}",
            config.model,
            config.workspace.display()
        )));
        Self {
            log,
            expand_reasoning: false,
            input: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_by_profile: BTreeMap::new(),
            history_pos: None,
            draft: String::new(),
            scroll: 0,
            log_width: 0,
            log_page: 0,
            session_workspace: config.workspace.clone(),
            model: config.model.clone(),
            profile: config.profile.clone(),
            status: idle_status(config),
            running: false,
            token: None,
            started: None,
            session: Session::new(),
            active_run: None,
            next_run_id: 0,
            spinner: 0,
        }
    }

    /// Байтовое смещение символа `char_idx` (для вставки/удаления в UTF-8).
    fn byte_index(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }

    /// Заменить ввод целиком и поставить курсор в конец.
    fn set_input(&mut self, text: String) {
        self.input = text;
        self.cursor = self.input.chars().count();
    }

    /// Очистить ввод и выйти из листания истории (Ctrl-U, отправка).
    fn reset_input(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.history_pos = None;
        self.draft.clear();
    }

    /// Вставить символ в позицию курсора (не длиннее `MAX_INPUT_CHARS`).
    fn insert_char(&mut self, c: char) {
        if self.input.chars().count() >= MAX_INPUT_CHARS {
            return;
        }
        let at = self.byte_index(self.cursor);
        self.input.insert(at, c);
        self.cursor += 1;
        self.history_pos = None;
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let at = self.byte_index(self.cursor - 1);
        self.input.remove(at);
        self.cursor -= 1;
        self.history_pos = None;
    }

    /// Delete: удалить символ под курсором.
    fn delete_forward(&mut self) {
        if self.cursor >= self.input.chars().count() {
            return;
        }
        let at = self.byte_index(self.cursor);
        self.input.remove(at);
        self.history_pos = None;
    }

    fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    fn move_right(&mut self) {
        if self.cursor < self.input.chars().count() {
            self.cursor += 1;
        }
    }

    fn move_home(&mut self) {
        self.cursor = 0;
    }

    fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    /// Запомнить отправленный промпт (повтор подряд не дублируется).
    fn record_prompt(&mut self, prompt: &str) {
        if prompt.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(prompt) {
            self.history.push(prompt.to_string());
            if self.history.len() > MAX_PROMPT_HISTORY {
                self.history.remove(0);
            }
        }
        self.history_pos = None;
        self.draft.clear();
    }

    /// Ctrl-P: предыдущий промпт; текущий ввод сохраняется как черновик.
    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        match self.history_pos {
            None => {
                self.draft = self.input.clone();
                let idx = self.history.len() - 1;
                self.history_pos = Some(idx);
                self.set_input(self.history[idx].clone());
            }
            Some(0) => {}
            Some(idx) => {
                self.history_pos = Some(idx - 1);
                self.set_input(self.history[idx - 1].clone());
            }
        }
    }

    /// Ctrl-N: следующий промпт; за концом истории возвращается черновик.
    fn history_next(&mut self) {
        match self.history_pos {
            None => {}
            Some(idx) if idx + 1 < self.history.len() => {
                self.history_pos = Some(idx + 1);
                self.set_input(self.history[idx + 1].clone());
            }
            Some(_) => {
                self.history_pos = None;
                let draft = std::mem::take(&mut self.draft);
                self.set_input(draft);
            }
        }
    }

    /// Дописать строку-легаси в лог (совместимость и тесты).
    #[cfg(test)]
    fn log_push(&mut self, line: String) {
        self.push_entry(LogEntry::Legacy(line));
    }

    /// Дописать типизированную запись в лог. Если лог прокручен вверх,
    /// позиция сохраняется: новая запись не утаскивает вид к концу. Записи
    /// сверх лимита отбрасываются вместе с их визуальной высотой.
    fn push_entry(&mut self, entry: LogEntry) {
        if self.scroll > 0 {
            let mut added =
                tui::entry_visual_line_count(&entry, self.expand_reasoning, self.log_width);
            if !self.log.is_empty() && tui::is_conversational_entry(&entry) {
                added = added.saturating_add(1);
            }
            self.scroll = self.scroll.saturating_add(added);
        }
        self.log.push(entry);
        self.trim_log();
    }

    fn trim_log(&mut self) {
        if self.log.len() <= MAX_LOG_LINES {
            return;
        }
        let excess = self.log.len() - MAX_LOG_LINES;
        let before = if self.scroll > 0 {
            tui::entries_visual_line_count(&self.log, self.expand_reasoning, self.log_width)
        } else {
            0
        };
        self.log.drain(..excess);
        if self.scroll > 0 {
            let after =
                tui::entries_visual_line_count(&self.log, self.expand_reasoning, self.log_width);
            let dropped = before.saturating_sub(after);
            self.scroll = self.scroll.saturating_sub(dropped);
        }
    }

    /// Предел прокрутки: насколько визуальных строк лога выше окна.
    fn max_scroll(&self) -> usize {
        let total =
            tui::entries_visual_line_count(&self.log, self.expand_reasoning, self.log_width);
        total.saturating_sub(self.log_page)
    }

    /// Ctrl-R: раскрыть все Thinking-блоки сразу; повторное нажатие
    /// сворачивает их все и возвращает follow. При раскрытии вид
    /// прокручивается к самому новому блоку.
    fn toggle_reasoning(&mut self) {
        let Some(idx) = self
            .log
            .iter()
            .rposition(|entry| matches!(entry, LogEntry::Reasoning(_)))
        else {
            return;
        };
        if self.expand_reasoning {
            self.expand_reasoning = false;
            self.scroll = 0;
            return;
        }
        self.expand_reasoning = true;
        let total = tui::entries_visual_line_count(&self.log, true, self.log_width);
        let top_line = tui::entry_top_visual_line(&self.log, idx, true, self.log_width);
        let desired = total.saturating_sub(self.log_page).saturating_sub(top_line);
        self.scroll = desired;
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        self.scroll = self.scroll.min(self.max_scroll());
    }

    fn scroll_up(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_add(lines);
    }

    fn scroll_down(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_sub(lines);
    }

    /// Отправить введённый текст в агент. Возвращает `false`, если промпт
    /// пуст или запрос уже идёт (ввод тогда не очищаем).
    fn submit(&mut self, prompt: &str, config: &Config, tx: &UnboundedSender<AppEvent>) -> bool {
        let prompt = prompt.trim();
        if prompt.is_empty() || self.running {
            return false;
        }
        self.push_entry(LogEntry::Prompt(prompt.to_string()));
        self.record_prompt(prompt);
        self.status = "request to model…".to_string();
        self.running = true;
        self.started = Some(Instant::now());
        self.spinner = 0;

        let id = self.next_run_id;
        self.next_run_id = self.next_run_id.wrapping_add(1);
        self.active_run = Some(id);
        let token = CancellationToken::new();
        self.token = Some(token.clone());

        let history = self.session.snapshot();
        let config = config.clone();
        let prompt = prompt.to_string();
        let tx = tx.clone();
        let progress_tx = tx.clone();
        tokio::spawn(async move {
            let result = run_agent_request_with_events(
                &config,
                &prompt,
                history,
                &token,
                Some((progress_tx, id)),
            )
            .await;
            let _ = tx.send(AppEvent::AgentDone { id, result });
        });
        true
    }

    /// Применить display-only событие прогресса агента (R13). События
    /// устаревшего/отменённого прогона игнорируются.
    fn apply_progress(&mut self, id: u64, event: AgentEvent) -> bool {
        if self.active_run != Some(id) {
            return false;
        }
        match event {
            AgentEvent::Reasoning(text) => {
                if text.is_empty() {
                    return false;
                }
                self.push_entry(LogEntry::Reasoning(text));
            }
            AgentEvent::Preamble(text) => {
                if text.is_empty() {
                    return false;
                }
                self.push_entry(LogEntry::Preamble(text));
            }
            AgentEvent::ToolCallStarted { name, arguments } => {
                self.status = format!("running {name}…");
                self.push_entry(LogEntry::ToolCall { name, arguments });
            }
            AgentEvent::ToolResult {
                content, is_error, ..
            } => {
                self.push_entry(LogEntry::ToolResult { content, is_error });
                self.status = "request to model…".to_string();
            }
        }
        true
    }

    /// Отменить текущий запрос (Ctrl-C). Поздний результат таска будет
    /// проигнорирован, потому что `active_run` сброшен.
    fn cancel(&mut self) {
        if let Some(token) = self.token.take() {
            token.cancel();
        }
        self.running = false;
        self.active_run = None;
        self.started = None;
        self.push_entry(LogEntry::Error("cancelled".to_string()));
        self.status = "cancelled".to_string();
    }

    /// Применить завершение запроса; чужие/устаревшие id игнорируются.
    fn finish(&mut self, id: u64, result: Result<ConversationDone, String>) {
        if self.active_run != Some(id) {
            return;
        }
        self.running = false;
        self.token = None;
        self.active_run = None;
        self.started = None;
        match result {
            Ok(done) => {
                if done.text.trim().is_empty() {
                    self.push_entry(LogEntry::Answer("(empty response)".to_string()));
                } else {
                    self.push_entry(LogEntry::Answer(done.text));
                }
                self.session.replace(done.history);
                self.status = format!("done · {} messages in history", self.session.len());
            }
            Err(msg) if msg == "cancelled" => {
                self.push_entry(LogEntry::Error("cancelled".to_string()));
                self.status = "cancelled".to_string();
            }
            Err(msg) => {
                self.push_entry(LogEntry::Error(msg));
                self.status = "error".to_string();
            }
        }
    }

    /// Строка статуса для нижней зоны: спиннер и время запроса, если идёт,
    /// и индикатор прокрутки, если лог отведён от конца.
    fn status_line(&self) -> String {
        let base = if self.running {
            let frame = SPINNER[self.spinner % SPINNER.len()];
            let elapsed = self.started.map(|s| s.elapsed().as_secs()).unwrap_or(0);
            format!("{frame} {} · {elapsed}s", self.status)
        } else {
            self.status.clone()
        };
        if self.scroll > 0 {
            format!("{base} · ↑ {} lines · Esc to follow", self.scroll)
        } else {
            base
        }
    }

    /// Вернуть баннер (Ctrl-L после очистки лога) и режим follow.
    fn reset_log(&mut self) {
        self.log.clear();
        self.log.extend(
            FAICODE_BANNER
                .iter()
                .map(|s| LogEntry::Plain((*s).to_string())),
        );
        self.expand_reasoning = false;
        self.scroll = 0;
    }

    /// Снимок для сохранения: контекст, лог и история промптов всех профилей.
    fn snapshot(&self) -> SavedSession {
        let mut prompts = self.history_by_profile.clone();
        prompts.insert(self.profile.clone(), self.history.clone());
        SavedSession {
            version: SESSION_VERSION,
            workspace: self.session_workspace.to_string_lossy().into_owned(),
            profile: self.profile.clone(),
            model: self.model.clone(),
            messages: self.session.snapshot(),
            log: self.log.clone(),
            prompts,
        }
    }

    /// Применить сохранённую сессию: лог, контекст и историю промптов.
    /// Смена профиля/модели — только уведомление в логе, без блокировки.
    fn restore(&mut self, saved: SavedSession) {
        self.history_by_profile = saved.prompts;
        self.history = self
            .history_by_profile
            .get(&self.profile)
            .cloned()
            .unwrap_or_default();
        self.session = Session::restore(saved.messages);
        self.expand_reasoning = false;

        if !saved.log.is_empty() {
            self.log = saved.log;
            self.push_entry(LogEntry::Plain(SESSION_SEPARATOR.to_string()));
        }
        if saved.profile != self.profile {
            self.push_entry(LogEntry::Plain(format!(
                "session: {} messages · saved with profile \"{}\" · active \"{}\"",
                self.session.len(),
                saved.profile,
                self.profile
            )));
            self.push_entry(LogEntry::Plain(format!("── profile: {} ──", self.profile)));
        } else if saved.model != self.model {
            self.push_entry(LogEntry::Plain(format!(
                "note: session saved with model {} · now {}",
                saved.model, self.model
            )));
        }
        self.status = format!("restored · {} messages", self.session.len());
    }
}

/// Статус в простое: активный профиль (если выбран), провайдер, модель,
/// workspace и доступные клавиши.
fn idle_status(config: &Config) -> String {
    let profile = if config.profile.is_empty() {
        String::new()
    } else {
        format!("{} · ", config.profile)
    };
    format!(
        "ready · {profile}{} · {} · {} · Ctrl-T theme · Ctrl-R thinking · Ctrl-L clear · Esc exit",
        config.provider,
        config.model,
        config.workspace.display()
    )
}

/// Каноническая латинская буква Ctrl-сочетания с учётом русской раскладки
/// и верхнего регистра. `None` — сочетание не привязано.
fn ctrl_shortcut_char(ch: char) -> Option<char> {
    match ch {
        'c' | 'C' | 'с' | 'С' => Some('c'),
        't' | 'T' | 'е' | 'Е' => Some('t'),
        'l' | 'L' | 'д' | 'Д' => Some('l'),
        'r' | 'R' | 'к' | 'К' => Some('r'),
        'u' | 'U' | 'г' | 'Г' => Some('u'),
        'p' | 'P' | 'з' | 'З' => Some('p'),
        'n' | 'N' | 'т' | 'Т' => Some('n'),
        _ => None,
    }
}

/// Обработать нажатие клавиши. `true` — выйти из TUI.
fn handle_key(
    key: &KeyEvent,
    state: &mut UiState,
    theme: &mut tui::Theme,
    config: &Config,
    tx: &UnboundedSender<AppEvent>,
) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char(c) if ctrl => match ctrl_shortcut_char(c) {
            Some('c') => {
                // R7: в работе — отмена запроса, в простое — выход.
                if state.running {
                    state.cancel();
                    false
                } else {
                    true
                }
            }
            Some('t') => {
                *theme = (*theme).next();
                state.status = format!("theme: {}", theme.name);
                false
            }
            Some('l') => {
                state.reset_log();
                state.status = "log cleared".to_string();
                false
            }
            Some('r') => {
                state.toggle_reasoning();
                false
            }
            Some('u') => {
                state.reset_input();
                state.status = "input cleared".to_string();
                false
            }
            Some('p') => {
                state.history_prev();
                false
            }
            Some('n') => {
                state.history_next();
                false
            }
            // Ctrl + непривязанная клавиша ничего не вводит в поле.
            _ => false,
        },
        KeyCode::Char(c) => {
            state.insert_char(c);
            false
        }
        KeyCode::Backspace => {
            state.backspace();
            false
        }
        KeyCode::Delete => {
            state.delete_forward();
            false
        }
        KeyCode::Left => {
            state.move_left();
            false
        }
        KeyCode::Right => {
            state.move_right();
            false
        }
        KeyCode::Home => {
            state.move_home();
            false
        }
        KeyCode::End => {
            state.move_end();
            false
        }
        KeyCode::Up => {
            state.scroll_up(1);
            false
        }
        KeyCode::Down => {
            state.scroll_down(1);
            false
        }
        KeyCode::PageUp => {
            state.scroll_up(state.log_page.max(1));
            false
        }
        KeyCode::PageDown => {
            state.scroll_down(state.log_page.max(1));
            false
        }
        KeyCode::Enter => {
            // Отправка возвращает лог в режим follow.
            state.scroll = 0;
            let prompt = state.input.clone();
            if state.submit(&prompt, config, tx) {
                state.reset_input();
            }
            false
        }
        KeyCode::Esc => {
            // Если лог прокручен — сначала вернуться к концу, выход потом.
            if state.scroll > 0 {
                state.scroll = 0;
                false
            } else {
                !state.running
            }
        }
        _ => false,
    }
}

/// Запустить TUI-цикл (R7 + живой агент). Выход: Esc или Ctrl-C в простое
/// (терминал восстановлен). `new_session` (`--new`) пропускает загрузку
/// сохранённой сессии. Возвращает `Err` только при невозможности
/// инициализировать терминал (вне TTY и т.п.).
pub async fn run_app(
    config: &Config,
    initial_prompt: Option<String>,
    new_session: bool,
) -> io::Result<()> {
    let mut theme = tui::Theme::from_name(&config.theme).unwrap_or_else(tui::theme);
    let mut terminal_guard = tui::Terminal::init()?;
    let mut rat_terminal = tui::terminal()?;

    let (event_tx, mut event_rx): (UnboundedSender<Event>, UnboundedReceiver<Event>) =
        mpsc::unbounded_channel();
    thread::spawn(move || {
        // Отдельный поток читает события crossterm (блокирующий read — НЕ
        // async-путь; сам TUI-цикл async и не блокируется).
        loop {
            match event::poll(Duration::from_millis(150)) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        if event_tx.send(ev).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(false) => continue,
                Err(_) => break,
            }
        }
    });

    let (agent_tx, mut agent_rx) = mpsc::unbounded_channel::<AppEvent>();

    // Сессия: ключ — канонический workspace; нет домашнего каталога или
    // битый файл — стартуем с чистого листа, без ошибки.
    let session_dir = session::sessions_dir();
    let canonical_workspace = tokio::fs::canonicalize(&config.workspace)
        .await
        .unwrap_or_else(|_| config.workspace.clone());
    let mut state = UiState::new(config);
    state.session_workspace = canonical_workspace.clone();
    if !new_session {
        if let Some(dir) = &session_dir {
            if let Some(saved) = session::load_session(dir, &canonical_workspace).await {
                state.restore(saved);
            }
        }
    }

    if let Some(prompt) = initial_prompt {
        state.submit(&prompt, config, &agent_tx);
    }

    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let mut redraw = false;
        tokio::select! {
            maybe_event = event_rx.recv() => {
                match maybe_event {
                    Some(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                        if handle_key(&key, &mut state, &mut theme, config, &agent_tx) {
                            break;
                        }
                        redraw = true;
                    }
                    Some(_) => redraw = true, // resize/прочие события — перерисовать
                    None => break,            // поток событий завершился
                }
            }
            Some(event) = agent_rx.recv() => {
                match event {
                    AppEvent::Progress { id, event } => {
                        if state.apply_progress(id, event) {
                            redraw = true;
                        }
                    }
                    AppEvent::AgentDone { id, result } => {
                        state.finish(id, result);
                        redraw = true;
                        // Каждый завершённый ход сразу попадает на диск.
                        if let Some(dir) = &session_dir {
                            if let Err(e) = session::save_session(dir, &state.snapshot()).await {
                                state.push_entry(LogEntry::Error(format!(
                                    "session save failed: {e}"
                                )));
                            }
                        }
                    }
                }
            }
            _ = ticker.tick() => {
                // Тик нужен только для спиннера/таймера в работе.
                if state.running {
                    state.spinner = state.spinner.wrapping_add(1);
                    redraw = true;
                }
            }
        }
        if !redraw {
            continue;
        }

        let size = terminal_guard.size();
        if size.width < tui::MIN_TERMINAL_WIDTH || size.height < tui::MIN_TERMINAL_HEIGHT {
            break;
        }
        let zones = tui::layout(size);
        state.log_width = tui::zone_inner(zones.log).width;
        state.log_page = tui::zone_inner(zones.log).height as usize;
        state.clamp_scroll();
        let status_line = state.status_line();
        if rat_terminal
            .draw(|frame| {
                tui::draw_entries(
                    frame,
                    &zones,
                    &theme,
                    &state.log,
                    state.expand_reasoning,
                    &state.input,
                    state.cursor,
                    state.scroll,
                    &status_line,
                );
            })
            .is_err()
        {
            break;
        }
    }

    // Чистый выход: сохранить сессию ещё раз (подхватывает правки лога и
    // истории промптов, не завершившиеся турном).
    if let Some(dir) = &session_dir {
        let _ = session::save_session(dir, &state.snapshot()).await;
    }
    let _ = terminal_guard.restore();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_text(entry: &LogEntry) -> String {
        match entry {
            LogEntry::Legacy(text)
            | LogEntry::Plain(text)
            | LogEntry::Prompt(text)
            | LogEntry::Answer(text)
            | LogEntry::Preamble(text)
            | LogEntry::Reasoning(text)
            | LogEntry::Error(text) => text.clone(),
            LogEntry::ToolCall { name, arguments } => format!("{name} {arguments}"),
            LogEntry::ToolResult { content, is_error } => {
                format!("{} {content}", if *is_error { "error" } else { "ok" })
            }
        }
    }

    fn log_text(state: &UiState) -> String {
        state
            .log
            .iter()
            .map(entry_text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn app_event_is_send() {
        fn _assert_send<T: Send>(_: &T) {}
        let ev = AppEvent::AgentDone {
            id: 0,
            result: Ok(ConversationDone {
                text: "ok".to_string(),
                history: Vec::new(),
            }),
        };
        _assert_send(&ev);
    }

    #[tokio::test]
    async fn run_agent_request_cancelled_before_network_is_clean() {
        let cfg = Config::default();
        let token = CancellationToken::new();
        token.cancel();
        let err = run_agent_request(&cfg, "hi", Vec::new(), &token)
            .await
            .unwrap_err();
        assert_eq!(err, "cancelled");
    }

    #[tokio::test]
    async fn stale_and_cancelled_results_do_not_enter_the_log() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(state.submit("hello", &cfg, &tx));
        let old_id = state.active_run.expect("active run");
        state.cancel();
        let before = state.log.len();

        state.finish(
            old_id,
            Ok(ConversationDone {
                text: "late".to_string(),
                history: vec![Message {
                    role: "user".to_string(),
                    content: "hello".to_string(),
                }],
            }),
        );
        assert_eq!(state.log.len(), before, "stale result must be ignored");
        assert!(!state.running);

        // Новый запрос получает новый id, старый результат всё ещё чужой.
        assert!(state.submit("again", &cfg, &tx));
        let new_id = state.active_run.expect("new active run");
        assert_ne!(old_id, new_id);
        state.finish(old_id, Err("cancelled".to_string()));
        assert!(state.running, "old id must not finish the new run");
        state.finish(new_id, Err("boom".to_string()));
        assert!(!state.running);
        assert!(log_text(&state).contains("boom"));
    }

    #[tokio::test]
    async fn progress_events_append_entries_and_update_status() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(state.submit("hi", &cfg, &tx));
        let id = state.active_run.expect("active run");

        assert!(state.apply_progress(id, AgentEvent::Reasoning("step one\nstep two".to_string())));
        assert!(state.apply_progress(id, AgentEvent::Preamble("**reading** now".to_string())));
        assert!(state.apply_progress(
            id,
            AgentEvent::ToolCallStarted {
                name: "read".to_string(),
                arguments: r#"{"path":"a.txt"}"#.to_string(),
            }
        ));
        assert_eq!(state.status, "running read…");
        assert!(state.apply_progress(
            id,
            AgentEvent::ToolResult {
                name: "read".to_string(),
                content: "hello".to_string(),
                is_error: false,
            }
        ));
        assert_eq!(state.status, "request to model…");

        assert!(state
            .log
            .iter()
            .any(|e| matches!(e, LogEntry::Reasoning(t) if t == "step one\nstep two")));
        assert!(state
            .log
            .iter()
            .any(|e| matches!(e, LogEntry::Preamble(t) if t == "**reading** now")));
        assert!(state.log.iter().any(
            |e| matches!(e, LogEntry::ToolCall { name, arguments } if name == "read" && arguments == r#"{"path":"a.txt"}"#)
        ));
        assert!(state.log.iter().any(
            |e| matches!(e, LogEntry::ToolResult { content, is_error: false } if content == "hello")
        ));
        assert!(matches!(state.log.first(), Some(LogEntry::Plain(_))));
    }

    #[tokio::test]
    async fn stale_progress_events_are_ignored_and_cancel_is_logged() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(state.submit("hi", &cfg, &tx));
        let id = state.active_run.expect("active run");
        state.cancel();
        assert!(log_text(&state).contains("cancelled"));
        let before = state.log.len();
        assert!(!state.apply_progress(id, AgentEvent::Reasoning("late".to_string())));
        assert_eq!(state.log.len(), before);
    }

    #[test]
    fn ctrl_r_toggles_all_reasoning_and_restore_starts_collapsed() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        state.log.clear();
        state.log_width = 20;
        state.log_page = 10;
        state.push_entry(LogEntry::Reasoning("old".to_string()));
        state.push_entry(LogEntry::Reasoning("c\nd\ne".to_string()));
        assert!(!state.expand_reasoning);
        let collapsed = tui::entries_visual_line_count(&state.log, false, 20);

        press(&mut state, KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(state.expand_reasoning);
        assert!(tui::entries_visual_line_count(&state.log, true, 20) > collapsed);
        // Раскрыты оба блока, а не только самый новый.
        assert!(tui::entries_visual_line_count(&state.log, true, 20) >= collapsed + 4);

        // Повторный Ctrl-R сворачивает все блоки и возвращает follow.
        state.scroll = 2;
        press(&mut state, KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(!state.expand_reasoning);
        assert_eq!(state.scroll, 0);

        press(&mut state, KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(state.expand_reasoning);
        let saved = state.snapshot();
        let mut restored = UiState::new(&cfg);
        restored.restore(saved);
        assert!(!restored.expand_reasoning);
        assert!(restored
            .log
            .iter()
            .any(|e| matches!(e, LogEntry::Reasoning(t) if t == "c\nd\ne")));
    }

    #[test]
    fn ctrl_r_scrolls_newest_reasoning_block_into_view() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        state.log.clear();
        state.log_width = 40;
        state.log_page = 3;
        state.push_entry(LogEntry::Reasoning("old block".to_string()));
        state.push_entry(LogEntry::Reasoning("a\nb\nc\nd\ne".to_string()));
        state.push_entry(LogEntry::ToolCall {
            name: "read".to_string(),
            arguments: "{}".to_string(),
        });
        state.push_entry(LogEntry::Answer("final".to_string()));
        press(&mut state, KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(state.expand_reasoning);
        let total = tui::entries_visual_line_count(&state.log, true, 40);
        let top_line = state
            .log
            .iter()
            .position(|e| matches!(e, LogEntry::Reasoning(t) if t == "a\nb\nc\nd\ne"))
            .map(|idx| tui::entry_top_visual_line(&state.log, idx, true, 40))
            .expect("reasoning index");
        assert!(total > state.log_page);
        // Верх окна совпадает с началом самого нового блока.
        assert_eq!(total - state.log_page - state.scroll, top_line);
    }

    #[test]
    fn ctrl_shortcuts_work_on_russian_layout_and_ctrl_never_inserts_text() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        state.log.clear();
        state.log_width = 20;
        state.log_page = 10;
        state.push_entry(LogEntry::Reasoning("x\ny".to_string()));

        // Ctrl-к (русская раскладка) раскрывает reasoning, буква не вводится.
        press(&mut state, KeyCode::Char('к'), KeyModifiers::CONTROL);
        assert!(state.expand_reasoning);
        assert!(state.input.is_empty());
        press(&mut state, KeyCode::Char('К'), KeyModifiers::CONTROL);
        assert!(!state.expand_reasoning);

        // Ctrl-е (русская Т) меняет тему, Ctrl-д (русская Л) очищает лог.
        press(&mut state, KeyCode::Char('е'), KeyModifiers::CONTROL);
        assert!(state.status.starts_with("theme: "));
        press(&mut state, KeyCode::Char('д'), KeyModifiers::CONTROL);
        assert!(!state
            .log
            .iter()
            .any(|e| matches!(e, LogEntry::Reasoning(_))));

        // Ctrl + непривязанная буква ничего не вставляет в поле ввода.
        press(&mut state, KeyCode::Char('ж'), KeyModifiers::CONTROL);
        assert!(state.input.is_empty());
    }

    #[test]
    fn input_is_limited_by_chars_not_bytes() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        for _ in 0..(MAX_INPUT_CHARS + 10) {
            handle_key(
                &KeyEvent::new(KeyCode::Char('я'), KeyModifiers::NONE),
                &mut state,
                &mut tui::theme(),
                &cfg,
                &tx,
            );
        }
        assert_eq!(state.input.chars().count(), MAX_INPUT_CHARS);
    }

    fn press(state: &mut UiState, code: KeyCode, modifiers: KeyModifiers) -> bool {
        let cfg = Config::default();
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut theme = tui::theme();
        handle_key(
            &KeyEvent::new(code, modifiers),
            state,
            &mut theme,
            &cfg,
            &tx,
        )
    }

    #[test]
    fn cursor_editing_inserts_and_deletes_at_the_cursor() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        for c in "helo".chars() {
            press(&mut state, KeyCode::Char(c), KeyModifiers::NONE);
        }
        assert_eq!(state.input, "helo");
        assert_eq!(state.cursor, 4);

        // Home → курсор в начале, Right дважды → после "he".
        press(&mut state, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(state.cursor, 0);
        press(&mut state, KeyCode::Right, KeyModifiers::NONE);
        press(&mut state, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(state.cursor, 2);
        press(&mut state, KeyCode::Char('l'), KeyModifiers::NONE);
        assert_eq!(state.input, "hello");
        assert_eq!(state.cursor, 3);

        // Delete удаляет символ под курсором, Backspace — перед курсором.
        press(&mut state, KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(state.input, "helo");
        press(&mut state, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(state.input, "heo");
        assert_eq!(state.cursor, 2);

        press(&mut state, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(state.cursor, 3);
    }

    #[test]
    fn cursor_editing_handles_multibyte_chars() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        for c in "яя".chars() {
            press(&mut state, KeyCode::Char(c), KeyModifiers::NONE);
        }
        press(&mut state, KeyCode::Home, KeyModifiers::NONE);
        press(&mut state, KeyCode::Right, KeyModifiers::NONE);
        press(&mut state, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(state.input, "я");
        press(&mut state, KeyCode::Delete, KeyModifiers::NONE);
        assert!(state.input.is_empty());
    }

    #[test]
    fn prompt_history_navigates_with_draft_restore() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        state.record_prompt("one");
        state.record_prompt("two");
        state.record_prompt("two"); // повтор подряд не дублируется
        assert_eq!(state.history, vec!["one".to_string(), "two".to_string()]);

        state.set_input("draft".to_string());
        press(&mut state, KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert_eq!(state.input, "two");
        press(&mut state, KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert_eq!(state.input, "one");
        press(&mut state, KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert_eq!(state.input, "one", "раньше первого промпта не уйти");

        press(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(state.input, "two");
        press(&mut state, KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(state.input, "draft");
        assert_eq!(state.history_pos, None);
    }

    #[test]
    fn prompt_history_is_bounded_and_skips_edits_after_recall() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        for i in 0..(MAX_PROMPT_HISTORY + 5) {
            state.record_prompt(&format!("p{i}"));
        }
        assert_eq!(state.history.len(), MAX_PROMPT_HISTORY);
        assert_eq!(state.history.first().map(String::as_str), Some("p5"));

        // Правка после Ctrl-P выходит из листания, ввод остаётся правкой.
        press(&mut state, KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert!(state.history_pos.is_some());
        press(&mut state, KeyCode::Char('!'), KeyModifiers::NONE);
        assert_eq!(state.history_pos, None);
        assert!(state.input.ends_with('!'));
    }

    fn state_with_log(lines: usize) -> UiState {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        // Тестовый лог без баннера: только строки под контролем теста.
        state.log.clear();
        state.log_width = 20;
        state.log_page = 4;
        for i in 0..lines {
            state.log_push(format!("l{i}"));
        }
        state
    }

    #[test]
    fn scroll_keys_move_and_escape_returns_to_follow() {
        let mut state = state_with_log(10);
        assert_eq!(state.max_scroll(), 6);

        press(&mut state, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(state.scroll, 1);
        press(&mut state, KeyCode::PageUp, KeyModifiers::NONE);
        assert_eq!(state.scroll, 5);
        press(&mut state, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(state.scroll, 1);
        press(&mut state, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(state.scroll, 0);

        press(&mut state, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(state.scroll, 1);
        // Esc при прокрутке возвращает follow, а не выходит.
        assert!(!press(&mut state, KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(state.scroll, 0);
        // Внизу Esc по-прежнему выход.
        assert!(press(&mut state, KeyCode::Esc, KeyModifiers::NONE));
    }

    #[test]
    fn scroll_is_clamped_and_status_shows_the_indicator() {
        let mut state = state_with_log(10);
        state.scroll = 999;
        state.clamp_scroll();
        assert_eq!(state.scroll, 6);
        assert!(state.status_line().contains("↑ 6 lines"));
        state.scroll = 0;
        assert!(!state.status_line().contains('↑'));
    }

    #[test]
    fn new_output_keeps_the_scrolled_view_anchored() {
        let mut state = state_with_log(10);
        state.scroll = 3;
        let top = |state: &UiState| {
            tui::entries_visual_line_count(&state.log, state.expand_reasoning, state.log_width)
                .saturating_sub(state.log_page)
                .saturating_sub(state.scroll)
        };
        let before = top(&state);
        state.log_push("new line".to_string());
        assert_eq!(top(&state), before);
    }

    #[test]
    fn log_is_capped_at_ten_thousand_lines() {
        let mut state = UiState::new(&Config::default());
        state.log.clear();
        state.log_width = 20;
        for i in 0..(MAX_LOG_LINES + 5) {
            state.log_push(format!("l{i}"));
        }
        assert_eq!(state.log.len(), MAX_LOG_LINES);
        assert!(matches!(state.log.first(), Some(LogEntry::Legacy(t)) if t == "l5"));
        assert!(matches!(
            state.log.last(),
            Some(LogEntry::Legacy(t)) if t == &format!("l{}", MAX_LOG_LINES + 4)
        ));
    }

    #[test]
    fn snapshot_and_restore_round_trip_log_context_and_prompts() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        state.session_workspace = PathBuf::from("C:\\work\\alpha");
        state.log.clear();
        state.log_push("▸ hi".to_string());
        state.record_prompt("hi");
        state.session.push_user("hi");
        state.session.push_assistant("hello");

        let saved = state.snapshot();
        assert_eq!(saved.workspace, "C:\\work\\alpha");
        assert_eq!(saved.profile, "");
        assert_eq!(saved.prompts.get("").map(Vec::len), Some(1));
        assert_eq!(saved.messages.len(), 2);

        let mut restored = UiState::new(&cfg);
        restored.session_workspace = PathBuf::from("C:\\work\\alpha");
        restored.log.clear();
        restored.restore(saved);
        assert_eq!(restored.session.len(), 2);
        assert_eq!(restored.history, vec!["hi".to_string()]);
        assert!(restored
            .log
            .iter()
            .any(|line| matches!(line, LogEntry::Plain(t) if t == SESSION_SEPARATOR)));
        assert!(restored
            .log
            .iter()
            .any(|line| matches!(line, LogEntry::Legacy(t) if t == "▸ hi")));
        assert!(restored.status.contains("restored"));
    }

    #[test]
    fn restore_warns_on_profile_change_instead_of_the_model_note() {
        let cfg = Config::default();
        let mut previous = UiState::new(&cfg);
        previous.log.clear();
        previous.profile = "local".to_string();
        previous.model = "llama3".to_string();
        previous.session.push_user("hi");
        let saved = previous.snapshot();

        let mut state = UiState::new(&cfg);
        state.log.clear();
        state.profile = "work".to_string();
        state.model = "gpt-4o".to_string();
        state.restore(saved);
        let log = log_text(&state);
        assert!(log.contains("saved with profile \"local\""));
        assert!(log.contains("── profile: work ──"));
        assert!(!log.contains("note: session saved with model"));
    }

    #[test]
    fn restore_notes_model_change_within_the_same_profile() {
        let cfg = Config::default();
        let mut previous = UiState::new(&cfg);
        previous.log.clear();
        previous.model = "llama3".to_string();
        previous.session.push_user("hi");
        let saved = previous.snapshot();

        let mut state = UiState::new(&cfg);
        state.log.clear();
        state.model = "gpt-4o".to_string();
        state.restore(saved);
        let log = log_text(&state);
        assert!(log.contains("note: session saved with model llama3"));
        assert!(!log.contains("saved with profile"));
    }

    #[test]
    fn ctrl_l_restores_banner() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        state.log.push(LogEntry::Legacy("noise".to_string()));
        assert!(!handle_key(
            &KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL),
            &mut state,
            &mut tui::theme(),
            &cfg,
            &tx,
        ));
        assert_eq!(state.log.len(), FAICODE_BANNER.len());
        assert!(!state
            .log
            .iter()
            .any(|l| matches!(l, LogEntry::Legacy(t) if t == "noise")));
    }

    #[test]
    fn ctrl_t_cycles_all_themes_in_order() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut theme = tui::theme();
        assert_eq!(theme.name, "fai");

        for expected in &crate::theme::THEME_NAMES[1..] {
            assert!(!handle_key(
                &KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
                &mut state,
                &mut theme,
                &cfg,
                &tx,
            ));
            assert_eq!(theme.name, *expected);
            assert_eq!(state.status, format!("theme: {expected}"));
        }

        // Полный круг возвращает к теме по умолчанию.
        assert!(!handle_key(
            &KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            &mut state,
            &mut theme,
            &cfg,
            &tx,
        ));
        assert_eq!(theme.name, "fai");
    }

    #[test]
    fn ctrl_t_toggles_dark_flag_and_banner_stays_accented() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut theme = tui::theme();
        assert!(!theme.is_dark());
        // fai -> violet -> paper -> fai-dark
        for _ in 0..3 {
            handle_key(
                &KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
                &mut state,
                &mut theme,
                &cfg,
                &tx,
            );
        }
        assert_eq!(theme.name, "fai-dark");
        assert!(theme.is_dark());
    }

    #[test]
    fn status_line_shows_the_active_profile_between_ready_and_provider() {
        let cfg = Config {
            profile: "work".to_string(),
            provider: "openai".to_string(),
            model: "gpt-4o-mini".to_string(),
            ..Default::default()
        };
        let status = idle_status(&cfg);
        assert!(
            status.starts_with("ready · work · openai · gpt-4o-mini · "),
            "status: {status}"
        );
        // Без профиля строка не содержит пустого сегмента.
        let cfg = Config::default();
        assert!(idle_status(&cfg).starts_with("ready · gigachat · "));
        // UiState берёт профиль из конфига (для истории промптов и сессии).
        let cfg = Config {
            profile: "work".to_string(),
            ..Default::default()
        };
        assert_eq!(UiState::new(&cfg).profile, "work");
    }
}
