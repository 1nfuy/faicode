//! Headless-режим (R8): JSON в stdout, коды возврата 0 / 1 / 3.
//!
//! `run_headless` — чистая функция поверх агентского цикла (R2/R3/R5): гоняет
//! `Agent` с инструментами (R6) и песочницей workspace (R4), формирует один
//! JSON-объект в stdout и код возврата. `main` только разбирает CLI, печатает
//! JSON и вызывает `process::exit` — никакого IO в async-пути, отмена через
//! `CancellationToken` (Ctrl-C в bin, токен в тестах).
//!
//! Коды возврата (R8):
//! - `0` — успех: `{"result":"..."}`;
//! - `1` — ошибка (битый CLI, сбой модели/тула, лимит шагов): `{"error":"..."}`;
//! - `3` — отмена (CancellationToken): `{"error":"cancelled"}`.
//!
//! Никаких unwrap/expect вне тестов.

use std::path::Path;
use std::sync::Arc;

use crate::agent::{Agent, AgentError, Model};
use crate::tools::Tools;
use tokio::time::{timeout, Duration};
use tokio_util::sync::CancellationToken;

/// Результат headless-прогона (R8): JSON-строка для stdout и код возврата.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessOutput {
    /// Одна JSON-строка, которая печатается в stdout (R8).
    pub json: String,
    /// Код возврата: 0 — успех, 1 — ошибка, 3 — отмена (R8).
    pub code: i32,
}

/// Ошибки headless-цикла (R8): чистый выход текстом, не паника.
#[derive(Debug, thiserror::Error)]
pub enum HeadlessError {
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Run(String),
}

/// Верхняя граница одного headless-прогона (R8): даже один «висящий» сетевой
/// шаг не держит процесс вечно — чистый выход кодом 1, не зависание (R5
/// ограничивает число шагов, этот таймаут — длительность прогона).
const HEADLESS_RUN_TIMEOUT_SECS: u64 = 300;

/// Прогнать headless-цикл (R8): промпт -> агентский цикл (R2/R3/R5, лимит
/// `MAX_AGENT_STEPS`) -> одна JSON-строка и код возврата.
///
/// Инструменты (R6) собираются с песочницей `workspace` (R4); модель
/// внедряется параметром — в bin это `GigaChatProvider` (R1), в тестах —
/// заглушка. Отмена проверяется до цикла и внутри него (`CancellationToken`);
/// зависания нет: лимит шагов R5 ограничивает цикл даже при «зацикленной»
/// модели, а `HEADLESS_RUN_TIMEOUT_SECS` рвёт по-настоящему зависший
/// сетевой шаг. Никакого блокирующего IO здесь нет — только async шаг модели.
pub async fn run_headless(
    model: Arc<dyn Model>,
    workspace: &Path,
    prompt: &str,
    token: &CancellationToken,
) -> HeadlessOutput {
    if token.is_cancelled() {
        return HeadlessOutput {
            json: r#"{"error":"cancelled"}"#.to_string(),
            code: 3,
        };
    }
    let tools = Tools::new(workspace).tools();
    let agent = Agent::new(model, tools);
    let run = agent.run(prompt, token);
    match timeout(Duration::from_secs(HEADLESS_RUN_TIMEOUT_SECS), run).await {
        Ok(Ok(text)) => HeadlessOutput {
            json: format_json_result(&text),
            code: 0,
        },
        Ok(Err(AgentError::Cancelled)) => HeadlessOutput {
            json: r#"{"error":"cancelled"}"#.to_string(),
            code: 3,
        },
        Ok(Err(e)) => HeadlessOutput {
            json: format_json_error(&e.to_string()),
            code: 1,
        },
        Err(_elapsed) => HeadlessOutput {
            json: format_json_error(&format!(
                "headless run timeout after {HEADLESS_RUN_TIMEOUT_SECS}s"
            )),
            code: 1,
        },
    }
}

/// Сериализовать успешный ответ headless-прогона (R8): `{"result":"..."}`.
/// Текст экранируется serde_json (не ручной конкатенацией), stdout остаётся
/// валидным JSON при любом содержимом ответа.
fn format_json_result(text: &str) -> String {
    serde_json::json!({ "result": text }).to_string()
}

/// Сериализовать ошибку headless-прогона (R8): `{"error":"..."}`.
fn format_json_error(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

/// Сформировать JSON ошибки для stdout headless-режима (R8). Публичный алиас
/// для bin и тестов: `{"error":"..."}` — одна строка, валидный JSON.
pub fn format_headless_error(message: &str) -> String {
    format_json_error(message)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Фейковая модель для r8-тестов: пошагово отдаёт заготовленные ответы,
    /// затем повторяет последний (не паника, не зависание — цикл ограничен
    /// лимитом шагов R5).
    struct FakeModel {
        steps: Mutex<Vec<crate::agent::StepResponse>>,
        last: Mutex<Option<crate::agent::StepResponse>>,
    }

    impl FakeModel {
        fn new(steps: Vec<crate::agent::StepResponse>) -> Arc<Self> {
            let last = steps.last().cloned();
            Arc::new(Self {
                steps: Mutex::new(steps),
                last: Mutex::new(last),
            })
        }
    }

    #[async_trait::async_trait]
    impl Model for FakeModel {
        async fn step(
            &self,
            _messages: &[crate::agent::Message],
            _token: &CancellationToken,
        ) -> anyhow::Result<crate::agent::StepResponse> {
            let mut steps = self.steps.lock().unwrap();
            if let Some(next) = steps.pop() {
                let _ = self.last.lock().map(|mut l| *l = Some(next.clone()));
                return Ok(next);
            }
            Ok(self
                .last
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(crate::agent::StepResponse::Text("done".to_string())))
        }
    }

    fn temp_workspace() -> std::path::PathBuf {
        let mut base = std::env::temp_dir();
        base.push("fai-r8-tests");
        base.push(format!(
            "ws-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&base);
        base
    }

    #[tokio::test]
    async fn r8_headless_success_prints_result_json_and_exit_code_zero() {
        let model = FakeModel::new(vec![crate::agent::StepResponse::Text(
            "final answer".to_string(),
        )]);
        let token = CancellationToken::new();
        let out = run_headless(model, &temp_workspace(), "hello", &token).await;
        assert_eq!(out.code, 0, "R8: успех -> код возврата 0");
        let parsed: serde_json::Value =
            serde_json::from_str(&out.json).expect("R8: stdout — валидный JSON");
        assert_eq!(parsed["result"], "final answer");
        assert!(parsed.get("error").is_none());
    }

    #[tokio::test]
    async fn r8_headless_model_error_prints_error_json_and_exit_code_one() {
        struct FailingModel;

        #[async_trait::async_trait]
        impl Model for FailingModel {
            async fn step(
                &self,
                _messages: &[crate::agent::Message],
                _token: &CancellationToken,
            ) -> anyhow::Result<crate::agent::StepResponse> {
                anyhow::bail!("network unreachable");
            }
        }

        let token = CancellationToken::new();
        let out = run_headless(Arc::new(FailingModel), &temp_workspace(), "hello", &token).await;
        assert_eq!(out.code, 1, "R8: ошибка -> код возврата 1");
        let parsed: serde_json::Value =
            serde_json::from_str(&out.json).expect("R8: stdout — валидный JSON");
        assert_eq!(parsed["error"], "model: network unreachable");
        assert!(parsed.get("result").is_none());
    }

    #[tokio::test]
    async fn r8_headless_cancelled_token_prints_cancelled_and_exit_code_three() {
        let model = FakeModel::new(vec![crate::agent::StepResponse::Text(
            "never reached".to_string(),
        )]);
        let token = CancellationToken::new();
        token.cancel();
        let out = run_headless(model, &temp_workspace(), "hello", &token).await;
        assert_eq!(out.code, 3, "R8: отмена -> код возврата 3");
        let parsed: serde_json::Value =
            serde_json::from_str(&out.json).expect("R8: stdout — валидный JSON");
        assert_eq!(parsed["error"], "cancelled");
    }

    #[tokio::test]
    async fn r8_headless_cancelled_mid_loop_is_code_three_no_panic() {
        // R8+R5: отмена приходит посреди цикла (модель просит тул, токен
        // отменяется внутри шага) — чистый выход кодом 3, не паника.
        struct CancellingModel;

        #[async_trait::async_trait]
        impl Model for CancellingModel {
            async fn step(
                &self,
                _messages: &[crate::agent::Message],
                token: &CancellationToken,
            ) -> anyhow::Result<crate::agent::StepResponse> {
                token.cancel();
                Ok(crate::agent::StepResponse::ToolCalls(vec![
                    crate::agent::ToolCall {
                        id: "c1".to_string(),
                        name: "read".to_string(),
                        arguments: "{}".to_string(),
                    },
                ]))
            }
        }

        let token = CancellationToken::new();
        let out = run_headless(Arc::new(CancellingModel), &temp_workspace(), "loop", &token).await;
        assert_eq!(out.code, 3);
        let parsed: serde_json::Value =
            serde_json::from_str(&out.json).expect("R8: stdout — валидный JSON");
        assert_eq!(parsed["error"], "cancelled");
    }

    #[tokio::test]
    async fn r8_headless_result_json_is_single_line_and_valid_for_any_text() {
        let model = FakeModel::new(vec![crate::agent::StepResponse::Text(
            "line1\nline2 \"quoted\" \u{1f600}".to_string(),
        )]);
        let token = CancellationToken::new();
        let out = run_headless(model, &temp_workspace(), "hello", &token).await;
        assert_eq!(out.code, 0);
        assert!(!out.json.contains('\n'), "R8: JSON в stdout — одна строка");
        let parsed: serde_json::Value =
            serde_json::from_str(&out.json).expect("R8: stdout — валидный JSON");
        assert_eq!(parsed["result"], "line1\nline2 \"quoted\" \u{1f600}");
    }

    #[tokio::test]
    async fn r8_headless_max_steps_exits_code_one_no_hang() {
        // R8+R5: «зацикленная» модель (всегда ToolCalls несуществующего тула)
        // не зависает — лимит 40 шагов, чистый выход кодом 1, не паника.
        let model = FakeModel::new(vec![crate::agent::StepResponse::ToolCalls(vec![
            crate::agent::ToolCall {
                id: "c1".to_string(),
                name: "loop".to_string(),
                arguments: "{}".to_string(),
            },
        ])]);
        let token = CancellationToken::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let out = run_headless(model, &temp_workspace(), "loop forever", &token).await;
        assert!(
            std::time::Instant::now() < deadline,
            "R8: headless завис на зацикленной модели"
        );
        assert_eq!(out.code, 1, "R8: выход по лимиту шагов -> код 1 (ошибка)");
        let parsed: serde_json::Value =
            serde_json::from_str(&out.json).expect("R8: stdout — валидный JSON");
        assert!(parsed["error"].as_str().unwrap_or("").contains("max steps"));
    }
}
