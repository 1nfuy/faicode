//! Agent (R2, R3, R5): цикл вызов тула -> результат -> продолжение;
//! битый JSON в аргументах тула -> ретрай с текстом ошибки (максимум 3, не паника);
//! лимит 40 шагов -> чистый выход, не зависание.
//!
//! R2: `Agent::run` гоняет цикл «модель -> вызов тула -> результат тула ->
//! продолжение», пока модель не вернёт финальный текст. Отмена через
//! `CancellationToken` (чистый `Err(Cancelled)`, без зависаний), лимит шагов
//! (R5, по умолчанию `MAX_AGENT_STEPS` = 40) — чистый выход `Err(MaxSteps)`,
//! не паника и не бесконечный цикл. Битый JSON в аргументах тула (R3) не
//! валит цикл: текст ошибки уходит в результат тула и подаётся модели для
//! ретрая; ретраи по одному вызову тула считаются до `MAX_ARGUMENT_RETRIES`.
//! Никаких unwrap/expect вне тестов, никакого блокирующего IO в async.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Лимит шагов агентского цикла (R5): чистый выход вместо зависания.
pub const MAX_AGENT_STEPS: usize = 40;

/// Сколько раз агент ретраит один вызов тула с текстом ошибки аргументов (R3).
pub const MAX_ARGUMENT_RETRIES: usize = 3;

/// Сообщение диалога, которое уходит в модель на каждом шаге (R2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
}

/// Вызов тула, пришедший от модели за один шаг (R2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Сырой JSON аргументов, как вернула модель (может быть битым — R3).
    pub arguments: String,
}

/// Результат выполнения тула, который подаётся обратно модели (R2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_call_id: String,
    pub name: String,
    pub content: String,
    pub is_error: bool,
}

/// Ответ модели за один шаг цикла (R2): финальный текст либо вызовы тулов.
#[derive(Debug, Clone)]
pub enum StepResponse {
    /// Финальный ответ — цикл завершается.
    Text(String),
    /// Модель хочет вызвать инструменты; результаты уходят обратно в цикл.
    ToolCalls(Vec<ToolCall>),
}

/// Полный итог шага модели: ответ плюс display-only reasoning и preamble.
///
/// `reasoning` и `preamble` показываются человеку в TUI, но никогда не
/// попадают в историю диалога модели (ADR 0003).
#[derive(Debug, Clone)]
pub struct StepOutput {
    pub response: StepResponse,
    pub reasoning: String,
    pub preamble: String,
}

/// Событие прогресса агента для живого отображения в TUI (R13).
/// Это display-only поток: история модели от него не зависит.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
    /// Провайдер вернул reasoning за шаг.
    Reasoning(String),
    /// Обычный текст ассистента, пришедший вместе с вызовом тула.
    Preamble(String),
    /// Агент начал исполнять вызов тула.
    ToolCallStarted { name: String, arguments: String },
    /// Тул завершился (одно событие на вызов, после ретраев R3).
    ToolResult {
        name: String,
        content: String,
        is_error: bool,
    },
}

/// Ошибки агентского цикла (R2/R3/R5): чистый выход, не паника.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("cancelled")]
    Cancelled,
    #[error("max steps ({0}) reached")]
    MaxSteps(usize),
    #[error("model: {0}")]
    Model(String),
    #[error("tool {0}: {1}")]
    Tool(String, String),
    #[error("unknown tool: {0}")]
    UnknownTool(String),
    #[error("arguments: {0}")]
    Arguments(String),
}

impl From<anyhow::Error> for AgentError {
    fn from(e: anyhow::Error) -> Self {
        AgentError::Model(e.to_string())
    }
}

/// Модель, которую дёргает агент на каждом шаге (R1-реализация — провайдер;
/// в тестах — заглушка). Один шаг: история -> ответ (текст или вызовы тулов).
/// Только async IO, отмена через `token`.
#[async_trait]
pub trait Model: Send + Sync {
    async fn step(
        &self,
        messages: &[Message],
        token: &CancellationToken,
    ) -> anyhow::Result<StepResponse>;

    /// Шаг с display-only reasoning/preamble. Провайдеры переопределяют;
    /// заглушки и старые реализации работают через [`Model::step`].
    async fn step_with_output(
        &self,
        messages: &[Message],
        token: &CancellationToken,
    ) -> anyhow::Result<StepOutput> {
        Ok(StepOutput {
            response: self.step(messages, token).await?,
            reasoning: String::new(),
            preamble: String::new(),
        })
    }
}

/// Инструмент, который исполняет агент (R6: read, write, list, bash).
/// Принимает сырой JSON аргументов (R3 — битый JSON обрабатывается самим
/// инструментом/циклом текстом ошибки, не паникой), возвращает текст результата.
#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    async fn call(&self, arguments: &str, token: &CancellationToken) -> anyhow::Result<String>;
}

/// Агент (R2): цикл «вызов тула -> результат -> продолжение».
pub struct Agent {
    model: Arc<dyn Model>,
    tools: Vec<Arc<dyn Tool>>,
    max_steps: usize,
    events: Option<mpsc::UnboundedSender<AgentEvent>>,
}

impl Agent {
    /// Собрать агента: модель и список доступных тулов.
    pub fn new(model: Arc<dyn Model>, tools: Vec<Arc<dyn Tool>>) -> Self {
        Self {
            model,
            tools,
            max_steps: MAX_AGENT_STEPS,
            events: None,
        }
    }

    /// Переопределить лимит шагов (R5). `0` — без лимита.
    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps;
        self
    }

    /// Подключить приёмник display-only событий прогресса (R13). Headless
    /// режим приёмник не подключает и остаётся без изменений.
    pub fn with_events(mut self, events: mpsc::UnboundedSender<AgentEvent>) -> Self {
        self.events = Some(events);
        self
    }

    fn emit(&self, event: AgentEvent) {
        if let Some(tx) = &self.events {
            let _ = tx.send(event);
        }
    }

    /// Прогнать цикл: промпт -> (шаг модели -> исполнение тулов -> результат
    /// -> продолжение) до финального текста, отмены или лимита шагов.
    pub async fn run(&self, prompt: &str, token: &CancellationToken) -> Result<String, AgentError> {
        let mut messages = Vec::new();
        self.run_conversation(&mut messages, prompt, token).await
    }

    /// Прогнать цикл поверх существующей истории диалога (R2): история
    /// дополняется сообщением пользователя, вызовами/результатами тулов и
    /// финальным ответом ассистента. Используется TUI для многоходового
    /// диалога; [`Agent::run`] — обёртка с пустой историей.
    ///
    /// При ошибке история может содержать частичный прогресс: вызывающий
    /// решает, сохранять ли её (TUI сохраняет только успешные прогоны).
    pub async fn run_conversation(
        &self,
        messages: &mut Vec<Message>,
        prompt: &str,
        token: &CancellationToken,
    ) -> Result<String, AgentError> {
        if token.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        messages.push(Message {
            role: "user".to_string(),
            content: prompt.to_string(),
        });
        let text = self.run_loop(messages, token).await?;
        messages.push(Message {
            role: "assistant".to_string(),
            content: text.clone(),
        });
        Ok(text)
    }

    /// Тело цикла (R2): шаг модели, исполнение тулов, продолжение.
    async fn run_loop(
        &self,
        messages: &mut Vec<Message>,
        token: &CancellationToken,
    ) -> Result<String, AgentError> {
        let mut step: usize = 0;
        loop {
            if token.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            step = step.saturating_add(1);
            if self.max_steps > 0 && step > self.max_steps {
                // R5: чистый выход по лимиту шагов, не зависание.
                return Err(AgentError::MaxSteps(self.max_steps));
            }
            // Отмена рвёт шаг модели даже если реализация `Model` сама токен
            // не проверяет: select возвращает управление сразу.
            let output = tokio::select! {
                _ = token.cancelled() => return Err(AgentError::Cancelled),
                result = self.model.step_with_output(messages, token) => match result {
                    Ok(r) => r,
                    Err(e) => return Err(AgentError::Model(e.to_string())),
                },
            };
            // R13/ADR 0003: reasoning и preamble показываются, но в историю
            // модели не попадают. Порядок событий: reasoning -> preamble ->
            // вызовы тулов.
            if !output.reasoning.is_empty() {
                self.emit(AgentEvent::Reasoning(output.reasoning));
            }
            if !output.preamble.is_empty() {
                self.emit(AgentEvent::Preamble(output.preamble));
            }
            match output.response {
                StepResponse::Text(text) => return Ok(text),
                StepResponse::ToolCalls(calls) => {
                    let mut results = Vec::with_capacity(calls.len());
                    for call in &calls {
                        if token.is_cancelled() {
                            return Err(AgentError::Cancelled);
                        }
                        self.emit(AgentEvent::ToolCallStarted {
                            name: call.name.clone(),
                            arguments: call.arguments.clone(),
                        });
                        let result = self.execute_tool_call(call, token).await;
                        if token.is_cancelled() {
                            // Отмена в полёте: результат тула в лог не
                            // показываем, в историю не пишем.
                            return Err(AgentError::Cancelled);
                        }
                        self.emit(AgentEvent::ToolResult {
                            name: result.name.clone(),
                            content: result.content.clone(),
                            is_error: result.is_error,
                        });
                        results.push(result);
                    }
                    // История: что вернула модель (вызовы тулов) + результаты тулов —
                    // это и есть «результат -> продолжение» (R2).
                    messages.push(Message {
                        role: "assistant".to_string(),
                        content: serde_json::to_string(&calls).unwrap_or_default(),
                    });
                    for result in &results {
                        messages.push(Message {
                            role: "tool".to_string(),
                            content: serde_json::to_string(result).unwrap_or_default(),
                        });
                    }
                }
            }
        }
    }

    /// Исполнить один вызов тула (R2) с ретраем по битым аргументам (R3).
    ///
    /// Инструмент вызывается, пока не вернёт успех; после `MAX_ARGUMENT_RETRIES`
    /// неудачных попыток в цикл уходит последний текст ошибки (не паника, не
    /// бесконечный ретрай). Битый JSON в `arguments` (R3) не уходит в тул
    /// молча: агент сам валидирует сырой JSON, текст ошибки («arguments:
    /// invalid json: ...») попадает в результат тула, и цикл продолжает —
    /// модель получает текст ошибки и может исправить аргументы. Неизвестный
    /// тул — сразу результат с текстом ошибки, цикл продолжается.
    async fn execute_tool_call(&self, call: &ToolCall, token: &CancellationToken) -> ToolResult {
        let tool = match self.tools.iter().find(|t| t.name() == call.name) {
            Some(t) => t,
            None => {
                return ToolResult {
                    tool_call_id: call.id.clone(),
                    name: call.name.clone(),
                    content: format!("unknown tool: {}", call.name),
                    is_error: true,
                };
            }
        };
        // R3: битый JSON в аргументах тула — не паника. Агент валидирует сырой
        // JSON до вызова; текст ошибки уходит в результат тула (модель видит
        // его и может исправить аргументы на следующем шаге цикла).
        let arg_error = match serde_json::from_str::<serde_json::Value>(&call.arguments) {
            Ok(_) => None,
            Err(e) => Some(format!("arguments: invalid json: {e}")),
        };
        let mut attempts: usize = 0;
        let mut last_error = arg_error.clone().unwrap_or_default();
        loop {
            if token.is_cancelled() {
                return ToolResult {
                    tool_call_id: call.id.clone(),
                    name: call.name.clone(),
                    content: "cancelled".to_string(),
                    is_error: true,
                };
            }
            let outcome = tokio::select! {
                _ = token.cancelled() => None,
                result = tool.call(&call.arguments, token) => Some(result),
            };
            match outcome {
                Some(Ok(content)) => {
                    if arg_error.is_none() {
                        // R3: валидные аргументы и успех тула — результат как есть.
                        return ToolResult {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            content,
                            is_error: false,
                        };
                    }
                    // R3: тул не заметил битый JSON — результат всё равно ошибка.
                }
                Some(Err(e)) => last_error = e.to_string(),
                None => {
                    // Отмена во время вызова тула — чистый результат-отмена.
                    return ToolResult {
                        tool_call_id: call.id.clone(),
                        name: call.name.clone(),
                        content: "cancelled".to_string(),
                        is_error: true,
                    };
                }
            }
            attempts = attempts.saturating_add(1);
            if attempts >= MAX_ARGUMENT_RETRIES {
                // R3: максимум 3 ретрая, дальше — текст ошибки в результат.
                let detail = arg_error.as_deref().unwrap_or(&last_error);
                return ToolResult {
                    tool_call_id: call.id.clone(),
                    name: call.name.clone(),
                    content: format!("tool error after {attempts} attempts: {detail}"),
                    is_error: true,
                };
            }
            // R3: ретрай с текстом ошибки (текст уйдёт в результат при отказе).
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Фейковая модель: пошагово отдаёт заготовленные ответы, запоминая историю.
    /// Когда заготовленные ответы кончились, повторяет последний — тесты
    /// контролируют и «сколько раз ответить X», и «зациклиться на ответе».
    struct FakeModel {
        steps: std::sync::Mutex<Vec<StepResponse>>,
        last: std::sync::Mutex<Option<StepResponse>>,
        history: std::sync::Mutex<Vec<Message>>,
    }

    impl FakeModel {
        fn new(steps: Vec<StepResponse>) -> Arc<Self> {
            let last = steps.last().cloned();
            Arc::new(Self {
                steps: std::sync::Mutex::new(steps),
                last: std::sync::Mutex::new(last),
                history: std::sync::Mutex::new(Vec::new()),
            })
        }

        fn history(&self) -> Vec<Message> {
            self.history.lock().map(|h| h.clone()).unwrap_or_default()
        }
    }

    #[async_trait]
    impl Model for FakeModel {
        async fn step(
            &self,
            messages: &[Message],
            _token: &CancellationToken,
        ) -> anyhow::Result<StepResponse> {
            let _ = self
                .history
                .lock()
                .map(|mut h| h.extend(messages.iter().cloned()));
            let mut steps = self.steps.lock().unwrap();
            if let Some(next) = steps.pop() {
                let _ = self.last.lock().map(|mut l| *l = Some(next.clone()));
                return Ok(next);
            }
            // Модель исчерпала ответы: повторяем последний (или чистый
            // финальный текст, если ответов не было вовсе) — не паника.
            let last = self.last.lock().unwrap().clone();
            Ok(last.unwrap_or(StepResponse::Text("done".to_string())))
        }
    }

    /// Фейковый тул: считает вызовы, может падать заданное число раз подряд.
    struct FakeTool {
        name: &'static str,
        calls: std::sync::Mutex<usize>,
        fail_times: std::sync::Mutex<usize>,
    }

    impl FakeTool {
        fn new(name: &'static str) -> Arc<Self> {
            Arc::new(Self {
                name,
                calls: std::sync::Mutex::new(0),
                fail_times: std::sync::Mutex::new(0),
            })
        }

        fn call_count(&self) -> usize {
            *self.calls.lock().unwrap()
        }
    }

    #[async_trait]
    impl Tool for FakeTool {
        fn name(&self) -> &str {
            self.name
        }

        async fn call(
            &self,
            arguments: &str,
            _token: &CancellationToken,
        ) -> anyhow::Result<String> {
            *self.calls.lock().unwrap() += 1;
            let mut fail_times = self.fail_times.lock().unwrap();
            if *fail_times > 0 {
                *fail_times -= 1;
                anyhow::bail!("broken arguments: {arguments}");
            }
            Ok(format!("ok: {arguments}"))
        }
    }

    #[tokio::test]
    async fn agent_returns_text_directly() {
        let model = FakeModel::new(vec![StepResponse::Text("final answer".to_string())]);
        let agent = Agent::new(model, vec![]);
        let token = CancellationToken::new();
        let text = agent.run("hello", &token).await.unwrap();
        assert_eq!(text, "final answer");
    }

    #[tokio::test]
    async fn agent_loop_feeds_tool_result_and_continues() {
        let tool = FakeTool::new("echo");
        // Шаг 1: модель просит вызвать тул; шаг 2: финальный текст с учётом результата.
        let model = FakeModel::new(vec![
            StepResponse::Text("after tool: ok: {\"x\":1}".to_string()),
            StepResponse::ToolCalls(vec![ToolCall {
                id: "c1".to_string(),
                name: "echo".to_string(),
                arguments: "{\"x\":1}".to_string(),
            }]),
        ]);
        let agent = Agent::new(model.clone(), vec![tool.clone()]);
        let token = CancellationToken::new();
        let text = agent.run("run the tool", &token).await.unwrap();
        // Цикл исполнил тул и продолжил: финальный текст от второго шага модели.
        assert_eq!(text, "after tool: ok: {\"x\":1}");
        assert_eq!(tool.call_count(), 1);
        // Результат тула попал в историю (R2: результат -> продолжение).
        let history = model.history();
        assert!(history.iter().any(|m| m.role == "tool"));
        assert!(history.iter().any(|m| m.role == "assistant"));
    }

    #[tokio::test]
    async fn agent_loop_continues_after_multiple_tool_calls() {
        let tool = FakeTool::new("echo");
        let model = FakeModel::new(vec![
            StepResponse::Text("final after two tools".to_string()),
            StepResponse::ToolCalls(vec![
                ToolCall {
                    id: "c2".to_string(),
                    name: "echo".to_string(),
                    arguments: "2".to_string(),
                },
                ToolCall {
                    id: "c1".to_string(),
                    name: "echo".to_string(),
                    arguments: "1".to_string(),
                },
            ]),
        ]);
        let agent = Agent::new(model, vec![tool.clone()]);
        let token = CancellationToken::new();
        let text = agent.run("run both", &token).await.unwrap();
        assert_eq!(text, "final after two tools");
        assert_eq!(tool.call_count(), 2);
    }

    #[tokio::test]
    async fn agent_cancelled_before_run_returns_cancelled() {
        let model = FakeModel::new(vec![]);
        let agent = Agent::new(model, vec![]);
        let token = CancellationToken::new();
        token.cancel();
        let err = agent.run("hi", &token).await.unwrap_err();
        assert!(matches!(err, AgentError::Cancelled));
    }

    #[tokio::test]
    async fn agent_cancelled_mid_loop_returns_cancelled() {
        struct CancellingModel;

        #[async_trait]
        impl Model for CancellingModel {
            async fn step(
                &self,
                _messages: &[Message],
                token: &CancellationToken,
            ) -> anyhow::Result<StepResponse> {
                token.cancel();
                Ok(StepResponse::ToolCalls(vec![ToolCall {
                    id: "c1".to_string(),
                    name: "echo".to_string(),
                    arguments: "{}".to_string(),
                }]))
            }
        }

        let tool = FakeTool::new("echo");
        let agent = Agent::new(Arc::new(CancellingModel), vec![tool.clone()]);
        let token = CancellationToken::new();
        let err = agent.run("cancel mid loop", &token).await.unwrap_err();
        assert!(matches!(err, AgentError::Cancelled));
    }

    #[tokio::test]
    async fn agent_unknown_tool_is_clean_error_result() {
        let model = FakeModel::new(vec![
            StepResponse::Text("handled".to_string()),
            StepResponse::ToolCalls(vec![ToolCall {
                id: "c1".to_string(),
                name: "missing".to_string(),
                arguments: "{}".to_string(),
            }]),
        ]);
        let agent = Agent::new(model, vec![]);
        let token = CancellationToken::new();
        // Неизвестный тул не паникует и не валит цикл: текст ошибки уходит в
        // результат, цикл продолжается до финального текста.
        let text = agent.run("call missing", &token).await.unwrap();
        assert_eq!(text, "handled");
    }

    #[tokio::test]
    async fn agent_default_max_steps_is_40_and_exits_cleanly_no_hang() {
        // R5: по умолчанию лимит — MAX_AGENT_STEPS (40). Модель всегда просит
        // несуществующий тул: цикл не зависает, выходит чисто Err(MaxSteps(40)),
        // и модель дёргается ровно 40 раз (шаг = один проход цикла, не ретрай).
        struct CountingModel(std::sync::Mutex<usize>);

        #[async_trait]
        impl Model for CountingModel {
            async fn step(
                &self,
                _messages: &[Message],
                _token: &CancellationToken,
            ) -> anyhow::Result<StepResponse> {
                *self.0.lock().unwrap() += 1;
                Ok(StepResponse::ToolCalls(vec![ToolCall {
                    id: "c1".to_string(),
                    name: "loop".to_string(),
                    arguments: "{}".to_string(),
                }]))
            }
        }

        let model = Arc::new(CountingModel(std::sync::Mutex::new(0)));
        let agent = Agent::new(model.clone(), vec![]);
        let token = CancellationToken::new();
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            agent.run("loop forever", &token),
        )
        .await;
        assert!(
            res.is_ok(),
            "R5: агент завис вместо чистого выхода по лимиту шагов"
        );
        let err = res.unwrap().unwrap_err();
        assert!(matches!(err, AgentError::MaxSteps(40)));
        assert_eq!(*model.0.lock().unwrap(), MAX_AGENT_STEPS);
    }

    #[tokio::test]
    async fn with_max_steps_zero_disables_limit() {
        // R5: `with_max_steps(0)` — без лимита; модель, которая после двух
        // вызовов тула возвращает финальный текст, завершается Ok, а не MaxSteps.
        struct ThenTextModel(std::sync::Mutex<usize>);

        #[async_trait]
        impl Model for ThenTextModel {
            async fn step(
                &self,
                _messages: &[Message],
                _token: &CancellationToken,
            ) -> anyhow::Result<StepResponse> {
                let mut n = self.0.lock().unwrap();
                *n += 1;
                if *n <= 2 {
                    Ok(StepResponse::ToolCalls(vec![ToolCall {
                        id: "c1".to_string(),
                        name: "loop".to_string(),
                        arguments: "{}".to_string(),
                    }]))
                } else {
                    Ok(StepResponse::Text("done after two tools".to_string()))
                }
            }
        }

        let model = Arc::new(ThenTextModel(std::sync::Mutex::new(0)));
        let agent = Agent::new(model, vec![]).with_max_steps(0);
        let token = CancellationToken::new();
        let text = agent.run("no limit", &token).await.unwrap();
        assert_eq!(text, "done after two tools");
    }

    #[tokio::test]
    async fn agent_max_steps_clean_exit_no_hang() {
        // Модель всегда просит тул, которого нет: цикл ограничен лимитом шагов,
        // выходит чисто (Err(MaxSteps)), не зависает.
        let model = FakeModel::new(vec![StepResponse::ToolCalls(vec![ToolCall {
            id: "c1".to_string(),
            name: "loop".to_string(),
            arguments: "{}".to_string(),
        }])]);
        let agent = Agent::new(model, vec![]).with_max_steps(5);
        let token = CancellationToken::new();
        let err = agent.run("loop", &token).await.unwrap_err();
        assert!(matches!(err, AgentError::MaxSteps(5)));
    }

    #[tokio::test]
    async fn agent_retries_broken_arguments_max_three_no_panic() {
        // R3: тул падает первые 2 раза (битый JSON), на 3-й отвечает.
        let tool = FakeTool::new("echo");
        *tool.fail_times.lock().unwrap() = 2;
        // Модель: шаг 1 — вызов тула (падает 2 раза, на 3-й отвечает), шаг 2 — текст.
        let model = FakeModel::new(vec![
            StepResponse::Text("final after retry".to_string()),
            StepResponse::ToolCalls(vec![ToolCall {
                id: "c1".to_string(),
                name: "echo".to_string(),
                arguments: "{\"x\":1}".to_string(),
            }]),
        ]);
        let agent = Agent::new(model, vec![tool.clone()]);
        let token = CancellationToken::new();
        let text = agent.run("retry", &token).await.unwrap();
        assert_eq!(text, "final after retry");
        assert_eq!(tool.call_count(), 3);
    }

    #[tokio::test]
    async fn agent_broken_arguments_gives_up_after_three_with_error_text() {
        // R3: тул падает всегда — после 3 ретраев в результат уходит текст
        // ошибки, цикл не паникует и не ретраит бесконечно.
        let tool = FakeTool::new("echo");
        *tool.fail_times.lock().unwrap() = 100;
        // Модель: шаг 1 — вызов тула (3 ретрая -> текст ошибки в результат),
        // шаг 2 — финальный текст.
        let model = FakeModel::new(vec![
            StepResponse::Text("final after give-up".to_string()),
            StepResponse::ToolCalls(vec![ToolCall {
                id: "c1".to_string(),
                name: "echo".to_string(),
                arguments: "{\"x\":1}".to_string(),
            }]),
        ]);
        let agent = Agent::new(model.clone(), vec![tool.clone()]);
        let token = CancellationToken::new();
        let text = agent.run("give-up", &token).await.unwrap();
        assert_eq!(text, "final after give-up");
        assert_eq!(tool.call_count(), 3);
        let history = model.history();
        let tool_msg = history.iter().find(|m| m.role == "tool").unwrap();
        let parsed: ToolResult = serde_json::from_str(&tool_msg.content).unwrap();
        assert!(parsed.is_error);
        assert!(parsed.content.contains("tool error after 3 attempts"));
    }

    #[tokio::test]
    async fn agent_broken_json_arguments_yield_error_result_no_panic() {
        // R3: битый JSON в аргументах тула — не паника и не успех. Агент сам
        // валидирует JSON; текст ошибки («arguments: invalid json: ...»)
        // уходит в результат тула с is_error, ретраи считаются до 3, цикл
        // продолжается до финального текста (модель видит ошибку).
        let tool = FakeTool::new("echo");
        // Тул сам по себе не падает: без валидации агента он бы вернул Ok.
        let model = FakeModel::new(vec![
            StepResponse::Text("final after broken json".to_string()),
            StepResponse::ToolCalls(vec![ToolCall {
                id: "c1".to_string(),
                name: "echo".to_string(),
                arguments: "{x:1}".to_string(), // битый JSON
            }]),
        ]);
        let agent = Agent::new(model.clone(), vec![tool.clone()]);
        let token = CancellationToken::new();
        let text = agent.run("broken json", &token).await.unwrap();
        assert_eq!(text, "final after broken json");
        assert_eq!(tool.call_count(), MAX_ARGUMENT_RETRIES);
        let history = model.history();
        let tool_msg = history.iter().find(|m| m.role == "tool").unwrap();
        let parsed: ToolResult = serde_json::from_str(&tool_msg.content).unwrap();
        assert!(parsed.is_error);
        assert!(parsed.content.contains("arguments: invalid json"));
        assert!(parsed.content.contains("tool error after 3 attempts"));
    }

    #[tokio::test]
    async fn agent_cancellation_interrupts_model_step_that_ignores_token() {
        // Модель, которая не проверяет токен и висит: select в цикле обязан
        // вернуть Cancelled сразу после отмены, а не ждать шаг вечно.
        struct HangingModel;

        #[async_trait]
        impl Model for HangingModel {
            async fn step(
                &self,
                _messages: &[Message],
                _token: &CancellationToken,
            ) -> anyhow::Result<StepResponse> {
                std::future::pending::<anyhow::Result<StepResponse>>().await
            }
        }

        let agent = Agent::new(Arc::new(HangingModel), vec![]);
        let token = CancellationToken::new();
        let task_token = token.clone();
        let handle = tokio::spawn(async move { agent.run("hang", &task_token).await });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        token.cancel();
        let joined = tokio::time::timeout(std::time::Duration::from_secs(1), handle)
            .await
            .expect("R2/R7: отмена не прервала висящий шаг модели");
        let result = joined.expect("agent task panicked");
        assert!(matches!(result, Err(AgentError::Cancelled)));
    }

    #[tokio::test]
    async fn run_conversation_keeps_history_and_appends_turns() {
        let model = FakeModel::new(vec![
            StepResponse::Text("second answer".to_string()),
            StepResponse::Text("first answer".to_string()),
        ]);
        let agent = Agent::new(model.clone(), vec![]);
        let token = CancellationToken::new();
        let mut history = Vec::new();

        let first = agent
            .run_conversation(&mut history, "first question", &token)
            .await
            .unwrap();
        assert_eq!(first, "first answer");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].role, "user");
        assert_eq!(history[0].content, "first question");
        assert_eq!(history[1].role, "assistant");
        assert_eq!(history[1].content, "first answer");

        let second = agent
            .run_conversation(&mut history, "second question", &token)
            .await
            .unwrap();
        assert_eq!(second, "second answer");
        assert_eq!(history.len(), 4);
        // Второй шаг модели видел всю предыдущую историю (R2).
        let seen = model.history();
        assert!(seen.iter().any(|m| m.content == "first question"));
        assert!(seen.iter().any(|m| m.content == "first answer"));
        assert!(seen.iter().any(|m| m.content == "second question"));
    }

    #[tokio::test]
    async fn agent_broken_json_arguments_cancelled_no_panic() {
        // R3: отмена во время ретраев по битым аргументам — чистый выход,
        // не паника и не зависание.
        let tool = FakeTool::new("echo");
        let token = CancellationToken::new();
        let model = FakeModel::new(vec![StepResponse::ToolCalls(vec![ToolCall {
            id: "c1".to_string(),
            name: "echo".to_string(),
            arguments: "{x:1}".to_string(), // битый JSON
        }])]);
        let agent = Agent::new(model, vec![tool.clone()]);
        token.cancel();
        // Модель уже вернула вызов тула на первом шаге — отмена проверяется
        // внутри цикла исполнения тула до первого вызова.
        let err = agent
            .run("cancel with broken json", &token)
            .await
            .unwrap_err();
        assert!(matches!(err, AgentError::Cancelled));
    }

    /// Модель с полным `StepOutput`: reasoning + preamble + ответ.
    struct FakeOutputModel {
        outputs: std::sync::Mutex<Vec<StepOutput>>,
        seen_messages: std::sync::Mutex<Vec<Message>>,
    }

    impl FakeOutputModel {
        fn new(outputs: Vec<StepOutput>) -> Arc<Self> {
            Arc::new(Self {
                outputs: std::sync::Mutex::new(outputs),
                seen_messages: std::sync::Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl Model for FakeOutputModel {
        async fn step(
            &self,
            _messages: &[Message],
            _token: &CancellationToken,
        ) -> anyhow::Result<StepResponse> {
            anyhow::bail!("step() must not be called when step_with_output() is overridden")
        }

        async fn step_with_output(
            &self,
            messages: &[Message],
            _token: &CancellationToken,
        ) -> anyhow::Result<StepOutput> {
            if let Ok(mut seen) = self.seen_messages.lock() {
                seen.clear();
                seen.extend_from_slice(messages);
            }
            let mut outputs = self
                .outputs
                .lock()
                .map_err(|_| anyhow::anyhow!("outputs poisoned"))?;
            if outputs.is_empty() {
                return Ok(StepOutput {
                    response: StepResponse::Text("done".to_string()),
                    reasoning: String::new(),
                    preamble: String::new(),
                });
            }
            Ok(outputs.remove(0))
        }
    }

    #[tokio::test]
    async fn progress_events_are_ordered_and_reasoning_is_not_in_history() {
        let model = FakeOutputModel::new(vec![
            StepOutput {
                response: StepResponse::ToolCalls(vec![ToolCall {
                    id: "c1".to_string(),
                    name: "echo".to_string(),
                    arguments: r#"{"x":1}"#.to_string(),
                }]),
                reasoning: "думаю".to_string(),
                preamble: "сейчас вызову".to_string(),
            },
            StepOutput {
                response: StepResponse::Text("final".to_string()),
                reasoning: "итог".to_string(),
                preamble: String::new(),
            },
        ]);
        let tool = FakeTool::new("echo");
        // R3: два падения тула до успеха — событие результата всё равно одно.
        *tool.fail_times.lock().unwrap() = 2;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let agent = Agent::new(model.clone(), vec![tool]).with_events(tx);
        let token = CancellationToken::new();
        let mut history = Vec::new();
        let text = agent
            .run_conversation(&mut history, "hi", &token)
            .await
            .unwrap();
        assert_eq!(text, "final");

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert_eq!(
            events,
            vec![
                AgentEvent::Reasoning("думаю".to_string()),
                AgentEvent::Preamble("сейчас вызову".to_string()),
                AgentEvent::ToolCallStarted {
                    name: "echo".to_string(),
                    arguments: r#"{"x":1}"#.to_string(),
                },
                AgentEvent::ToolResult {
                    name: "echo".to_string(),
                    content: r#"ok: {"x":1}"#.to_string(),
                    is_error: false,
                },
                AgentEvent::Reasoning("итог".to_string()),
            ]
        );

        // ADR 0003: reasoning/preamble не попали в историю модели.
        assert_eq!(history.len(), 4);
        assert!(history.iter().all(|m| !m.content.contains("думаю")
            && !m.content.contains("сейчас вызову")
            && !m.content.contains("итог")));
        // Второй шаг видел вызов и результат тула, но не display-only текст.
        let seen = model.seen_messages.lock().unwrap().clone();
        assert!(seen.iter().any(|m| m.role == "tool"));
        assert!(seen
            .iter()
            .all(|m| !m.content.contains("думаю") && !m.content.contains("сейчас вызову")));
    }

    /// Тул, который отменяет токен прямо во время вызова.
    struct CancelDuringCallTool;

    #[async_trait]
    impl Tool for CancelDuringCallTool {
        fn name(&self) -> &str {
            "slow"
        }

        async fn call(
            &self,
            _arguments: &str,
            token: &CancellationToken,
        ) -> anyhow::Result<String> {
            token.cancel();
            anyhow::bail!("cancelled")
        }
    }

    #[tokio::test]
    async fn cancellation_during_tool_call_emits_no_tool_result_event() {
        let model = FakeOutputModel::new(vec![StepOutput {
            response: StepResponse::ToolCalls(vec![ToolCall {
                id: "c1".to_string(),
                name: "slow".to_string(),
                arguments: "{}".to_string(),
            }]),
            reasoning: String::new(),
            preamble: String::new(),
        }]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let agent = Agent::new(model, vec![Arc::new(CancelDuringCallTool)]).with_events(tx);
        let token = CancellationToken::new();
        let err = agent.run("go", &token).await.unwrap_err();
        assert!(matches!(err, AgentError::Cancelled));
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert_eq!(
            events,
            vec![AgentEvent::ToolCallStarted {
                name: "slow".to_string(),
                arguments: "{}".to_string(),
            }]
        );
    }
}
