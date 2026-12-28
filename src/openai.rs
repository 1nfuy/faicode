//! OpenAI-совместимый провайдер: любой сервер с `/chat/completions`
//! (OpenAI, OpenRouter, Ollama, LM Studio, vLLM, llama.cpp и т. п.).
//!
//! Один шаг `Model::step` — POST на chat/completions с `stream: true`,
//! `Authorization: Bearer <api_key>` (если ключ задан) и описаниями
//! инструментов. Потоковые `delta.content` склеиваются в текст, потоковые
//! `delta.tool_calls` — в вызовы тулов (несколько вызовов различаются по
//! `index`, аргументы приходят кусками). Если сервер проигнорировал
//! `stream` и ответил обычным JSON — он тоже разбирается.
//!
//! Отмена через `CancellationToken` на каждом await (отправка, чтение тела,
//! ошибки) — чистый `Cancelled`, не зависание. Никаких unwrap/expect вне
//! тестов, никакого блокирующего IO в async.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::agent::{Message, Model, StepOutput, StepResponse, ToolCall, ToolResult};
use crate::provider::{function_specs, uuid_like};

/// Ошибки OpenAI-совместимого провайдера.
#[derive(Error, Debug)]
pub enum OpenAiError {
    #[error("api: {0}")]
    Api(String),
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("sse: {0}")]
    Sse(String),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, OpenAiError>;

/// Провайдер OpenAI-совместимого chat/completions API.
#[derive(Clone)]
pub struct OpenAiProvider {
    api_endpoint: String,
    api_key: String,
    model: String,
    temperature: f64,
    client: Client,
}

impl OpenAiProvider {
    /// Таймаут одного сетевого запроса по умолчанию (как у GigaChat).
    const REQ_TIMEOUT_SECS: u64 = 120;

    /// Собрать провайдера: endpoint — базовый URL (`https://host/v1`) или
    /// полный путь до `/chat/completions`; пустой ключ — без Authorization.
    pub fn new(api_endpoint: &str, api_key: &str) -> Self {
        Self {
            api_endpoint: api_endpoint.to_string(),
            api_key: api_key.to_string(),
            model: crate::config::OPENAI_DEFAULT_MODEL.to_string(),
            temperature: 0.7,
            client: Self::make_client(Self::REQ_TIMEOUT_SECS),
        }
    }

    /// Собрать провайдера из общих настроек.
    pub fn from_config(config: &crate::config::Config) -> Self {
        Self::new(&config.api_endpoint, &config.api_key)
            .with_model(&config.model)
            .with_temperature(config.temperature)
            .with_timeout_secs(config.timeout_secs)
    }

    /// Имя модели в теле запроса.
    pub fn with_model(mut self, model: &str) -> Self {
        self.model = model.to_string();
        self
    }

    /// temperature в теле запроса.
    pub fn with_temperature(mut self, temperature: f64) -> Self {
        self.temperature = temperature;
        self
    }

    /// Таймаут одного сетевого запроса: пересобирает внутренний клиент.
    pub fn with_timeout_secs(mut self, secs: u64) -> Self {
        self.client = Self::make_client(secs);
        self
    }

    fn make_client(timeout_secs: u64) -> Client {
        Client::builder()
            .timeout(Duration::from_secs(timeout_secs.max(1)))
            .build()
            .unwrap_or_else(|_| Client::new())
    }

    /// Полный URL chat/completions: базовый URL получает суффикс, полный
    /// путь остаётся как есть.
    pub fn chat_url(&self) -> String {
        chat_completions_url(&self.api_endpoint)
    }

    /// Тело запроса chat/completions: история, stream, temperature и
    /// (опционально) инструменты в формате OpenAI.
    fn request_body(&self, messages: &[Message], with_tools: bool) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": request_messages(messages),
            "stream": true,
            "temperature": self.temperature,
        });
        if with_tools {
            body["tools"] = tool_specs();
        }
        body
    }

    /// HTTP-запрос к chat/completions (без отправки: вызывающий кладёт его
    /// в `select!` с токеном).
    fn request(&self, body: &Value) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .post(self.chat_url())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "text/event-stream");
        let key = self.api_key.trim();
        if !key.is_empty() {
            request = request.header(AUTHORIZATION, format!("Bearer {key}"));
        }
        request.json(body)
    }

    /// Один шаг агента: стрим -> текст, reasoning, preamble и вызовы тулов.
    async fn step_inner(
        &self,
        messages: &[Message],
        token: &CancellationToken,
    ) -> Result<StepOutput> {
        if token.is_cancelled() {
            return Err(OpenAiError::Cancelled);
        }
        let body = self.request_body(messages, true);
        let request = self.request(&body).send();
        let mut resp = tokio::select! {
            _ = token.cancelled() => return Err(OpenAiError::Cancelled),
            result = request => result?,
        };
        let status = resp.status();
        if !status.is_success() {
            let text = tokio::select! {
                _ = token.cancelled() => return Err(OpenAiError::Cancelled),
                text = resp.text() => text.unwrap_or_default(),
            };
            return Err(OpenAiError::Api(format!(
                "api returned {}: {text}",
                status.as_u16()
            )));
        }

        // Некоторые серверы игнорируют stream и отвечают обычным JSON.
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !content_type.is_empty() && !content_type.contains("text/event-stream") {
            let body = tokio::select! {
                _ = token.cancelled() => return Err(OpenAiError::Cancelled),
                text = resp.text() => text.unwrap_or_default(),
            };
            return parse_completion_body(&body);
        }

        let mut text = String::new();
        let mut reasoning = String::new();
        let mut calls: BTreeMap<usize, CallAccumulator> = BTreeMap::new();
        let mut legacy: Option<CallAccumulator> = None;
        let mut buffer: Vec<u8> = Vec::new();
        loop {
            let chunk = tokio::select! {
                _ = token.cancelled() => return Err(OpenAiError::Cancelled),
                result = resp.chunk() => result?,
            };
            let Some(chunk) = chunk else {
                break;
            };
            buffer.extend_from_slice(&chunk);
            while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buffer.drain(..=pos).collect();
                let raw = &line[..line.len().saturating_sub(1)];
                let raw = String::from_utf8_lossy(raw);
                let raw = raw.trim_end_matches('\r');
                match handle_sse_line(raw, &mut text, &mut reasoning, &mut calls, &mut legacy)? {
                    SseLine::Continue => {}
                    SseLine::Done => return Ok(finish(text, reasoning, calls, legacy)),
                }
            }
        }
        // Последняя строка без перевода строки (обрыв/EOF).
        if !buffer.is_empty() {
            let raw = String::from_utf8_lossy(&buffer);
            let raw = raw.trim_end_matches('\r');
            if let SseLine::Done =
                handle_sse_line(raw, &mut text, &mut reasoning, &mut calls, &mut legacy)?
            {
                return Ok(finish(text, reasoning, calls, legacy));
            }
        }
        Ok(finish(text, reasoning, calls, legacy))
    }
}

#[async_trait]
impl Model for OpenAiProvider {
    async fn step(
        &self,
        messages: &[Message],
        token: &CancellationToken,
    ) -> anyhow::Result<StepResponse> {
        Ok(self.step_with_output(messages, token).await?.response)
    }

    async fn step_with_output(
        &self,
        messages: &[Message],
        token: &CancellationToken,
    ) -> anyhow::Result<StepOutput> {
        self.step_inner(messages, token)
            .await
            .map_err(|e| anyhow::anyhow!("provider: {e}"))
    }
}

/// Накопитель одного потокового вызова тула: id/имя приходят один раз,
/// аргументы — кусками JSON.
#[derive(Debug, Clone, Default)]
struct CallAccumulator {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

/// Итог разбора SSE-строки.
enum SseLine {
    Continue,
    Done,
}

#[derive(Deserialize, Default)]
struct SseEvent {
    #[serde(default)]
    choices: Vec<SseChoice>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Deserialize, Default)]
struct SseChoice {
    #[serde(default)]
    delta: Option<SseDelta>,
}

#[derive(Deserialize, Default)]
struct SseDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<SseToolCall>,
    /// Устаревший, но встречающийся у совместимых серверов формат.
    #[serde(default)]
    function_call: Option<SseFunction>,
}

#[derive(Deserialize, Default)]
struct SseToolCall {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<SseFunction>,
}

#[derive(Deserialize, Default)]
struct SseFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// Разобрать одну строку SSE и накопить текст/reasoning/вызовы.
fn handle_sse_line(
    line: &str,
    text: &mut String,
    reasoning: &mut String,
    calls: &mut BTreeMap<usize, CallAccumulator>,
    legacy: &mut Option<CallAccumulator>,
) -> Result<SseLine> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(SseLine::Continue);
    }
    let Some(data) = line.strip_prefix("data:") else {
        return Ok(SseLine::Continue);
    };
    let data = data.trim();
    if data.is_empty() {
        return Ok(SseLine::Continue);
    }
    if data == "[DONE]" {
        return Ok(SseLine::Done);
    }
    let event: SseEvent = serde_json::from_str(data)
        .map_err(|e| OpenAiError::Sse(format!("unparseable sse data: {e}: {data}")))?;
    if let Some(err) = event.error {
        return Err(OpenAiError::Sse(format!("sse error object: {err}")));
    }
    let Some(delta) = event.choices.into_iter().next().and_then(|c| c.delta) else {
        return Ok(SseLine::Continue);
    };
    if let Some(reasoning_content) = delta.reasoning_content {
        reasoning.push_str(&reasoning_content);
    }
    if let Some(reasoning_delta) = delta.reasoning {
        reasoning.push_str(&reasoning_delta);
    }
    if let Some(content) = delta.content {
        if !content.is_empty() {
            text.push_str(&content);
        }
    }
    for (position, call) in delta.tool_calls.into_iter().enumerate() {
        let index = call.index.unwrap_or(position);
        let accumulator = calls.entry(index).or_default();
        if let Some(id) = call.id.filter(|value| !value.is_empty()) {
            accumulator.id = Some(id);
        }
        if let Some(function) = call.function {
            apply_function_delta(accumulator, function);
        }
    }
    if let Some(function) = delta.function_call {
        apply_function_delta(
            legacy.get_or_insert_with(CallAccumulator::default),
            function,
        );
    }
    Ok(SseLine::Continue)
}

fn apply_function_delta(accumulator: &mut CallAccumulator, function: SseFunction) {
    if let Some(name) = function.name.filter(|value| !value.is_empty()) {
        // OpenAI присылает имя целиком один раз; повтор не дублируем.
        if accumulator.name.is_none() {
            accumulator.name = Some(name);
        }
    }
    if let Some(arguments) = function.arguments {
        accumulator.arguments.push_str(&arguments);
    }
}

/// Собрать итог шага из накопленного.
fn finish(
    text: String,
    reasoning: String,
    calls: BTreeMap<usize, CallAccumulator>,
    legacy: Option<CallAccumulator>,
) -> StepOutput {
    let mut out = Vec::new();
    for (index, accumulator) in calls {
        if let Some(name) = accumulator.name {
            out.push(ToolCall {
                id: accumulator.id.unwrap_or_else(|| format!("call_{index}")),
                name,
                arguments: arguments_or_empty(accumulator.arguments),
            });
        }
    }
    if let Some(accumulator) = legacy {
        if let Some(name) = accumulator.name {
            out.push(ToolCall {
                id: accumulator.id.unwrap_or_else(uuid_like),
                name,
                arguments: arguments_or_empty(accumulator.arguments),
            });
        }
    }
    if out.is_empty() {
        StepOutput {
            response: StepResponse::Text(text),
            reasoning,
            preamble: String::new(),
        }
    } else {
        // ADR 0003: content рядом с tool_calls — display-only preamble.
        StepOutput {
            response: StepResponse::ToolCalls(out),
            reasoning,
            preamble: text,
        }
    }
}

fn arguments_or_empty(arguments: String) -> String {
    if arguments.trim().is_empty() {
        "{}".to_string()
    } else {
        arguments
    }
}

/// Разобрать нестриминговый ответ chat/completions (сервер проигнорировал
/// `stream: true`).
fn parse_completion_body(body: &str) -> Result<StepOutput> {
    #[derive(Deserialize)]
    struct Completion {
        #[serde(default)]
        choices: Vec<CompletionChoice>,
        #[serde(default)]
        error: Option<Value>,
    }
    #[derive(Deserialize, Default)]
    struct CompletionChoice {
        #[serde(default)]
        message: Option<CompletionMessage>,
    }
    #[derive(Deserialize, Default)]
    struct CompletionMessage {
        #[serde(default)]
        content: Option<String>,
        #[serde(default)]
        reasoning_content: Option<String>,
        #[serde(default)]
        reasoning: Option<String>,
        #[serde(default)]
        tool_calls: Vec<SseToolCall>,
        #[serde(default)]
        function_call: Option<SseFunction>,
    }

    let parsed: Completion = serde_json::from_str(body)
        .map_err(|e| OpenAiError::Sse(format!("unparseable response body: {e}: {body}")))?;
    if let Some(err) = parsed.error {
        return Err(OpenAiError::Api(format!("api error object: {err}")));
    }
    let Some(message) = parsed
        .choices
        .into_iter()
        .next()
        .and_then(|choice| choice.message)
    else {
        return Ok(StepOutput {
            response: StepResponse::Text(String::new()),
            reasoning: String::new(),
            preamble: String::new(),
        });
    };
    let mut reasoning = String::new();
    if let Some(part) = message.reasoning_content {
        reasoning.push_str(&part);
    }
    if let Some(part) = message.reasoning {
        reasoning.push_str(&part);
    }
    let mut calls = BTreeMap::new();
    for (position, call) in message.tool_calls.into_iter().enumerate() {
        let index = call.index.unwrap_or(position);
        let mut accumulator = CallAccumulator {
            id: call.id.filter(|value| !value.is_empty()),
            ..Default::default()
        };
        if let Some(function) = call.function {
            apply_function_delta(&mut accumulator, function);
        }
        calls.insert(index, accumulator);
    }
    let legacy = message.function_call.map(|function| {
        let mut accumulator = CallAccumulator::default();
        apply_function_delta(&mut accumulator, function);
        accumulator
    });
    Ok(finish(
        message.content.unwrap_or_default(),
        reasoning,
        calls,
        legacy,
    ))
}

/// Базовый URL -> полный путь chat/completions. Полный путь (…/chat/
/// completions) остаётся без изменений.
fn chat_completions_url(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/chat/completions")
    }
}

/// История диалога в формате OpenAI: assistant-вызовы — `tool_calls`,
/// результаты тулов — `role: tool` с `tool_call_id`.
fn request_messages(messages: &[Message]) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        match message.role.as_str() {
            "assistant" => {
                if let Ok(calls) = serde_json::from_str::<Vec<ToolCall>>(&message.content) {
                    if !calls.is_empty() {
                        let calls: Vec<Value> = calls
                            .iter()
                            .map(|call| {
                                json!({
                                    "id": call.id,
                                    "type": "function",
                                    "function": {
                                        "name": call.name,
                                        "arguments": call.arguments,
                                    },
                                })
                            })
                            .collect();
                        out.push(json!({
                            "role": "assistant",
                            "content": Value::Null,
                            "tool_calls": calls,
                        }));
                        continue;
                    }
                }
                out.push(json!({ "role": "assistant", "content": message.content }));
            }
            "tool" => {
                let (id, content) = match serde_json::from_str::<ToolResult>(&message.content) {
                    Ok(result) => (result.tool_call_id, result.content),
                    Err(_) => (String::new(), message.content.clone()),
                };
                out.push(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": content,
                }));
            }
            role => out.push(json!({ "role": role, "content": message.content })),
        }
    }
    out
}

/// Инструменты в формате OpenAI: `[{"type":"function","function":{...}}]`.
fn tool_specs() -> Value {
    let functions = function_specs();
    let list: Vec<Value> = functions
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|function| json!({ "type": "function", "function": function }))
                .collect()
        })
        .unwrap_or_default();
    Value::Array(list)
}

const AUTHORIZATION: &str = "authorization";
const ACCEPT: &str = "accept";
const CONTENT_TYPE: &str = "content-type";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_url_accepts_base_url_and_full_path() {
        assert_eq!(
            chat_completions_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://localhost:11434/v1/chat/completions"),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://openrouter.ai/api/v1/"),
            "https://openrouter.ai/api/v1/chat/completions"
        );
    }

    #[test]
    fn request_body_uses_openai_tools_and_tool_messages() {
        let calls = vec![ToolCall {
            id: "call_1".to_string(),
            name: "read".to_string(),
            arguments: r#"{"path":"a.txt"}"#.to_string(),
        }];
        let result = ToolResult {
            tool_call_id: "call_1".to_string(),
            name: "read".to_string(),
            content: "hello".to_string(),
            is_error: false,
        };
        let messages = vec![
            Message {
                role: "user".to_string(),
                content: "read it".to_string(),
            },
            Message {
                role: "assistant".to_string(),
                content: serde_json::to_string(&calls).unwrap_or_default(),
            },
            Message {
                role: "tool".to_string(),
                content: serde_json::to_string(&result).unwrap_or_default(),
            },
        ];
        let provider = OpenAiProvider::new("http://localhost:1/v1", "k").with_model("m");
        let body = provider.request_body(&messages, true);
        assert_eq!(body["model"], "m");
        assert_eq!(body["stream"], true);
        let mapped = body["messages"].as_array().expect("messages array");
        assert_eq!(mapped[0]["role"], "user");
        assert_eq!(mapped[1]["role"], "assistant");
        assert_eq!(mapped[1]["tool_calls"][0]["id"], "call_1");
        assert_eq!(mapped[1]["tool_calls"][0]["type"], "function");
        assert_eq!(mapped[1]["tool_calls"][0]["function"]["name"], "read");
        assert_eq!(
            mapped[1]["tool_calls"][0]["function"]["arguments"],
            r#"{"path":"a.txt"}"#
        );
        assert_eq!(mapped[2]["role"], "tool");
        assert_eq!(mapped[2]["tool_call_id"], "call_1");
        assert_eq!(mapped[2]["content"], "hello");
        let tools = body["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 4);
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "read");

        let no_tools = provider.request_body(&messages, false);
        assert!(no_tools.get("tools").is_none());
    }

    #[test]
    fn streamed_tool_calls_accumulate_by_index() {
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut calls = BTreeMap::new();
        let mut legacy = None;
        let lines = [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"read","arguments":"{\"pa"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a.txt\"}"}},{"index":1,"id":"call_b","function":{"name":"list","arguments":"{}"}}]}}]}"#,
        ];
        for line in lines {
            let data = format!("data: {line}");
            assert!(matches!(
                handle_sse_line(&data, &mut text, &mut reasoning, &mut calls, &mut legacy),
                Ok(SseLine::Continue)
            ));
        }
        match finish(text, reasoning, calls, legacy).response {
            StepResponse::ToolCalls(calls) => {
                assert_eq!(calls.len(), 2);
                assert_eq!(calls[0].id, "call_a");
                assert_eq!(calls[0].name, "read");
                assert_eq!(calls[0].arguments, r#"{"path":"a.txt"}"#);
                assert_eq!(calls[1].id, "call_b");
                assert_eq!(calls[1].name, "list");
                assert_eq!(calls[1].arguments, "{}");
            }
            StepResponse::Text(text) => panic!("expected tool calls, got text: {text}"),
        }
    }

    #[test]
    fn legacy_function_call_and_text_are_supported() {
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut calls = BTreeMap::new();
        let mut legacy = None;
        let line = r#"{"choices":[{"delta":{"function_call":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}}]}"#;
        let line = format!("data: {line}");
        assert!(matches!(
            handle_sse_line(&line, &mut text, &mut reasoning, &mut calls, &mut legacy),
            Ok(SseLine::Continue)
        ));
        match finish(text, reasoning, calls, legacy).response {
            StepResponse::ToolCalls(calls) => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].name, "bash");
                assert_eq!(calls[0].arguments, r#"{"command":"ls"}"#);
            }
            StepResponse::Text(text) => panic!("expected tool call, got text: {text}"),
        }

        let mut text = String::new();
        let mut reasoning = String::new();
        let mut calls = BTreeMap::new();
        let mut legacy = None;
        for data in [
            r#"{"choices":[{"delta":{"content":"Hel"}}]}"#,
            r#"{"choices":[{"delta":{"content":"lo"}}]}"#,
        ] {
            let line = format!("data: {data}");
            assert!(matches!(
                handle_sse_line(&line, &mut text, &mut reasoning, &mut calls, &mut legacy),
                Ok(SseLine::Continue)
            ));
        }
        match finish(text, reasoning, calls, legacy).response {
            StepResponse::Text(text) => assert_eq!(text, "Hello"),
            StepResponse::ToolCalls(calls) => panic!("unexpected calls: {calls:?}"),
        }
    }

    #[test]
    fn streamed_reasoning_and_preamble_are_kept_display_only() {
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut calls = BTreeMap::new();
        let mut legacy = None;
        for data in [
            r#"{"choices":[{"delta":{"reasoning_content":"думаю "}}]}"#,
            r#"{"choices":[{"delta":{"reasoning":"ещё"}}]}"#,
            r#"{"choices":[{"delta":{"content":"сейчас прочитаю"}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}]}}]}"#,
        ] {
            let line = format!("data: {data}");
            assert!(matches!(
                handle_sse_line(&line, &mut text, &mut reasoning, &mut calls, &mut legacy),
                Ok(SseLine::Continue)
            ));
        }
        let output = finish(text, reasoning, calls, legacy);
        assert_eq!(output.reasoning, "думаю ещё");
        assert_eq!(output.preamble, "сейчас прочитаю");
        assert!(matches!(output.response, StepResponse::ToolCalls(calls) if calls.len() == 1));
    }

    #[test]
    fn non_streaming_response_body_is_parsed() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"plain answer"}}]}"#;
        match parse_completion_body(body).expect("parsed").response {
            StepResponse::Text(text) => assert_eq!(text, "plain answer"),
            StepResponse::ToolCalls(calls) => panic!("unexpected calls: {calls:?}"),
        }

        let body = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}]}}]}"#;
        match parse_completion_body(body).expect("parsed").response {
            StepResponse::ToolCalls(calls) => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].id, "c1");
                assert_eq!(calls[0].name, "read");
                assert_eq!(calls[0].arguments, r#"{"path":"a.txt"}"#);
            }
            StepResponse::Text(text) => panic!("expected tool call, got text: {text}"),
        }

        let body = r#"{"choices":[{"message":{"role":"assistant","content":"сейчас","reasoning_content":"думаю","tool_calls":[{"id":"c2","type":"function","function":{"name":"list","arguments":"{}"}}]}}]}"#;
        let output = parse_completion_body(body).expect("parsed");
        assert_eq!(output.reasoning, "думаю");
        assert_eq!(output.preamble, "сейчас");
        assert!(matches!(output.response, StepResponse::ToolCalls(calls) if calls.len() == 1));

        let err = parse_completion_body(r#"{"error":{"message":"no key"}}"#).unwrap_err();
        assert!(err.to_string().contains("no key"));
    }

    #[test]
    fn cancelled_token_is_cancelled_before_network() {
        let provider = OpenAiProvider::new("http://127.0.0.1:1/v1", "");
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        let token = CancellationToken::new();
        token.cancel();
        let err = runtime
            .block_on(provider.step(
                &[Message {
                    role: "user".to_string(),
                    content: "hi".to_string(),
                }],
                &token,
            ))
            .unwrap_err();
        assert!(err.to_string().contains("cancelled"));
    }

    // ------------------------------------------------------------------
    // Локальный mock HTTP-сервер: реальный сетевой путь без внешней сети.
    // ------------------------------------------------------------------

    /// Ответить на одно соединение заданным сырым HTTP-ответом. Если задан
    /// `require_bearer`, запрос без нужного Authorization получает 401.
    async fn spawn_server(
        response: String,
        require_bearer: Option<&'static str>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("mock listener bind");
        let addr = listener.local_addr().expect("mock listener addr");
        let handle = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16 * 1024];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let authorized = require_bearer
                    .map(|bearer| {
                        request
                            .contains(&format!("authorization: bearer {}", bearer.to_lowercase()))
                    })
                    .unwrap_or(true);
                let reply = if authorized {
                    response.into_bytes()
                } else {
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                };
                let _ = socket.write_all(&reply).await;
                let _ = socket.flush().await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{addr}"), handle)
    }

    fn sse_response(events: &[String]) -> String {
        let mut body = String::from(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        );
        for event in events {
            body.push_str("data: ");
            body.push_str(event);
            body.push_str("\n\n");
        }
        body
    }

    #[tokio::test]
    async fn step_streams_text_with_bearer_and_openai_endpoint() {
        let events = vec![
            json!({"choices":[{"delta":{"content":"Hel"}}]}).to_string(),
            json!({"choices":[{"delta":{"content":"lo"}}]}).to_string(),
            "[DONE]".to_string(),
        ];
        let (url, server) = spawn_server(sse_response(&events), Some("sk-test")).await;
        let provider = OpenAiProvider::new(&format!("{url}/v1"), "sk-test").with_timeout_secs(5);
        let token = CancellationToken::new();
        let step = provider
            .step(
                &[Message {
                    role: "user".to_string(),
                    content: "hi".to_string(),
                }],
                &token,
            )
            .await
            .expect("step ok");
        match step {
            StepResponse::Text(text) => assert_eq!(text, "Hello"),
            StepResponse::ToolCalls(calls) => panic!("unexpected calls: {calls:?}"),
        }
        let _ = server.await;
    }

    #[tokio::test]
    async fn step_assembles_openai_tool_calls_for_agent_loop() {
        let events = vec![
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read","arguments":"{\"pa"}}]}}]})
                .to_string(),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a.txt\"}"}}]}}]})
                .to_string(),
            "[DONE]".to_string(),
        ];
        let (url, server) = spawn_server(sse_response(&events), Some("k")).await;
        let provider = OpenAiProvider::new(&format!("{url}/v1"), "k").with_timeout_secs(5);
        let token = CancellationToken::new();
        let step = provider
            .step(
                &[Message {
                    role: "user".to_string(),
                    content: "read a.txt".to_string(),
                }],
                &token,
            )
            .await
            .expect("step ok");
        match step {
            StepResponse::ToolCalls(calls) => {
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].id, "call_1");
                assert_eq!(calls[0].name, "read");
                assert_eq!(calls[0].arguments, r#"{"path":"a.txt"}"#);
            }
            StepResponse::Text(text) => panic!("expected tool call, got text: {text}"),
        }
        let _ = server.await;
    }

    #[tokio::test]
    async fn missing_bearer_is_reported_not_silent() {
        let events = vec![json!({"choices":[{"delta":{"content":"x"}}]}).to_string()];
        let (url, server) = spawn_server(sse_response(&events), Some("right")).await;
        let provider = OpenAiProvider::new(&format!("{url}/v1"), "wrong").with_timeout_secs(5);
        let token = CancellationToken::new();
        let err = provider
            .step(
                &[Message {
                    role: "user".to_string(),
                    content: "hi".to_string(),
                }],
                &token,
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("401"), "got: {err}");
        let _ = server.await;
    }

    #[tokio::test]
    async fn non_streaming_http_response_is_accepted() {
        let body = json!({
            "choices": [{"message": {"role": "assistant", "content": "json answer"}}]
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (url, server) = spawn_server(response, None).await;
        let provider = OpenAiProvider::new(&format!("{url}/v1"), "").with_timeout_secs(5);
        let token = CancellationToken::new();
        let step = provider
            .step(
                &[Message {
                    role: "user".to_string(),
                    content: "hi".to_string(),
                }],
                &token,
            )
            .await
            .expect("step ok");
        match step {
            StepResponse::Text(text) => assert_eq!(text, "json answer"),
            StepResponse::ToolCalls(calls) => panic!("unexpected calls: {calls:?}"),
        }
        let _ = server.await;
    }
}
