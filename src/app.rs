//! TUI-приложение (R7 + агент вживую): основной режим бинарника `faicode`.
//!
//! Три зоны (лог / ввод / статус) с Rounded-рамками, цвета из theme; ввод
//! печатных символов, Backspace/Enter/Esc, Ctrl-C (отмена работающего запроса
//! или выход в простое), Ctrl-T (циклическое переключение тем), Ctrl-L
//! (очистить лог), Ctrl-U (очистить ввод). Запрос уходит в агентский цикл R2/R3/R5 на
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

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

use crate::agent::{Agent, AgentError, Message};
use crate::config::Config;
use crate::provider::build_model;
use crate::session::Session;
use crate::tools::Tools;
use crate::tui;
use crate::tui::FAICODE_BANNER;

/// Кадры спиннера, пока идёт запрос.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Период перерисовки спиннера/статуса.
const TICK: Duration = Duration::from_millis(120);
/// Предел длины ввода (в символах, не байтах).
const MAX_INPUT_CHARS: usize = 512;

/// Готовый ответ агента вместе с историей диалога после прогона.
#[derive(Debug, Clone)]
struct ConversationDone {
    text: String,
    history: Vec<Message>,
}

/// Событие от агентского таска к циклу отрисовки. `id` — номер запроса,
/// чтобы поздний результат отменённого/устаревшего прогона не попал в UI.
enum AppEvent {
    AgentDone {
        id: u64,
        result: Result<ConversationDone, String>,
    },
}

/// Прогнать один агентский запрос (R2/R3/R5 поверх R1 с инструментами R6 и
/// песочницей R4) с историей диалога. Чистая async-функция: только async шаги,
/// без блокирующего IO. Отмена через `token` — чистый выход, не зависание.
async fn run_agent_request(
    config: &Config,
    prompt: &str,
    history: Vec<Message>,
    token: &CancellationToken,
) -> Result<ConversationDone, String> {
    let model = build_model(config).map_err(|e| format!("provider: {e}"))?;
    let tools = Tools::new(config.workspace.clone()).tools();
    let agent = Agent::new(model, tools);
    let mut messages = history;
    match agent.run_conversation(&mut messages, prompt, token).await {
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
    log: Vec<String>,
    input: String,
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
        let mut log: Vec<String> = FAICODE_BANNER.iter().map(|s| (*s).to_string()).collect();
        log.push(format!(
            "model: {} · workspace: {}",
            config.model,
            config.workspace.display()
        ));
        Self {
            log,
            input: String::new(),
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

    /// Отправить введённый текст в агент. Возвращает `false`, если промпт
    /// пуст или запрос уже идёт (ввод тогда не очищаем).
    fn submit(&mut self, prompt: &str, config: &Config, tx: &UnboundedSender<AppEvent>) -> bool {
        let prompt = prompt.trim();
        if prompt.is_empty() || self.running {
            return false;
        }
        self.log.push(format!("▸ {prompt}"));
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
        tokio::spawn(async move {
            let result = run_agent_request(&config, &prompt, history, &token).await;
            let _ = tx.send(AppEvent::AgentDone { id, result });
        });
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
                    self.log.push("◯ (empty response)".to_string());
                } else {
                    for line in done.text.lines() {
                        self.log.push(format!("◯ {line}"));
                    }
                }
                self.session.replace(done.history);
                self.status = format!("done · {} messages in history", self.session.len());
            }
            Err(msg) if msg == "cancelled" => {
                self.log.push("✖ cancelled".to_string());
                self.status = "cancelled".to_string();
            }
            Err(msg) => {
                self.log.push(format!("✖ {msg}"));
                self.status = "error".to_string();
            }
        }
    }

    /// Строка статуса для нижней зоны: спиннер и время запроса, если идёт.
    fn status_line(&self) -> String {
        if !self.running {
            return self.status.clone();
        }
        let frame = SPINNER[self.spinner % SPINNER.len()];
        let elapsed = self.started.map(|s| s.elapsed().as_secs()).unwrap_or(0);
        format!("{frame} {} · {elapsed}s", self.status)
    }

    /// Вернуть баннер (Ctrl-L после очистки лога).
    fn reset_log(&mut self) {
        self.log.clear();
        self.log
            .extend(FAICODE_BANNER.iter().map(|s| (*s).to_string()));
    }
}

/// Статус в простое: провайдер, модель, workspace и доступные клавиши.
fn idle_status(config: &Config) -> String {
    format!(
        "ready · {} · {} · {} · Ctrl-T theme · Ctrl-L clear · Esc exit",
        config.provider,
        config.model,
        config.workspace.display()
    )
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
        KeyCode::Char('c') if ctrl => {
            // R7: в работе — отмена запроса, в простое — выход.
            if state.running {
                state.cancel();
                false
            } else {
                true
            }
        }
        KeyCode::Char('t') if ctrl => {
            *theme = (*theme).next();
            state.status = format!("theme: {}", theme.name);
            false
        }
        KeyCode::Char('l') if ctrl => {
            state.reset_log();
            state.status = "log cleared".to_string();
            false
        }
        KeyCode::Char('u') if ctrl => {
            state.input.clear();
            state.status = "input cleared".to_string();
            false
        }
        KeyCode::Char(c) => {
            if state.input.chars().count() < MAX_INPUT_CHARS {
                state.input.push(c);
            }
            false
        }
        KeyCode::Backspace => {
            state.input.pop();
            false
        }
        KeyCode::Enter => {
            let prompt = state.input.clone();
            if state.submit(&prompt, config, tx) {
                state.input.clear();
            }
            false
        }
        KeyCode::Esc => !state.running,
        _ => false,
    }
}

/// Запустить TUI-цикл (R7 + живой агент). Выход: Esc или Ctrl-C в простое
/// (терминал восстановлен). Возвращает `Err` только при невозможности
/// инициализировать терминал (вне TTY и т.п.).
pub async fn run_app(config: &Config, initial_prompt: Option<String>) -> io::Result<()> {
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

    let mut state = UiState::new(config);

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
            Some(done) = agent_rx.recv() => {
                match done {
                    AppEvent::AgentDone { id, result } => state.finish(id, result),
                }
                redraw = true;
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
        let status_line = state.status_line();
        if rat_terminal
            .draw(|frame| {
                tui::draw(
                    frame,
                    &zones,
                    &theme,
                    &state.log,
                    &state.input,
                    &status_line,
                );
            })
            .is_err()
        {
            break;
        }
    }

    let _ = terminal_guard.restore();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(state.log.iter().any(|l| l.contains("boom")));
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

    #[test]
    fn ctrl_l_restores_banner() {
        let cfg = Config::default();
        let mut state = UiState::new(&cfg);
        let (tx, _rx) = mpsc::unbounded_channel();
        state.log.push("noise".to_string());
        assert!(!handle_key(
            &KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL),
            &mut state,
            &mut tui::theme(),
            &cfg,
            &tx,
        ));
        assert_eq!(state.log.len(), FAICODE_BANNER.len());
        assert!(!state.log.iter().any(|l| l == "noise"));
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
}
