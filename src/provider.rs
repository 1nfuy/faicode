//! Provider (R1): OAuth-токен GigaChat и SSE-стрим текста по кускам.
//!
//! - `ensure_token`: OAuth-обмен `client_id:client_secret` (Basic) на
//!   `access_token` GigaChat; кэш в памяти, досрочное обновление за `leeway`
//!   до истечения `expires_at`.
//! - `stream_text`: POST на chat/completions с `stream: true` и
//!   `Authorization: Bearer`, чтение SSE по мере прихода через
//!   `Response::chunk()` (настоящий стрим, не «дождаться всего тела»),
//!   выдача текстовых кусков `choices[0].delta.content` pull-стримом.
//! - `Model::step` для агента (R2/R6): шлёт всю историю диалога и описания
//!   инструментов (`functions`), собирает потоковые `function_call`-дельты и
//!   возвращает либо финальный текст, либо вызов тула — агентский цикл
//!   «модель -> тул -> результат -> продолжение» работает с реальным API.
//!
//! Отмена через CancellationToken: отменённый стрим закрывает канал чистым
//! `Err(Cancelled)`, зависания нет (чтение тела — в `select!` с токеном).
//! Никаких unwrap/expect вне тестов, никакого блокирующего IO в async.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent::{Message, Model, StepOutput, StepResponse, ToolCall, ToolResult};

/// Ошибки провайдера (R1).
#[derive(Error, Debug)]
pub enum ProviderError {
    #[error("oauth: {0}")]
    OAuth(String),
    #[error("api: {0}")]
    Api(String),
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cancelled")]
    Cancelled,
    #[error("sse: {0}")]
    Sse(String),
}

pub type Result<T> = std::result::Result<T, ProviderError>;

/// Ответ OAuth-эндпоинта GigaChat. `expires_at` приходит в миллисекундах
/// Unix-времени; нормализуем в секунды при кэшировании.
#[derive(Deserialize)]
struct OAuthResponse {
    access_token: String,
    expires_at: Option<u64>,
}

/// Строка SSE-потока chat/completions.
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
    function_call: Option<SseFunctionCall>,
}

#[derive(Deserialize, Default)]
struct SseFunctionCall {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// Событие внутреннего SSE-канала: текст, reasoning и/или дельта вызова функции.
#[derive(Debug, Clone)]
enum StreamEvent {
    Delta {
        content: Option<String>,
        reasoning: Option<String>,
        function_call: Option<FunctionCallDelta>,
    },
}

/// Дельта `function_call` GigaChat: имя приходит целиком, аргументы — по
/// кускам JSON, которые нужно склеить.
#[derive(Debug, Clone, Default)]
struct FunctionCallDelta {
    name: Option<String>,
    arguments: Option<String>,
}

/// Кэш токена: (токен, unix-секунды истечения).
type TokenCache = Arc<Mutex<Option<(String, u64)>>>;

/// Провайдер GigaChat (R1).
#[derive(Clone)]
pub struct GigaChatProvider {
    basic_auth: String,
    auth_endpoint: String,
    api_endpoint: String,
    client: reqwest::Client,
    cache: TokenCache,
    leeway_secs: u64,
    model: String,
    temperature: f64,
}

impl GigaChatProvider {
    /// Таймаут одного сетевого запроса провайдера (R1/R8): рвёт висящее
    /// соединение чистым `Err` за 120с — «не зависание» из R5/R8, не паника.
    const REQ_TIMEOUT_SECS: u64 = 120;

    /// OAuth-scope GigaChat (физлица/ИП).
    const SCOPE: &'static str = "GIGACHAT_API_PERS";

    /// Собрать провайдера из `client_id` и `client_secret` (модель по умолчанию
    /// `GigaChat-Pro`, temperature 0.7, таймаут запроса 120с).
    pub fn new(client_id: &str, client_secret: &str) -> Self {
        Self {
            basic_auth: base64_of(&format!("{client_id}:{client_secret}")),
            auth_endpoint: "https://ngw.devices.sberbank.ru:9443/api/v2/oauth".to_string(),
            api_endpoint: "https://gigachat.devices.sberbank.ru/api/v1/chat/completions"
                .to_string(),
            client: Self::make_client(Self::REQ_TIMEOUT_SECS),
            cache: Arc::new(Mutex::new(None)),
            leeway_secs: 120,
            model: "GigaChat-Pro".to_string(),
            temperature: 0.7,
        }
    }

    /// Собрать провайдера из собранных настроек ([`crate::config::Config`]).
    pub fn from_config(config: &crate::config::Config) -> Self {
        Self::new(&config.client_id, &config.client_secret)
            .with_endpoints(&config.auth_endpoint, &config.api_endpoint)
            .with_model(&config.model)
            .with_temperature(config.temperature)
            .with_leeway_secs(config.leeway_secs)
            .with_timeout_secs(config.timeout_secs)
    }

    /// Имя модели в теле запроса (R1).
    pub fn with_model(mut self, model: &str) -> Self {
        self.model = model.to_string();
        self
    }

    /// temperature в теле запроса (R1).
    pub fn with_temperature(mut self, temperature: f64) -> Self {
        self.temperature = temperature;
        self
    }

    /// Таймаут одного сетевого запроса (R1/R8): пересобирает внутренний клиент.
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

    /// Переопределить эндпоинты (stage / тесты).
    pub fn with_endpoints(mut self, auth_endpoint: &str, api_endpoint: &str) -> Self {
        self.auth_endpoint = auth_endpoint.to_string();
        self.api_endpoint = api_endpoint.to_string();
        self
    }

    /// Запас до истечения токена, при котором обновляем заранее.
    pub fn with_leeway_secs(mut self, secs: u64) -> Self {
        self.leeway_secs = secs;
        self
    }

    /// Сбросить кэш токена.
    pub fn clear_token_cache(&self) {
        let _ = self.cache.lock().map(|mut c| *c = None);
    }

    /// Валидный токен: кэш, если жив, иначе OAuth-обмен.
    ///
    /// Сеть только через async reqwest; блокирующего IO нет. Отмена через
    /// `token` даёт `Err(Cancelled)` до и во время запроса (чтение тела тоже
    /// под `select!`, зависания нет).
    pub async fn ensure_token(&self, token: &CancellationToken) -> Result<String> {
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if let Some(hit) = self.cached_token() {
            return Ok(hit);
        }
        let request = self
            .client
            .post(&self.auth_endpoint)
            .header(AUTHORIZATION, format!("Basic {}", self.basic_auth))
            .header(RQUID, uuid_like())
            .header(ACCEPT, "application/json")
            .form(&[("scope", Self::SCOPE)])
            .send();
        let resp = tokio::select! {
            _ = token.cancelled() => return Err(ProviderError::Cancelled),
            result = request => result?,
        };
        let status = resp.status();
        if !status.is_success() {
            let body = tokio::select! {
                _ = token.cancelled() => return Err(ProviderError::Cancelled),
                text = resp.text() => text.unwrap_or_default(),
            };
            return Err(ProviderError::OAuth(format!(
                "oauth endpoint returned {status}: {body}"
            )));
        }
        let parsed: OAuthResponse = tokio::select! {
            _ = token.cancelled() => return Err(ProviderError::Cancelled),
            result = resp.json() => result?,
        };
        if parsed.access_token.is_empty() {
            return Err(ProviderError::OAuth("empty access_token".to_string()));
        }
        let now = unix_secs();
        let exp = parsed
            .expires_at
            .map(|raw| normalize_expires_at(raw, now))
            .unwrap_or_else(|| now.saturating_add(1800));
        let _ = self
            .cache
            .lock()
            .map(|mut c| *c = Some((parsed.access_token.clone(), exp)));
        Ok(parsed.access_token)
    }

    /// SSE-стрим текста по кускам (R1).
    ///
    /// Возвращает pull-стрим `SseStream`: `stream.next().await ->
    /// Option<Result<String>>` отдаёт каждый непустой `delta.content`
    /// отдельным куском. `[DONE]`, конец ответа и дроп потребителя закрывают
    /// канал чистым `None`; отмена `token` даёт `Err(Cancelled)` последним
    /// элементом — чистый выход, не зависание. Сеть — только async reqwest;
    /// `Authorization: Bearer` берётся из OAuth (`ensure_token`).
    pub fn stream_text(&self, prompt: &str, token: &CancellationToken) -> Result<SseStream> {
        let messages = vec![Message {
            role: "user".to_string(),
            content: prompt.to_string(),
        }];
        let body = self.request_body(&messages, false);
        let rx = self.start_stream(body, token)?;
        Ok(SseStream { rx })
    }

    /// Тело запроса chat/completions: история диалога, stream и (опционально)
    /// описания инструментов R6 для function calling.
    fn request_body(&self, messages: &[Message], with_functions: bool) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": request_messages(messages),
            "stream": true,
            "temperature": self.temperature,
        });
        if with_functions {
            body["functions"] = function_specs();
        }
        body
    }

    /// Запустить фоновый SSE-продюсер: OAuth-токен -> HTTP-стрим -> канал.
    /// Ошибки (OAuth, HTTP, битый SSE, отмена) приходят одним элементом
    /// канала, после чего канал закрывается — потребитель не зависает.
    fn start_stream(
        &self,
        body: Value,
        token: &CancellationToken,
    ) -> Result<mpsc::UnboundedReceiver<Result<StreamEvent>>> {
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let provider = self.clone();
        let token = token.clone();

        tokio::spawn(async move {
            let result = async {
                let bearer = provider.ensure_token(&token).await?;
                Self::run_stream(
                    provider.client.clone(),
                    provider.api_endpoint.clone(),
                    bearer,
                    body,
                    tx.clone(),
                    token.clone(),
                )
                .await
            }
            .await;
            match result {
                Ok(()) => {}
                Err(ProviderError::Cancelled) => {
                    let _ = tx.send(Err(ProviderError::Cancelled));
                }
                Err(e) => {
                    // Одна запись с причиной, затем дроп tx закрывает канал.
                    let _ = tx.send(Err(e));
                }
            }
        });

        Ok(rx)
    }

    /// Тело SSE-читателя: живёт в своём таске, пишет куски в канал.
    ///
    /// Читает ответ по мере прихода (`Response::chunk`) в `select!` с токеном,
    /// собирает строки из байтового буфера (UTF-8 может разрезаться между
    /// чанками — режем по ASCII-переводу строки и декодируем целую строку) и
    /// отправляет каждую дельту в канал.
    async fn run_stream(
        client: reqwest::Client,
        api_endpoint: String,
        bearer: String,
        body: Value,
        tx: mpsc::UnboundedSender<Result<StreamEvent>>,
        token: CancellationToken,
    ) -> Result<()> {
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let request = client
            .post(&api_endpoint)
            .header(AUTHORIZATION, format!("Bearer {bearer}"))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "text/event-stream")
            .json(&body)
            .send();
        let mut resp = tokio::select! {
            _ = token.cancelled() => return Err(ProviderError::Cancelled),
            result = request => result?,
        };
        let status = resp.status();
        if !status.is_success() {
            let text = tokio::select! {
                _ = token.cancelled() => return Err(ProviderError::Cancelled),
                text = resp.text() => text.unwrap_or_default(),
            };
            return Err(ProviderError::Api(format!(
                "api returned {}: {text}",
                status.as_u16()
            )));
        }

        let mut buffer: Vec<u8> = Vec::new();
        loop {
            if tx.is_closed() {
                // Потребитель дропнут — чистый выход, не зависание.
                return Ok(());
            }
            let chunk = tokio::select! {
                _ = token.cancelled() => return Err(ProviderError::Cancelled),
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
                match Self::handle_sse_line(raw, &tx)? {
                    SseLine::Continue => {}
                    SseLine::Done => return Ok(()),
                }
            }
        }
        // Последняя строка без завершающего перевода строки (обрыв/EOF).
        if !buffer.is_empty() {
            let raw = String::from_utf8_lossy(&buffer);
            if let SseLine::Done = Self::handle_sse_line(raw.trim_end_matches('\r'), &tx)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Разобрать одну строку SSE и отправить дельту в канал.
    fn handle_sse_line(
        line: &str,
        tx: &mpsc::UnboundedSender<Result<StreamEvent>>,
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
        if let Some(event) = parse_sse_data(data)? {
            if tx.send(Ok(event)).is_err() {
                // Потребитель дропнут — закрываем стрим чисто.
                return Ok(SseLine::Done);
            }
        }
        Ok(SseLine::Continue)
    }

    fn cached_token(&self) -> Option<String> {
        let guard = self.cache.lock().ok()?;
        let (t, exp) = guard.as_ref()?;
        if unix_secs().saturating_add(self.leeway_secs) < *exp {
            Some(t.clone())
        } else {
            None
        }
    }

    /// Тестовый сид кэша токена: позволяет гонять `Model::step` против
    /// локального mock-сервера без OAuth-раунда.
    #[cfg(test)]
    fn seed_token(&self, value: &str, expires_at: u64) {
        let _ = self
            .cache
            .lock()
            .map(|mut c| *c = Some((value.to_string(), expires_at)));
    }
}

/// Провайдер из настроек: `gigachat` (по умолчанию) или `openai` — любой
/// OpenAI-совместимый chat/completions (`config.provider` уже канонизирован
/// при загрузке). Ошибка — текст для CLI/headless, не паника.
pub fn build_model(config: &crate::config::Config) -> std::result::Result<Arc<dyn Model>, String> {
    match config.provider.as_str() {
        "gigachat" => Ok(Arc::new(GigaChatProvider::from_config(config))),
        "openai" => Ok(Arc::new(crate::openai::OpenAiProvider::from_config(config))),
        other => Err(format!("unknown provider: {other}")),
    }
}

/// Итог разбора SSE-строки.
enum SseLine {
    Continue,
    Done,
}

/// Pull-стрим SSE-кусков (R1): `next` тянет следующий кусок асинхронно.
pub struct SseStream {
    rx: mpsc::UnboundedReceiver<Result<StreamEvent>>,
}

impl SseStream {
    /// Следующий кусок текста, `None` при `[DONE]`/закрытом канале/отмене.
    /// Дельты `function_call` здесь пропускаются (это текстовый стрим R1).
    pub async fn next(&mut self) -> Option<Result<String>> {
        loop {
            match self.rx.recv().await? {
                Ok(StreamEvent::Delta { content, .. }) => {
                    if let Some(content) = content {
                        if !content.is_empty() {
                            return Some(Ok(content));
                        }
                    }
                }
                Err(e) => return Some(Err(e)),
            }
        }
    }
}

/// R8-мост: провайдер (R1) подставляется в агентский цикл (R2) как `Model`.
///
/// Один шаг цикла = один SSE-стрим chat/completions со всей историей и
/// описаниями инструментов. Потоковые `delta.content` склеиваются в
/// финальный текст (`StepResponse::Text`); потоковые `function_call`
/// склеиваются в вызов тула (`StepResponse::ToolCalls`) — агент исполнит его
/// и продолжит цикл (R2/R6). Сетевой сбой/непарсный SSE/отмена в полёте —
/// чистый `Err` (агент превращает его в `AgentError::Model` → код 1), не
/// паника и не зависание.
#[async_trait]
impl Model for GigaChatProvider {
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
        if token.is_cancelled() {
            return Err(anyhow::anyhow!("cancelled"));
        }
        let body = self.request_body(messages, true);
        let mut rx = self
            .start_stream(body, token)
            .map_err(|e| anyhow::anyhow!("provider: {e}"))?;
        let mut text = String::new();
        let mut reasoning = String::new();
        let mut call_name = String::new();
        let mut call_arguments = String::new();
        let mut has_call = false;
        loop {
            if token.is_cancelled() {
                return Err(anyhow::anyhow!("cancelled"));
            }
            let event = tokio::select! {
                _ = token.cancelled() => return Err(anyhow::anyhow!("cancelled")),
                event = rx.recv() => event,
            };
            match event {
                None => break,
                Some(Err(ProviderError::Cancelled)) => {
                    return Err(anyhow::anyhow!("cancelled"));
                }
                Some(Err(e)) => return Err(anyhow::anyhow!("provider: {e}")),
                Some(Ok(StreamEvent::Delta {
                    content,
                    reasoning: reasoning_delta,
                    function_call,
                })) => {
                    if let Some(reasoning_delta) = reasoning_delta {
                        reasoning.push_str(&reasoning_delta);
                    }
                    if let Some(content) = content {
                        text.push_str(&content);
                    }
                    if let Some(call) = function_call {
                        has_call = true;
                        if let Some(name) = call.name {
                            if !name.is_empty() {
                                call_name = name;
                            }
                        }
                        if let Some(arguments) = call.arguments {
                            call_arguments.push_str(&arguments);
                        }
                    }
                }
            }
        }
        if has_call && !call_name.is_empty() {
            let arguments = if call_arguments.trim().is_empty() {
                "{}".to_string()
            } else {
                call_arguments
            };
            // ADR 0003: обычный content рядом с вызовом тула — preamble
            // (display-only), в историю модели он не попадает.
            Ok(StepOutput {
                response: StepResponse::ToolCalls(vec![ToolCall {
                    id: uuid_like(),
                    name: call_name,
                    arguments,
                }]),
                reasoning,
                preamble: text,
            })
        } else {
            Ok(StepOutput {
                response: StepResponse::Text(text),
                reasoning,
                preamble: String::new(),
            })
        }
    }
}

/// Разобрать `data:`-полезную нагрузку SSE в событие стрима (R1).
fn parse_sse_data(data: &str) -> Result<Option<StreamEvent>> {
    let event: SseEvent = serde_json::from_str(data)
        .map_err(|e| ProviderError::Sse(format!("unparseable sse data: {e}: {data}")))?;
    if let Some(err) = event.error {
        return Err(ProviderError::Sse(format!("sse error object: {err}")));
    }
    let Some(delta) = event.choices.into_iter().next().and_then(|c| c.delta) else {
        return Ok(None);
    };
    let SseDelta {
        content,
        reasoning_content,
        reasoning,
        function_call,
    } = delta;
    let content = content.filter(|c| !c.is_empty());
    let mut reasoning_text = String::new();
    if let Some(part) = reasoning_content {
        reasoning_text.push_str(&part);
    }
    if let Some(part) = reasoning {
        reasoning_text.push_str(&part);
    }
    let reasoning = if reasoning_text.is_empty() {
        None
    } else {
        Some(reasoning_text)
    };
    let function_call = function_call.and_then(|call| {
        let delta = FunctionCallDelta {
            name: call.name.filter(|n| !n.is_empty()),
            arguments: call.arguments.filter(|a| !a.is_empty()),
        };
        if delta.name.is_some() || delta.arguments.is_some() {
            Some(delta)
        } else {
            None
        }
    });
    if content.is_none() && reasoning.is_none() && function_call.is_none() {
        return Ok(None);
    }
    Ok(Some(StreamEvent::Delta {
        content,
        reasoning,
        function_call,
    }))
}

/// История диалога в формате GigaChat: обычные сообщения как есть, вызовы
/// тулов (`assistant` с JSON-массивом `ToolCall` из агента) — как
/// `function_call`, результаты тулов (`tool` с `ToolResult`) — как `function`.
fn request_messages(messages: &[Message]) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        match message.role.as_str() {
            "assistant" => {
                if let Ok(calls) = serde_json::from_str::<Vec<ToolCall>>(&message.content) {
                    if !calls.is_empty() {
                        for call in calls {
                            out.push(json!({
                                "role": "assistant",
                                "content": "",
                                "function_call": {
                                    "name": call.name,
                                    "arguments": call.arguments,
                                },
                            }));
                        }
                        continue;
                    }
                }
                out.push(json!({ "role": "assistant", "content": message.content }));
            }
            "tool" => {
                let (name, content) = match serde_json::from_str::<ToolResult>(&message.content) {
                    Ok(result) => (result.name, result.content),
                    Err(_) => ("tool".to_string(), message.content.clone()),
                };
                out.push(json!({ "role": "function", "name": name, "content": content }));
            }
            role => out.push(json!({ "role": role, "content": message.content })),
        }
    }
    out
}

/// Описания инструментов R6 для function calling GigaChat. Общие для всех
/// провайдеров: OpenAI-совместимый оборачивает каждый элемент в
/// `{"type":"function","function":...}`.
pub(crate) fn function_specs() -> Value {
    json!([
        {
            "name": "read",
            "description": "Read a UTF-8 text file inside the workspace.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to the workspace root." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "write",
            "description": "Write a UTF-8 text file inside the workspace, creating parent directories.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to the workspace root." },
                    "content": { "type": "string", "description": "File content." }
                },
                "required": ["path", "content"]
            }
        },
        {
            "name": "list",
            "description": "List a directory inside the workspace as JSON entries.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory relative to the workspace root; empty for the root." }
                },
                "required": []
            }
        },
        {
            "name": "bash",
            "description": "Run a shell command with the workspace as the working directory.",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to run." }
                },
                "required": ["command"]
            }
        }
    ])
}

/// GigaChat отдаёт `expires_at` в миллисекундах; значения меньше порога
/// считаем уже секундами (portable и без паники на неверном формате).
fn normalize_expires_at(raw: u64, now_secs: u64) -> u64 {
    const MS_THRESHOLD: u64 = 10_000_000_000; // ~2286 год в секундах
    if raw > MS_THRESHOLD {
        raw / 1000
    } else if raw == 0 {
        now_secs.saturating_add(1800)
    } else {
        raw
    }
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// UUID-подобный идентификатор запроса (RqUID) и синтетический id вызова
/// тула: формат 8-4-4-4-12, version 4, variant RFC 4122. Без внешних крейтов;
/// энтропия — наносекунды + pid + счётчик (не секрет, только уникальность).
pub(crate) fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let mut state = nanos ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ pid.rotate_left(17);
    let mut bytes = [0u8; 16];
    for byte in &mut bytes {
        // xorshift64
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    bytes[6] = (bytes[6] & 0x0F) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3F) | 0x80; // variant 10xx
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn base64_of(s: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i] as u32;
        let b1 = bytes.get(i + 1).copied().unwrap_or(0) as u32;
        let b2 = bytes.get(i + 2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if i + 1 < bytes.len() {
            ALPHABET[(n >> 6) as usize & 63]
        } else {
            b'='
        } as char);
        out.push(if i + 2 < bytes.len() {
            ALPHABET[n as usize & 63]
        } else {
            b'='
        } as char);
        i += 3;
    }
    out
}

/// Заголовки как константы (reqwest re-export короче).
const AUTHORIZATION: &str = "authorization";
const ACCEPT: &str = "accept";
const CONTENT_TYPE: &str = "content-type";
const RQUID: &str = "RqUID";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_rfc4648_vectors() {
        assert_eq!(base64_of(""), "");
        assert_eq!(base64_of("f"), "Zg==");
        assert_eq!(base64_of("fo"), "Zm8=");
        assert_eq!(base64_of("foo"), "Zm9v");
        assert_eq!(base64_of("foob"), "Zm9vYg==");
        assert_eq!(base64_of("fooba"), "Zm9vYmE=");
        assert_eq!(base64_of("foobar"), "Zm9vYmFy");
    }

    #[test]
    fn uuid_like_has_rfc4122_shape() {
        let id = uuid_like();
        assert_eq!(id.len(), 36);
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12]
        );
        assert_eq!(&id[14..15], "4", "version nibble must be 4");
        assert!(
            ["8", "9", "a", "b"].contains(&&id[19..20]),
            "variant nibble must be RFC 4122"
        );
        assert_ne!(uuid_like(), uuid_like());
    }

    #[test]
    fn expires_at_milliseconds_are_normalized_to_seconds() {
        let now = 1_700_000_000;
        assert_eq!(normalize_expires_at(1_700_003_600_000, now), 1_700_003_600);
        assert_eq!(normalize_expires_at(1_700_003_600, now), 1_700_003_600);
        assert_eq!(normalize_expires_at(0, now), now + 1800);
    }

    #[test]
    fn parse_sse_text_and_function_call_deltas() {
        let text = parse_sse_data(r#"{"choices":[{"delta":{"content":"hi"}}]}"#)
            .unwrap()
            .unwrap();
        match text {
            StreamEvent::Delta {
                content,
                reasoning,
                function_call,
            } => {
                assert_eq!(content.as_deref(), Some("hi"));
                assert!(reasoning.is_none());
                assert!(function_call.is_none());
            }
        }

        let call = parse_sse_data(
            r#"{"choices":[{"delta":{"function_call":{"name":"read","arguments":"{\"path\""}}}]}"#,
        )
        .unwrap()
        .unwrap();
        match call {
            StreamEvent::Delta {
                content,
                reasoning,
                function_call,
            } => {
                assert!(content.is_none());
                assert!(reasoning.is_none());
                let call = function_call.unwrap_or_default();
                assert_eq!(call.name.as_deref(), Some("read"));
                assert_eq!(call.arguments.as_deref(), Some(r#"{"path""#));
            }
        }

        // Пустые/сервисные строки не считаются событиями.
        assert!(parse_sse_data(r#"{"choices":[{"delta":{}}]}"#)
            .unwrap()
            .is_none());
        assert!(parse_sse_data(r#"{"choices":[]}"#).unwrap().is_none());
    }

    #[test]
    fn parse_sse_reasoning_accepts_both_field_names() {
        let event = parse_sse_data(r#"{"choices":[{"delta":{"reasoning_content":" думаю"}}]}"#)
            .unwrap()
            .unwrap();
        match event {
            StreamEvent::Delta {
                content,
                reasoning,
                function_call,
            } => {
                assert!(content.is_none());
                assert_eq!(reasoning.as_deref(), Some(" думаю"));
                assert!(function_call.is_none());
            }
        }

        let event = parse_sse_data(r#"{"choices":[{"delta":{"reasoning":" шаг 2"}}]}"#)
            .unwrap()
            .unwrap();
        match event {
            StreamEvent::Delta { reasoning, .. } => {
                assert_eq!(reasoning.as_deref(), Some(" шаг 2"));
            }
        }
    }

    #[test]
    fn parse_sse_broken_json_and_error_object_are_errors() {
        let err = parse_sse_data("{not json").unwrap_err();
        assert!(matches!(err, ProviderError::Sse(_)));
        let err = parse_sse_data(r#"{"error":{"message":"boom"}}"#).unwrap_err();
        assert!(err.to_string().contains("boom"));
    }

    #[test]
    fn request_messages_maps_history_tool_calls_and_results() {
        let calls = vec![ToolCall {
            id: "c1".to_string(),
            name: "read".to_string(),
            arguments: r#"{"path":"a.txt"}"#.to_string(),
        }];
        let result = ToolResult {
            tool_call_id: "c1".to_string(),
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
            Message {
                role: "assistant".to_string(),
                content: "done".to_string(),
            },
        ];
        let mapped = request_messages(&messages);
        assert_eq!(mapped.len(), 4);
        assert_eq!(mapped[0]["role"], "user");
        assert_eq!(mapped[1]["role"], "assistant");
        assert_eq!(mapped[1]["function_call"]["name"], "read");
        assert_eq!(
            mapped[1]["function_call"]["arguments"],
            r#"{"path":"a.txt"}"#
        );
        assert_eq!(mapped[2]["role"], "function");
        assert_eq!(mapped[2]["name"], "read");
        assert_eq!(mapped[2]["content"], "hello");
        assert_eq!(mapped[3]["content"], "done");
    }

    #[test]
    fn request_body_includes_functions_only_for_agent_steps() {
        let p = GigaChatProvider::new("cid", "secret");
        let messages = vec![Message {
            role: "user".to_string(),
            content: "hi".to_string(),
        }];
        let with = p.request_body(&messages, true);
        assert_eq!(with["stream"], true);
        assert_eq!(with["functions"].as_array().map(|a| a.len()), Some(4));
        let without = p.request_body(&messages, false);
        assert!(without.get("functions").is_none());
    }

    #[test]
    fn provider_new_and_cache_clear_does_not_panic() {
        let p = GigaChatProvider::new("cid", "csecret");
        p.clear_token_cache();
        // Пустой auth-эндпоинт -> мгновенная ошибка OAuth без сети и без
        // 120-секундного таймаута (тест не зависит от доступности Сбербанка).
        let p = p
            .with_endpoints("http://127.0.0.1:1/oauth", "http://127.0.0.1:1/api")
            .with_timeout_secs(2);
        let rt = tokio::runtime::Runtime::new().expect("test runtime");
        let token = CancellationToken::new();
        let err = rt.block_on(p.ensure_token(&token));
        // Без сети честно падает в OAuth/Http, не паникует.
        assert!(err.is_err());
    }

    #[test]
    fn cancelled_token_is_cancelled_before_network() {
        let p = GigaChatProvider::new("cid", "csecret");
        let rt = tokio::runtime::Runtime::new().expect("test runtime");
        let token = CancellationToken::new();
        token.cancel();
        let err = rt.block_on(p.ensure_token(&token));
        assert!(matches!(err, Err(ProviderError::Cancelled)));
    }

    #[test]
    fn stream_text_cancelled_returns_cancelled() {
        let p = GigaChatProvider::new("cid", "csecret");
        let token = CancellationToken::new();
        token.cancel();
        assert!(matches!(
            p.stream_text("hi", &token),
            Err(ProviderError::Cancelled)
        ));
    }

    // ------------------------------------------------------------------
    // Локальный mock HTTP-сервер: проверяет реальный сетевой путь провайдера
    // (заголовок Bearer, потоковые чанки, битый JSON, обрыв стрима) без
    // внешней сети.
    // ------------------------------------------------------------------

    /// Ответить на одно соединение заданным сырым HTTP-ответом. Если задан
    /// `require_bearer`, на запрос без `Authorization: Bearer <...>` сервер
    /// отвечает 401 — тест ловит забытый токен.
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

    async fn collect_stream(mut stream: SseStream) -> (String, Option<ProviderError>) {
        let mut text = String::new();
        let mut error = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok(chunk) => text.push_str(&chunk),
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        (text, error)
    }

    #[tokio::test]
    async fn stream_text_streams_sse_chunks_with_bearer_token() {
        let events = vec![
            json!({"choices":[{"delta":{"content":"Hel"}}]}).to_string(),
            json!({"choices":[{"delta":{"content":"lo"}}]}).to_string(),
            "[DONE]".to_string(),
        ];
        let (url, server) = spawn_server(sse_response(&events), Some("test-token")).await;
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints("http://127.0.0.1:1/oauth", &url)
            .with_timeout_secs(5);
        provider.seed_token("test-token", unix_secs() + 3600);
        let token = CancellationToken::new();
        let stream = provider.stream_text("hi", &token).expect("stream starts");
        let (text, error) = collect_stream(stream).await;
        assert!(error.is_none(), "unexpected error: {error:?}");
        assert_eq!(text, "Hello");
        let _ = server.await;
    }

    #[tokio::test]
    async fn model_step_assembles_function_call_for_tool_loop() {
        let events = vec![
            json!({"choices":[{"delta":{"function_call":{"name":"read","arguments":"{\"pa"}}}]})
                .to_string(),
            json!({"choices":[{"delta":{"function_call":{"arguments":"th\":\"a.txt\"}"}}}]})
                .to_string(),
            "[DONE]".to_string(),
        ];
        let (url, server) = spawn_server(sse_response(&events), Some("test-token")).await;
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints("http://127.0.0.1:1/oauth", &url)
            .with_timeout_secs(5);
        provider.seed_token("test-token", unix_secs() + 3600);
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
                assert_eq!(calls[0].name, "read");
                assert_eq!(calls[0].arguments, r#"{"path":"a.txt"}"#);
            }
            StepResponse::Text(text) => panic!("expected tool call, got text: {text}"),
        }
        let _ = server.await;
    }

    #[tokio::test]
    async fn model_step_missing_bearer_is_reported_not_silent() {
        let events = vec![json!({"choices":[{"delta":{"content":"x"}}]}).to_string()];
        let (url, server) = spawn_server(sse_response(&events), Some("right-token")).await;
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints("http://127.0.0.1:1/oauth", &url)
            .with_timeout_secs(5);
        provider.seed_token("wrong-token", unix_secs() + 3600);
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
    async fn broken_sse_json_surfaces_error_then_closes() {
        let (url, server) =
            spawn_server(sse_response(&["{not json}".to_string()]), Some("t")).await;
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints("http://127.0.0.1:1/oauth", &url)
            .with_timeout_secs(5);
        provider.seed_token("t", unix_secs() + 3600);
        let token = CancellationToken::new();
        let stream = provider.stream_text("hi", &token).expect("stream starts");
        let (text, error) = collect_stream(stream).await;
        assert!(text.is_empty());
        assert!(matches!(error, Some(ProviderError::Sse(_))));
        let _ = server.await;
    }

    #[tokio::test]
    async fn interrupted_stream_keeps_received_chunks_and_closes_cleanly() {
        // Нет [DONE] и нет Content-Length: соединение закрывается после куска.
        let events = vec![json!({"choices":[{"delta":{"content":"partial"}}]}).to_string()];
        let (url, server) = spawn_server(sse_response(&events), Some("t")).await;
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints("http://127.0.0.1:1/oauth", &url)
            .with_timeout_secs(5);
        provider.seed_token("t", unix_secs() + 3600);
        let token = CancellationToken::new();
        let stream = provider.stream_text("hi", &token).expect("stream starts");
        let (text, error) = collect_stream(stream).await;
        assert_eq!(text, "partial");
        assert!(error.is_none(), "clean EOF must not be an error");
        let _ = server.await;
    }

    #[tokio::test]
    async fn ensure_token_exchanges_oauth_and_caches_millisecond_expiry() {
        let now = unix_secs();
        let body = json!({
            "access_token": "oauth-token",
            "expires_at": now.saturating_add(3600).saturating_mul(1000),
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (url, server) = spawn_server(response, None).await;
        // auth и api смотрят на один mock: ensure_token делает один запрос.
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints(&format!("{url}/oauth"), &format!("{url}/api"))
            .with_timeout_secs(5);
        let token = CancellationToken::new();
        let first = provider.ensure_token(&token).await.expect("oauth ok");
        assert_eq!(first, "oauth-token");
        // Сервер уже закрыт: второй вызов обязан взять токен из кэша.
        let second = provider.ensure_token(&token).await.expect("cached token");
        assert_eq!(second, "oauth-token");
        let _ = server.await;
    }

    #[tokio::test]
    async fn ensure_token_cancelled_during_oauth_is_clean() {
        let (url, server) = spawn_server(
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            None,
        )
        .await;
        let provider = GigaChatProvider::new("cid", "sec")
            .with_endpoints(&format!("{url}/oauth"), &format!("{url}/api"))
            .with_timeout_secs(5);
        let token = CancellationToken::new();
        token.cancel();
        assert!(matches!(
            provider.ensure_token(&token).await,
            Err(ProviderError::Cancelled)
        ));
        // Отменённый запрос не соединяется с сервером — не ждём accept.
        server.abort();
    }
}
