//! TUI-приложение (R7 + агент вживую): основной режим бинарника `fai`.
//!
//! Три зоны (лог / ввод / статус) с Rounded-рамками, цвета из theme; ввод
//! печатных символов, Backspace/Enter/Esc, Ctrl-C (отмена работающего запроса
//! или выход в простое), Ctrl-T (светлая/тёмная тема), Ctrl-L (очистить лог),
//! Ctrl-U (очистить ввод). Запрос уходит в агентский цикл R2/R3/R5 на
//! провайдере R1 с инструментами R6 и песочницей workspace R4; ответ
//! дописывается в лог. Всё async (tokio), сеть — async reqwest; события
//! терминала читаются отдельным потоком (не async-путь), канал — tokio mpsc.
//! Никакого unwrap/expect, никакого блокирующего IO в async.

use std::io::{self};
use std::thread;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

use crate::agent::{Agent, AgentError};
use crate::config::Config;
use crate::provider::GigaChatProvider;
use crate::tools::Tools;
use crate::tui;

/// ASCII-баннер (R7, «красивая надпись на несколько строк»): показывается в
/// зоне лога при старте, пока туда не ушли первые строки промпта/ответа.
const FAICODE_BANNER: &[&str] = &[
    "  ____        _        _                  ",
    " |  _ \\      (_)      | |                 ",
    " | |_) |_   _ _ _ __  | | _____ _ __ ___  ",
    " |  _ <| | | | | '_ \\ | |/ / _ \\ '__/ __| ",
    " | |_) | |_| | | | | ||   <  __/ |  \\__ \\ ",
    " |____/ \\__,_|_|_| |_||_|\\_\\___|_|  |___/ ",
    "                                          ",
];

/// Событие от агентского таска к циклу отрисовки.
enum AppEvent {
    /// Запрос завершён: `Ok(текст ответа)` / `Err(текст ошибки)`.
    AgentDone(Result<String, String>),
}

/// Прогнать один агентский запрос (R2/R3/R5 поверх R1 с инструментами R6 и
/// песочницей R4). Чистая async-функция: только async шаг модели, без
/// блокирующего IO. Отмена через `token` — чистый выход, не зависание.
async fn run_agent_request(
    config: &Config,
    prompt: &str,
    token: &CancellationToken,
) -> Result<String, String> {
    let model = std::sync::Arc::new(GigaChatProvider::from_config(config));
    let tools = Tools::new(config.workspace.clone()).tools();
    let agent = Agent::new(model, tools);
    match agent.run(prompt, token).await {
        Ok(text) => Ok(text),
        Err(AgentError::Cancelled) => Err("cancelled".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Запустить TUI-цикл (R7 + живой агент). Выход: Esc или Ctrl-C в простое
/// (терминал восстановлен). Возвращает `Err` только при невозможности
/// инициализировать терминал (вне TTY и т.п.).
pub async fn run_app(config: &Config, initial_prompt: Option<String>) -> io::Result<()> {
    let mut theme = if config.is_dark_theme() {
        tui::dark_theme()
    } else {
        tui::theme()
    };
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

    let mut log: Vec<String> = FAICODE_BANNER.iter().map(|s| s.to_string()).collect();
    let mut input = String::new();
    let mut status = "ready · Ctrl-T theme · Ctrl-C cancel/exit · Esc exit".to_string();
    let mut running = false;
    let mut run_token: Option<CancellationToken> = None;
    let config = config.clone();

    if let Some(prompt) = initial_prompt {
        if !prompt.trim().is_empty() {
            submit_prompt(
                &prompt,
                &mut log,
                &mut status,
                &mut running,
                &mut run_token,
                &config,
                &agent_tx,
            );
        }
    }

    loop {
        // События терминала.
        match event_rx.recv().await {
            Some(ev) => {
                match ev {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                        match key.code {
                            KeyCode::Char('c') if ctrl => {
                                // Ctrl-C (R7): отмена токена + восстановление
                                // терминала при выходе. В простое — выход.
                                if let Some(token) = run_token.take() {
                                    token.cancel();
                                    running = false;
                                    status = "cancelled".to_string();
                                } else {
                                    break;
                                }
                            }
                            KeyCode::Char('t') if ctrl => {
                                theme = if theme.is_dark() {
                                    tui::theme()
                                } else {
                                    tui::dark_theme()
                                };
                                status = if theme.is_dark() {
                                    "theme: dark".to_string()
                                } else {
                                    "theme: light".to_string()
                                };
                            }
                            KeyCode::Char('l') if ctrl => {
                                log.clear();
                                status = "log cleared".to_string();
                            }
                            KeyCode::Char('u') if ctrl => {
                                input.clear();
                                status = "input cleared".to_string();
                            }
                            KeyCode::Char(c) => {
                                if input.len() < 512 {
                                    input.push(c);
                                }
                            }
                            KeyCode::Backspace => {
                                input.pop();
                            }
                            KeyCode::Enter => {
                                submit_prompt(
                                    &input,
                                    &mut log,
                                    &mut status,
                                    &mut running,
                                    &mut run_token,
                                    &config,
                                    &agent_tx,
                                );
                                input.clear();
                            }
                            KeyCode::Esc => {
                                if !running {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    Event::Resize(..) => {}
                    _ => {}
                }
            }
            None => break, // канал событий закрыт — поток завершён
        }

        // Завершение агентского запроса (может прийти вместе с событием).
        while let Ok(done) = agent_rx.try_recv() {
            match done {
                AppEvent::AgentDone(Ok(text)) => {
                    for line in text.lines() {
                        log.push(format!("◯ {}", line));
                    }
                    if text.lines().count() == 0 {
                        log.push("◯ ".to_string());
                    }
                    status = "done".to_string();
                    running = false;
                    run_token = None;
                }
                AppEvent::AgentDone(Err(msg)) => {
                    log.push(format!("✖ {}", msg));
                    status = "error".to_string();
                    running = false;
                    run_token = None;
                }
            }
        }

        let size = terminal_guard.size();
        if size.width < 3 || size.height < 3 {
            break;
        }
        let zones = tui::layout(size);
        if rat_terminal
            .draw(|frame| {
                let status_line = if running {
                    format!("{} ⏳ {}", status, "request to model…")
                } else {
                    status.clone()
                };
                tui::draw(frame, &zones, &theme, &log, &input, &status_line);
            })
            .is_err()
        {
            break;
        }
    }

    let _ = terminal_guard.restore();
    Ok(())
}

/// Отправить запрос в агентский таск (R2/R3/R5 на R1 с R6 и песочницей R4).
/// Свежий CancellationToken на каждый запрос: Ctrl-C отменяет именно текущий
/// прогон; после отмены следующий ввод работает с новым токеном.
fn submit_prompt(
    prompt: &str,
    log: &mut Vec<String>,
    status: &mut String,
    running: &mut bool,
    run_token: &mut Option<CancellationToken>,
    config: &Config,
    agent_tx: &UnboundedSender<AppEvent>,
) {
    let prompt = prompt.trim();
    if prompt.is_empty() || *running {
        return;
    }
    log.push(format!("▸ {}", prompt));
    *status = "request to model…".to_string();
    *running = true;
    let token = CancellationToken::new();
    *run_token = Some(token.clone());
    let config = config.clone();
    let prompt = prompt.to_string();
    let tx = agent_tx.clone();
    tokio::spawn(async move {
        let result = run_agent_request(&config, &prompt, &token).await;
        let _ = tx.send(AppEvent::AgentDone(result));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_event_is_send() {
        fn _assert_send<T: Send>(_: &T) {}
        let ev = AppEvent::AgentDone(Ok("ok".to_string()));
        _assert_send(&ev);
    }

    #[tokio::test]
    async fn run_agent_request_cancelled_before_network_is_clean() {
        let cfg = Config::default();
        let token = CancellationToken::new();
        token.cancel();
        let err = run_agent_request(&cfg, "hi", &token).await.unwrap_err();
        assert_eq!(err, "cancelled");
    }
}
