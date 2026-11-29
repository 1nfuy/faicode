//! Настройки (провайдер и прочее): CLI-флаги > env > конфиг-файл > дефолты.
//!
//! Формат конфиг-файла — простые строки `ключ = значение` (пробелы вокруг
//! `=` не значимы), комментарии `#`/`;`, значения можно оборачивать в двойные
//! или одинарные кавычки. Поддерживаемые ключи: `provider` (`gigachat` по
//! умолчанию или `openai` — любой OpenAI-совместимый chat/completions),
//! `api_key`, `client_id`, `client_secret`, `auth_endpoint`, `api_endpoint`,
//! `model`, `temperature`, `timeout_secs`, `leeway_secs`, `workspace`, `theme`
//! (`fai`, `violet`, `paper`, `fai-dark`, `midnight`, `nord`; алиасы
//! `light`/`dark`/`lavender`) и `profile` — имя активного профиля.
//!
//! Профили — секции `[profile.NAME]` в том же файле: те же ключи, кроме
//! `workspace` и `theme` (они всегда глобальные). Пресеты собираются из
//! `$HOME/.fai/config` (глобальный) и `./fai.conf` (проектный) по ключам:
//! дефолты → глобальный top-level → глобальный профиль → проектный top-level →
//! проектный профиль → env → CLI. `--config PATH` означает «только этот файл».
//!
//! Чтение файла — только tokio::fs (async IO; блокирующего IO в async-путях
//! нет, AGENTS.md). Никакого unwrap/expect вне тестов.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::theme as fai_theme;

/// Дефолтный API-эндпоинт GigaChat (`provider = gigachat`).
pub const GIGACHAT_DEFAULT_ENDPOINT: &str =
    "https://gigachat.devices.sberbank.ru/api/v1/chat/completions";

/// Дефолтный API-эндпоинт OpenAI (`provider = openai`).
pub const OPENAI_DEFAULT_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";

/// Дефолтная модель GigaChat.
pub const GIGACHAT_DEFAULT_MODEL: &str = "GigaChat-Pro";

/// Дефолтная модель OpenAI-совместимого провайдера. Своя модель у каждого
/// сервера (OpenRouter, Ollama, vLLM...) задаётся через `model`/`--model`.
pub const OPENAI_DEFAULT_MODEL: &str = "gpt-4o-mini";

/// Имя провайдера по умолчанию.
pub const DEFAULT_PROVIDER: &str = "gigachat";

/// Поддерживаемые провайдеры (канонические имена).
pub const PROVIDERS: [&str; 2] = ["gigachat", "openai"];

/// Ключи, допустимые внутри `[profile.NAME]`. `workspace` и `theme` — всегда
/// глобальные: профиль меняет только то, как ходить к модели.
pub const PROFILE_KEYS: [&str; 10] = [
    "provider",
    "api_endpoint",
    "auth_endpoint",
    "api_key",
    "client_id",
    "client_secret",
    "model",
    "temperature",
    "timeout_secs",
    "leeway_secs",
];

/// Проверить имя профиля: обрезаем пробелы, имя не пустое и состоит только из
/// ASCII-букв, цифр, `_`, `-`, `.`. Регистр значим (`work` ≠ `Work`).
pub fn normalize_profile_name(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        .then_some(trimmed)
}

/// Каноническое имя провайдера из значения CLI/env/файла.
///
/// `None` — неизвестно: файл/env значение игнорируют, CLI сообщает об ошибке.
pub fn normalize_provider(value: &str) -> Option<&'static str> {
    let normalized = value.trim().to_ascii_lowercase().replace('_', "-");
    match normalized.as_str() {
        "gigachat" | "giga" | "sber" | "sberbank" => Some("gigachat"),
        "openai" | "open-ai" | "oai" | "openai-compatible" | "compatible" => Some("openai"),
        _ => None,
    }
}

/// Переопределения из CLI-флагов (R8 + настройки провайдера). `None` — флаг не
/// задан, значение не трогаем (приоритет ниже env/файла не опускаем).
#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    /// `gigachat` (по умолчанию) или `openai`.
    pub provider: Option<String>,
    /// Bearer-ключ OpenAI-совместимого провайдера (`--api-key`).
    pub api_key: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub auth_endpoint: Option<String>,
    pub api_endpoint: Option<String>,
    pub model: Option<String>,
    pub temperature: Option<f64>,
    pub timeout_secs: Option<u64>,
    pub leeway_secs: Option<u64>,
    pub workspace: Option<PathBuf>,
    pub theme: Option<String>,
    /// Явно заданный путь к конфиг-файлу (`--config`).
    pub config_file: Option<PathBuf>,
    /// Активный профиль (`--profile NAME`); приоритет над `FAI_PROFILE` и
    /// `profile = NAME` в конфиг-файле.
    pub profile: Option<String>,
}

/// Собранные настройки (R1/R8 + TUI): конфиг-файл → env → CLI-флаги.
#[derive(Debug, Clone)]
pub struct Config {
    /// Провайдер: `gigachat` (по умолчанию) или `openai` — любой
    /// OpenAI-совместимый эндпоинт chat/completions.
    pub provider: String,
    /// Bearer-ключ OpenAI-совместимого провайдера; пустой — без заголовка
    /// Authorization (локальные серверы без ключа).
    pub api_key: String,
    /// OAuth `client_id` GigaChat (R1).
    pub client_id: String,
    /// OAuth `client_secret` GigaChat (R1).
    pub client_secret: String,
    /// OAuth-эндпоинт (R1).
    pub auth_endpoint: String,
    /// API-эндпоинт chat/completions (R1).
    pub api_endpoint: String,
    /// Имя модели в теле запроса (R1).
    pub model: String,
    /// temperature в теле запроса (R1).
    pub temperature: f64,
    /// Таймаут одного сетевого запроса reqwest (R1/R8), секунды.
    pub timeout_secs: u64,
    /// Запас до истечения токена для досрочного обновления (R1), секунды.
    pub leeway_secs: u64,
    /// Корень песочницы инструментов (R4).
    pub workspace: PathBuf,
    /// Тема TUI: каноническое имя из `theme::THEME_NAMES` (`fai` по умолчанию).
    pub theme: String,
    /// Активный профиль из `[profile.NAME]` (пусто — профиль не выбран).
    pub profile: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: DEFAULT_PROVIDER.to_string(),
            api_key: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            auth_endpoint: "https://ngw.devices.sberbank.ru:9443/api/v2/oauth".to_string(),
            api_endpoint: GIGACHAT_DEFAULT_ENDPOINT.to_string(),
            model: GIGACHAT_DEFAULT_MODEL.to_string(),
            temperature: 0.7,
            timeout_secs: 120,
            leeway_secs: 120,
            workspace: PathBuf::new(),
            theme: fai_theme::DEFAULT_THEME.to_string(),
            profile: String::new(),
        }
    }
}

impl Config {
    /// Собрать конфиг: дефолты → глобальный файл → проектный файл (top-level,
    /// затем секция выбранного профиля) → env → CLI-флаги (высший приоритет).
    /// Чтение файлов — async IO. workspace без значения — текущий каталог.
    pub async fn load(overrides: &CliOverrides) -> Result<Self, String> {
        let layers = discover_layers(overrides).await?;
        let profile = resolve_profile(overrides, &layers)?;
        let mut cfg = Config::default();
        cfg.apply_layers(&layers, &profile);
        cfg.merge_env();
        cfg.merge_cli(overrides);
        cfg.apply_provider_defaults();
        if cfg.workspace.as_os_str().is_empty() {
            cfg.workspace = std::env::current_dir().map_err(|e| format!("workspace: {e}"))?;
        }
        Ok(cfg)
    }

    /// Синхронный разбор top-level ключей конфиг-файла (для тестов и загрузки
    /// из памяти). Секции профилей здесь не применяются — их выбирает `load`.
    pub fn merge_file_text(&mut self, text: &str) {
        let layer = FileLayer::parse(text);
        self.apply_pairs(&layer.top, false);
    }

    /// Применить слои файлов в порядке приоритета: для каждого файла сначала
    /// top-level, затем секция выбранного профиля. Так глобальный top-level →
    /// глобальный профиль → проектный top-level → проектный профиль.
    fn apply_layers(&mut self, layers: &[FileLayer], profile: &str) {
        for layer in layers {
            self.apply_pairs(&layer.top, false);
            if !profile.is_empty() {
                if let Some(pairs) = layer.profiles.get(profile) {
                    self.apply_pairs(pairs, true);
                }
            }
        }
        self.profile = profile.to_string();
    }

    /// Применить пары «ключ = значение» по порядку (поздняя бьёт раннюю). Для
    /// профиля — только [`PROFILE_KEYS`], чтобы `workspace`/`theme` оставались
    /// глобальными.
    fn apply_pairs(&mut self, pairs: &[(String, String)], profile_only: bool) {
        for (key, value) in pairs {
            if profile_only && !PROFILE_KEYS.contains(&key.as_str()) {
                continue;
            }
            self.set_str(key, value);
        }
    }

    /// Разобрать конфиг-файл из текста (тесты): дефолты + содержимое.
    #[cfg(test)]
    pub fn from_file_text(text: &str) -> Self {
        let mut cfg = Config::default();
        cfg.merge_file_text(text);
        cfg.apply_provider_defaults();
        cfg
    }

    /// Подставить дефолты, зависящие от провайдера, если пользователь не
    /// переопределил endpoint/модель. Сравнение с GigaChat-дефолтами — это и
    /// есть «не переопределил»: значения совпадают только до первой явной
    /// настройки.
    fn apply_provider_defaults(&mut self) {
        if self.provider == "openai" {
            if self.api_endpoint == GIGACHAT_DEFAULT_ENDPOINT {
                self.api_endpoint = OPENAI_DEFAULT_ENDPOINT.to_string();
            }
            if self.model == GIGACHAT_DEFAULT_MODEL {
                self.model = OPENAI_DEFAULT_MODEL.to_string();
            }
        }
    }

    /// Тема тёмная? (по каноническому имени или алиасу)
    pub fn is_dark_theme(&self) -> bool {
        fai_theme::is_dark_theme_name(&self.theme)
    }

    fn set_str(&mut self, key: &str, value: &str) {
        match key {
            "provider" => {
                if let Some(name) = normalize_provider(value) {
                    self.provider = name.to_string();
                }
            }
            "api_key" => self.api_key = value.to_string(),
            "client_id" => self.client_id = value.to_string(),
            "client_secret" => self.client_secret = value.to_string(),
            "auth_endpoint" => self.auth_endpoint = value.to_string(),
            "api_endpoint" => self.api_endpoint = value.to_string(),
            "model" => self.model = value.to_string(),
            "temperature" => {
                if let Some(t) = parse_temperature(value) {
                    self.temperature = t;
                }
            }
            "timeout_secs" => {
                // 0 дал бы мгновенный таймаут каждого запроса — игнорируем.
                if let Some(t) = parse_u64(value).filter(|v| *v > 0) {
                    self.timeout_secs = t;
                }
            }
            "leeway_secs" => {
                if let Some(t) = parse_u64(value) {
                    self.leeway_secs = t;
                }
            }
            "workspace" => self.workspace = PathBuf::from(value),
            "theme" => {
                if let Some(name) = fai_theme::normalize_theme_name(value) {
                    self.theme = name.to_string();
                }
            }
            _ => {}
        }
    }

    fn merge_env(&mut self) {
        self.set_env("FAI_PROVIDER", "provider");
        self.set_env("FAI_API_KEY", "api_key");
        self.set_env("FAI_CLIENT_ID", "client_id");
        self.set_env("FAI_CLIENT_SECRET", "client_secret");
        self.set_env("FAI_AUTH_ENDPOINT", "auth_endpoint");
        self.set_env("FAI_API_ENDPOINT", "api_endpoint");
        self.set_env("FAI_MODEL", "model");
        if let Ok(v) = std::env::var("FAI_TEMPERATURE") {
            if let Some(t) = parse_temperature(&v) {
                self.temperature = t;
            }
        }
        self.set_env_u64("FAI_TIMEOUT_SECS", "timeout_secs");
        self.set_env_u64("FAI_LEEWAY_SECS", "leeway_secs");
        self.set_env("FAI_WORKSPACE", "workspace");
        if let Ok(v) = std::env::var("FAI_THEME") {
            self.set_str("theme", &v);
        }
    }

    fn merge_cli(&mut self, o: &CliOverrides) {
        if let Some(v) = &o.provider {
            self.set_str("provider", v);
        }
        if let Some(v) = &o.api_key {
            self.api_key = v.clone();
        }
        if let Some(v) = &o.client_id {
            self.client_id = v.clone();
        }
        if let Some(v) = &o.client_secret {
            self.client_secret = v.clone();
        }
        if let Some(v) = &o.auth_endpoint {
            self.auth_endpoint = v.clone();
        }
        if let Some(v) = &o.api_endpoint {
            self.api_endpoint = v.clone();
        }
        if let Some(v) = &o.model {
            self.model = v.clone();
        }
        if let Some(v) = o.temperature.filter(|v| is_valid_temperature(*v)) {
            self.temperature = v;
        }
        if let Some(v) = o.timeout_secs.filter(|v| *v > 0) {
            self.timeout_secs = v;
        }
        if let Some(v) = o.leeway_secs {
            self.leeway_secs = v;
        }
        if let Some(v) = &o.workspace {
            self.workspace = v.clone();
        }
        if let Some(v) = &o.theme {
            self.set_str("theme", v);
        }
    }

    fn set_env(&mut self, var: &str, key: &str) {
        if let Ok(v) = std::env::var(var) {
            self.set_str(key, &v);
        }
    }

    fn set_env_u64(&mut self, var: &str, key: &str) {
        if let Ok(v) = std::env::var(var) {
            if let Some(t) = parse_u64(&v) {
                self.set_str(key, &t.to_string());
            }
        }
    }
}

/// Один разобранный конфиг-файл: top-level пары (по порядку), секции
/// `[profile.NAME]` и выбранный на верхнем уровне профиль (`profile = NAME`).
#[derive(Debug, Clone, Default)]
pub struct FileLayer {
    top: Vec<(String, String)>,
    profiles: BTreeMap<String, Vec<(String, String)>>,
    selected: Option<String>,
}

impl FileLayer {
    /// Разобрать текст файла. Неизвестные секции и секции с недопустимым
    /// именем профиля игнорируются целиком; пустые/комментарные строки тоже.
    pub fn parse(text: &str) -> Self {
        enum Section {
            Top,
            Profile(String),
            Ignored,
        }
        let mut layer = Self::default();
        let mut section = Section::Top;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            // Заголовок секции: `[profile.NAME]`.
            if let Some(inner) = line
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                section = match inner.strip_prefix("profile.") {
                    Some(name) => match normalize_profile_name(name) {
                        Some(name) => Section::Profile(name.to_string()),
                        None => Section::Ignored,
                    },
                    None => Section::Ignored,
                };
                continue;
            }
            let Some((key, value)) = split_key_value(line) else {
                continue;
            };
            let value = strip_quotes(value).to_string();
            match &section {
                Section::Top if key == "profile" => {
                    if let Some(name) = normalize_profile_name(&value) {
                        layer.selected = Some(name.to_string());
                    }
                }
                Section::Top => layer.top.push((key.to_string(), value)),
                Section::Profile(name) => layer
                    .profiles
                    .entry(name.clone())
                    .or_default()
                    .push((key.to_string(), value)),
                Section::Ignored => {}
            }
        }
        layer
    }

    /// Имена профилей, объявленных в файле (отсортированы).
    pub fn profile_names(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }
}

/// Прочитать конфиг-слои: `--config PATH` / `$FAI_CONFIG` — только этот файл;
/// иначе глобальный `$HOME/.fai/config`, затем проектный `./fai.conf`
/// (отсутствие файла — не ошибка). async IO, порядок важен для приоритета.
async fn discover_layers(overrides: &CliOverrides) -> Result<Vec<FileLayer>, String> {
    let explicit = overrides
        .config_file
        .clone()
        .or_else(|| std::env::var_os("FAI_CONFIG").map(PathBuf::from));
    let paths: Vec<PathBuf> = match explicit {
        Some(path) => vec![path],
        None => {
            let mut paths = Vec::new();
            if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
            {
                paths.push(PathBuf::from(home).join(".fai").join("config"));
            }
            paths.push(PathBuf::from("./fai.conf"));
            paths
        }
    };
    let mut layers = Vec::new();
    for path in paths {
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => layers.push(FileLayer::parse(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("не читается {}: {e}", path.display())),
        }
    }
    Ok(layers)
}

/// Выбрать активный профиль: `--profile` > `FAI_PROFILE` > top-level
/// `profile = NAME` (проектный файл бьёт глобальный). Недопустимое имя из
/// CLI/env — ошибка; из файла — просто игнорируется.
fn resolve_profile(overrides: &CliOverrides, layers: &[FileLayer]) -> Result<String, String> {
    if let Some(raw) = &overrides.profile {
        return normalize_profile_name(raw)
            .map(str::to_string)
            .ok_or_else(|| format!("недопустимое имя профиля в --profile: {raw:?}"));
    }
    match std::env::var("FAI_PROFILE") {
        Ok(raw) => {
            return normalize_profile_name(&raw)
                .map(str::to_string)
                .ok_or_else(|| format!("недопустимое имя профиля в FAI_PROFILE: {raw:?}"));
        }
        Err(std::env::VarError::NotPresent) => {}
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("недопустимое имя профиля в FAI_PROFILE: не UTF-8".to_string());
        }
    }
    Ok(layers
        .iter()
        .rev()
        .filter_map(|layer| layer.selected.as_deref())
        .find_map(normalize_profile_name)
        .map(str::to_string)
        .unwrap_or_default())
}

/// Имена профилей из всех конфиг-слоёв (объединение, по алфавиту). Для
/// `--list-profiles`: `--profile` здесь не важен.
pub async fn list_profiles(overrides: &CliOverrides) -> Result<Vec<String>, String> {
    let layers = discover_layers(overrides).await?;
    let mut names = BTreeSet::new();
    for layer in &layers {
        names.extend(layer.profiles.keys().cloned());
    }
    Ok(names.into_iter().collect())
}

/// Разбор строки `ключ = значение` (пробелы вокруг `=` не значимы).
fn split_key_value(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some((key, rest.trim()))
}

/// Снять обрамляющие кавычки (одинарные или двойные), если есть.
fn strip_quotes(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        return &s[1..s.len() - 1];
    }
    s
}

fn parse_f64(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok()
}

/// temperature: только конечное число в диапазоне API (0..=2). NaN/∞ иначе
/// ломают JSON тела запроса.
fn is_valid_temperature(v: f64) -> bool {
    v.is_finite() && (0.0..=2.0).contains(&v)
}

fn parse_temperature(s: &str) -> Option<f64> {
    parse_f64(s).filter(|v| is_valid_temperature(*v))
}

fn parse_u64(s: &str) -> Option<u64> {
    s.trim().parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_are_sensible() {
        let cfg = Config::default();
        assert_eq!(cfg.provider, "gigachat");
        assert!(cfg.api_key.is_empty());
        assert_eq!(cfg.model, "GigaChat-Pro");
        assert_eq!(cfg.temperature, 0.7);
        assert_eq!(cfg.timeout_secs, 120);
        assert!(!cfg.is_dark_theme());
    }

    #[test]
    fn config_provider_aliases_and_openai_defaults() {
        for alias in ["openai", "OpenAI", "open-ai", "oai", "openai_compatible"] {
            let cfg = Config::from_file_text(&format!("provider = {alias}\n"));
            assert_eq!(cfg.provider, "openai", "alias {alias}");
            assert_eq!(cfg.api_endpoint, OPENAI_DEFAULT_ENDPOINT);
            assert_eq!(cfg.model, OPENAI_DEFAULT_MODEL);
        }
        for alias in ["gigachat", "GigaChat", "sber", "sberbank"] {
            let cfg = Config::from_file_text(&format!("provider = {alias}\n"));
            assert_eq!(cfg.provider, "gigachat", "alias {alias}");
            assert_eq!(cfg.api_endpoint, GIGACHAT_DEFAULT_ENDPOINT);
        }

        // Явные endpoint/модель не перетираются дефолтами провайдера.
        let cfg = Config::from_file_text(
            "provider = openai\napi_endpoint = http://localhost:1234/v1\nmodel = local-model\napi_key = k\n",
        );
        assert_eq!(cfg.api_endpoint, "http://localhost:1234/v1");
        assert_eq!(cfg.model, "local-model");
        assert_eq!(cfg.api_key, "k");

        // Неизвестный провайдер из файла игнорируется.
        let cfg = Config::from_file_text("provider = gemini\n");
        assert_eq!(cfg.provider, "gigachat");
    }

    #[test]
    fn config_file_text_parses_keys_and_comments_and_quotes() {
        let cfg = Config::from_file_text(
            "# комментарий\n; тоже комментарий\nclient_id = \"cid\"\nclient_secret='sec'\n\
             model = GigaChat\ntemperature = 0.5\ntimeout_secs=60\nworkspace = ./ws\ntheme=dark\n",
        );
        assert_eq!(cfg.client_id, "cid");
        assert_eq!(cfg.client_secret, "sec");
        assert_eq!(cfg.model, "GigaChat");
        assert_eq!(cfg.temperature, 0.5);
        assert_eq!(cfg.timeout_secs, 60);
        assert_eq!(cfg.workspace, PathBuf::from("./ws"));
        assert!(cfg.is_dark_theme());
    }

    #[test]
    fn config_theme_names_aliases_and_unknown_values() {
        let cases = [
            ("light", "fai", false),
            ("fai", "fai", false),
            ("dark", "fai-dark", true),
            ("violet", "violet", false),
            ("lavender", "violet", false),
            ("paper", "paper", false),
            ("midnight", "midnight", true),
            ("nord", "nord", true),
        ];
        for (input, canonical, dark) in cases {
            let cfg = Config::from_file_text(&format!("theme = {input}\n"));
            assert_eq!(cfg.theme, canonical, "тема {input}");
            assert_eq!(cfg.is_dark_theme(), dark, "тёмность темы {input}");
        }

        // Неизвестное значение из файла игнорируется, дефолт остаётся.
        let cfg = Config::from_file_text("theme = solarized-neon\n");
        assert_eq!(cfg.theme, "fai");
        assert!(!cfg.is_dark_theme());
    }

    #[test]
    fn config_file_unknown_keys_and_bad_numbers_are_ignored() {
        let mut cfg = Config::default();
        cfg.merge_file_text("no_such_key = x\ntemperature = not_a_number\nleeway_secs = nope\n");
        assert_eq!(cfg.temperature, 0.7);
        assert_eq!(cfg.leeway_secs, 120);
    }

    #[tokio::test]
    async fn config_cli_overrides_beats_env_and_file() {
        let mut cfg = Config {
            client_id: "file-cid".to_string(),
            ..Default::default()
        };
        let overrides = CliOverrides {
            client_id: Some("cli-cid".to_string()),
            temperature: Some(1.0),
            theme: Some("dark".to_string()),
            ..Default::default()
        };
        cfg.merge_cli(&overrides);
        assert_eq!(cfg.client_id, "cli-cid");
        assert_eq!(cfg.temperature, 1.0);
        assert!(cfg.is_dark_theme());
    }

    #[test]
    fn config_rejects_nan_temperature_and_zero_timeout() {
        let cfg = Config::from_file_text("temperature = NaN\ntimeout_secs = 0\n");
        assert_eq!(cfg.temperature, 0.7);
        assert_eq!(cfg.timeout_secs, 120);
    }

    #[test]
    fn config_workspace_empty_kept_for_caller() {
        // workspace заполняется текущим каталогом в load(); merge сам не трогает.
        let cfg = Config::default();
        assert!(cfg.workspace.as_os_str().is_empty());
    }

    #[test]
    fn profile_names_are_validated_and_case_sensitive() {
        assert_eq!(normalize_profile_name(" work "), Some("work"));
        assert_eq!(normalize_profile_name("Work"), Some("Work"));
        assert_eq!(normalize_profile_name("a.b-c_1"), Some("a.b-c_1"));
        assert_eq!(normalize_profile_name(""), None);
        assert_eq!(normalize_profile_name("   "), None);
        assert_eq!(normalize_profile_name("bad name"), None);
        assert_eq!(normalize_profile_name("a/b"), None);
    }

    #[test]
    fn profile_sections_merge_per_key_with_project_winning() {
        let global = FileLayer::parse(
            "provider = gigachat\nmodel = GigaChat-Pro\n\
             [profile.work]\nprovider = openai\ntemperature = 1.2\n",
        );
        let project = FileLayer::parse("temperature = 0.3\n[profile.work]\nmodel = local-model\n");
        let mut cfg = Config::default();
        cfg.apply_layers(&[global, project], "work");
        assert_eq!(cfg.profile, "work");
        assert_eq!(cfg.provider, "openai", "глобальный профиль");
        assert_eq!(
            cfg.model, "local-model",
            "проектный профиль бьёт глобальный"
        );
        assert_eq!(
            cfg.temperature, 0.3,
            "проектный top-level бьёт глобальный профиль"
        );
    }

    #[test]
    fn profile_sections_cannot_override_global_workspace_or_theme() {
        let layer = FileLayer::parse(
            "[profile.work]\nworkspace = /tmp/elsewhere\ntheme = nord\nmodel = m\n",
        );
        let mut cfg = Config::default();
        cfg.apply_layers(&[layer], "work");
        assert_eq!(cfg.model, "m");
        assert!(cfg.workspace.as_os_str().is_empty());
        assert_eq!(cfg.theme, fai_theme::DEFAULT_THEME);
    }

    #[test]
    fn invalid_profile_sections_are_ignored_and_top_level_profile_selects() {
        let layer = FileLayer::parse(
            "profile = Work\n[profile.bad name]\nmodel = nope\n\
             [other]\nmodel = also-no\n[profile.Work]\nmodel = real\n",
        );
        assert_eq!(layer.selected.as_deref(), Some("Work"));
        assert_eq!(layer.profile_names(), vec!["Work".to_string()]);
        let mut cfg = Config::default();
        cfg.apply_layers(&[layer], "Work");
        assert_eq!(cfg.model, "real");
    }

    #[test]
    fn unknown_profile_selection_does_not_apply_any_profile() {
        let layer = FileLayer::parse("[profile.work]\nmodel = work-model\n");
        let mut cfg = Config::default();
        cfg.apply_layers(&[layer], "missing");
        assert_eq!(cfg.profile, "missing");
        assert_eq!(cfg.model, GIGACHAT_DEFAULT_MODEL);
    }

    #[test]
    fn invalid_cli_profile_is_an_error() {
        let bad = CliOverrides {
            profile: Some("bad name".to_string()),
            ..Default::default()
        };
        assert!(resolve_profile(&bad, &[]).is_err());
        let good = CliOverrides {
            profile: Some(" work ".to_string()),
            ..Default::default()
        };
        assert_eq!(resolve_profile(&good, &[]).unwrap(), "work");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("faicode-{tag}-{}-{nanos}", std::process::id()))
    }

    #[tokio::test]
    async fn list_profiles_reads_the_explicit_config_file() {
        let dir = temp_dir("profiles");
        tokio::fs::create_dir_all(&dir).await.expect("mkdir");
        let path = dir.join("fai.conf");
        tokio::fs::write(
            &path,
            "provider = gigachat\n[profile.work]\nmodel = a\n[profile.local]\nprovider = openai\n",
        )
        .await
        .expect("write");
        let overrides = CliOverrides {
            config_file: Some(path),
            ..Default::default()
        };
        let names = list_profiles(&overrides).await.expect("list");
        assert_eq!(names, vec!["local".to_string(), "work".to_string()]);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
