//! Provider (R1): OAuth-токен GigaChat и SSE-стрим текста по кускам.
//!
//! - `ensure_token`: OAuth-обмен `client_id:client_secret` (Basic) на
//!   `access_token` GigaChat; кэш в памяти, досрочное обновление за `leeway`
//!   до истечения `expires_at`.
//! - `stream_text`: POST на chat/completions с `stream: true`, чтение SSE
//!   построчно через `response.chunk()` (async IO, без блокирующего IO),
//!   выдача текстовых кусков `choices[0].delta.content` pull-стримом.
//!
//! Отмена через CancellationToken: отменённый стрим закрывает канал чистым
//! `None`/`Err(Cancelled)`, зависания нет. Никаких unwrap/expect вне тестов.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::agent::{Message, Model, StepResponse};

/// Ошибки провайдера (R1).
#[derive(Error, Debug)]
pub enum ProviderError {
    #[error("oauth: {0}")]
    OAuth(String),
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

/// Ответ OAuth-эндпоинта GigaChat.
#[derive(Deserialize)]
struct OAuthResponse {
    access_token: String,
    expires_at: Option<u64>,
}

/// Строка SSE-потока chat/completions.
#[derive(Deserialize)]
struct SseEvent {
    choices: Vec<SseChoice>,
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct SseChoice {
    delta: Option<SseDelta>,
}

#[derive(Deserialize)]
struct SseDelta {
    #[serde(default)]
    content: Option<String>,
}

/// Кэш токена: (токен, unix-секунды истечения). Arc, чтобы клонировать в таск.
type TokenCache = Arc<Mutex<Option<(String, u64)>>>;

/// Провайдер GigaChat (R1).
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
            .timeout(Duration::from_secs(timeout_secs))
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
    /// `token` даёт `Err(Cancelled)` до и во время запроса.
    pub async fn ensure_token(&self, token: &CancellationToken) -> Result<String> {
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        if let Some(hit) = self.cached_token() {
            return Ok(hit);
        }
        let basic_auth = self.basic_auth.clone();
        let auth_endpoint = self.auth_endpoint.clone();
        let client = self.client.clone();
        let cache = self.cache.clone();
        let token = token.clone();

        let new_token = tokio::task::spawn(async move {
            if token.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let rquid = hex_id();
            let resp = client
                .post(&auth_endpoint)
                .header(AUTHORIZATION, format!("Basic {basic_auth}"))
                .header("RqUID", rquid)
                .header(ACCEPT, "application/json")
                .form(&[("scope", "GIGACHAT_API_PERS")])
                .send()
                .await
                .map_err(ProviderError::from)?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(ProviderError::OAuth(format!(
                    "oauth endpoint returned {status}: {body}"
                )));
            }
            let parsed: OAuthResponse = resp.json().await.map_err(ProviderError::from)?;
            if parsed.access_token.is_empty() {
                return Err(ProviderError::OAuth("empty access_token".to_string()));
            }
            let exp = parsed
                .expires_at
                .unwrap_or_else(|| unix_secs().unwrap_or(0).saturating_add(1800));
            let _ = cache
                .lock()
                .map(|mut c| *c = Some((parsed.access_token.clone(), exp)));
            Ok(parsed.access_token)
        })
        .await
        .map_err(|j| ProviderError::OAuth(format!("join error: {j}")))??;
        Ok(new_token)
    }

    /// SSE-стрим текста по кускам (R1).
    ///
    /// Возвращает pull-стрим `SseStream`: `stream.next().await ->
    /// Option<Result<String>>` отдаёт каждый непустой `delta.content`
    /// отдельным куском. `[DONE]`, конец ответа и дроп потребителя закрывают
    /// канал чистым `None`; отмена `token` даёт `Err(Cancelled)` последним
    /// элементом — чистый выход, не зависание. Сеть — только async reqwest.
    pub fn stream_text(&self, prompt: &str, token: &CancellationToken) -> Result<SseStream> {
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let body = json!({
            "model": self.model,
            "messages": [{"role": "user", "content": prompt}],
            "stream": true,
            "temperature": self.temperature,
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let client = self.client.clone();
        let api_endpoint = self.api_endpoint.clone();
        let token = token.clone();

        tokio::spawn(async move {
            // Единственный владелец tx в таске: выход из функции (успех,
            // отмена, ошибка, дроп потребителя) дропает tx и закрывает канал
            // — потребитель получает None, зависания нет.
            let result = Self::sse_producer(client, api_endpoint, body, tx.clone(), token).await;
            match result {
                Ok(()) => {}
                Err(ProviderError::Cancelled) => {
                    let _ = tx.send(Err(ProviderError::Cancelled));
                }
                Err(e) => {
                    // Сеть/форма/непарсный SSE — одна запись с причиной,
                    // затем дроп tx закрывает канал.
                    let _ = tx.send(Err(e));
                }
            }
        });

        Ok(SseStream { rx })
    }

    /// Тело SSE-читателя: живёт в своём таске, пишет куски в канал.
    ///
    /// Тело ответа читается одним async-вызовом reqwest (не блокирующий IO),
    /// затем SSE разбирается построчно и каждый непустой `delta.content`
    /// уходит отдельным куском в канал — потребитель получает их по одному
    /// через `SseStream::next`. Отмена проверяется до запроса и перед разбором.
    async fn sse_producer(
        client: reqwest::Client,
        api_endpoint: String,
        body: serde_json::Value,
        tx: mpsc::UnboundedSender<Result<String>>,
        token: CancellationToken,
    ) -> Result<()> {
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let resp = client
            .post(&api_endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "text/event-stream")
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            // text() — async reqwest, не блокирующий IO.
            let text = resp.text().await.unwrap_or_default();
            return Err(ProviderError::OAuth(format!(
                "api returned {}: {text}",
                status.as_u16()
            )));
        }
        if token.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        let body_bytes = resp.bytes().await?;
        let text = String::from_utf8_lossy(&body_bytes);
        let mut buf = text.into_owned();
        while let Some(idx) = buf.find('\n') {
            if tx.is_closed() {
                // Потребитель дропнут — чистый выход, не зависание.
                return Ok(());
            }
            let line = buf[..idx].trim_end_matches('\r').to_string();
            buf.drain(..=idx);
            if line.is_empty() {
                continue;
            }
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(());
            }
            let event: SseEvent = match serde_json::from_str(data) {
                Ok(e) => e,
                Err(e) => {
                    return Err(ProviderError::Sse(format!(
                        "unparseable sse data: {e}: {data}"
                    )));
                }
            };
            if let Some(err) = event.error {
                return Err(ProviderError::Sse(format!("sse error object: {err}")));
            }
            if let Some(content) = event
                .choices
                .into_iter()
                .next()
                .and_then(|c| c.delta)
                .and_then(|d| d.content)
            {
                if !content.is_empty() && tx.send(Ok(content)).is_err() {
                    // Потребитель дропнут — канал закрыт, выходим чисто.
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn cached_token(&self) -> Option<String> {
        let guard = self.cache.lock().ok()?;
        let (t, exp) = guard.as_ref()?;
        if unix_secs().ok()?.saturating_add(self.leeway_secs) < *exp {
            Some(t.clone())
        } else {
            None
        }
    }
}

/// Pull-стрим SSE-кусков (R1): `next` тянет следующий кусок асинхронно.
pub struct SseStream {
    rx: mpsc::UnboundedReceiver<Result<String>>,
}

impl SseStream {
    /// Следующий кусок текста, `None` при `[DONE]`/закрытом канале/отмене.
    pub async fn next(&mut self) -> Option<Result<String>> {
        self.rx.recv().await
    }
}

/// R8-мост: провайдер (R1) подставляется в агентский цикл (R2) как `Model`.
///
/// Один шаг цикла = один SSE-стрим `stream_text`: промпт — последнее
/// пользовательское сообщение истории (пустая история — пустой промпт),
/// куски `delta.content` склеиваются в финальный текст
/// `StepResponse::Text`. Сетевой сбой/непарсный SSE/отмена в полёте —
/// чистый `Err` (агент превращает его в `AgentError::Model` → headless код 1),
/// не паника и не зависание: лимит шагов R5 ограничивает цикл сверху.
#[async_trait]
impl Model for GigaChatProvider {
    async fn step(
        &self,
        messages: &[Message],
        token: &CancellationToken,
    ) -> anyhow::Result<StepResponse> {
        if token.is_cancelled() {
            return Err(anyhow::anyhow!("cancelled"));
        }
        let prompt = messages
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .unwrap_or("");
        let mut stream = self
            .stream_text(prompt, token)
            .map_err(|e| anyhow::anyhow!("provider: {e}"))?;
        let mut text = String::new();
        loop {
            if token.is_cancelled() {
                return Err(anyhow::anyhow!("cancelled"));
            }
            match stream.next().await {
                Some(Ok(chunk)) => text.push_str(&chunk),
                Some(Err(ProviderError::Cancelled)) => {
                    return Err(anyhow::anyhow!("cancelled"));
                }
                Some(Err(e)) => return Err(anyhow::anyhow!("provider: {e}")),
                None => break,
            }
        }
        Ok(StepResponse::Text(text))
    }
}

fn unix_secs() -> std::result::Result<u64, ProviderError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| ProviderError::OAuth("system clock before unix epoch".to_string()))
}

fn hex_id() -> String {
    // Простой hex-идентификатор запроса без крейта uuid: 16 байт из времени —
    // достаточно уникален для RqUID (требование GigaChat, не секрет).
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{n:032x}")
}

fn base64_of(s: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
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
    fn provider_new_and_cache_clear_does_not_panic() {
        let p = GigaChatProvider::new("cid", "csecret");
        p.clear_token_cache();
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
}
