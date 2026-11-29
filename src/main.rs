//! faicode — TUI agent (R7) with a headless mode (R8): JSON on stdout, exit
//! codes 0 / 1 / 3.
//!
//! Default mode is the TUI (R7): three zones (log / input / status), Rounded
//! borders, colors from theme, Ctrl-C restores the terminal; the input goes to
//! the agent loop (R2/R3/R5) on the provider (R1) with tools (R6) and the
//! workspace sandbox (R4). Headless (`--headless`) reads the prompt from
//! `--prompt` / a positional argument / stdin and prints exactly one JSON line
//! to stdout (`{"result":"..."}` / `{"error":"..."}`), exit codes 0 (success) /
//! 1 (error) / 3 (cancelled). Provider settings priority: CLI flags > env
//! (`FAI_*`) > config file (`--config`, `./fai.conf`, `~/.fai/config`) >
//! defaults.
//!
//! No blocking IO in async: stdin/config reading is tokio::fs/tokio::io,
//! Ctrl-C is tokio::signal. No unwrap/expect. Colors only in src/theme.rs.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use faicode::config::CliOverrides;
use faicode::{format_headless_error, run_app, run_headless, HeadlessOutput};
use tokio_util::sync::CancellationToken;

/// Имя бинарника для сообщений об ошибках разбора CLI (R8).
const BIN_NAME: &str = "faicode";

/// Разобранные аргументы CLI.
#[derive(Debug, Default, Clone, PartialEq)]
struct CliArgs {
    /// Headless-режим (R8): флаг (режим по умолчанию для bin-флоу).
    headless: bool,
    /// `--tui` — явный флаг TUI-режима (без эффекта, TUI и так по умолчанию).
    tui: bool,
    /// Промпт: `--prompt TEXT` или позиционный аргумент, иначе stdin (R8).
    prompt: Option<String>,
    /// Корень песочницы (R4): `--workspace PATH` (здесь; приоритет CLI).
    workspace: Option<PathBuf>,
    /// Путь к конфиг-файлу настроек (провайдер и прочее).
    config_file: Option<PathBuf>,
    /// OAuth client_id (R1, приоритет CLI над env/файлом).
    client_id: Option<String>,
    /// OAuth client_secret (R1, приоритет CLI над env/файлом).
    client_secret: Option<String>,
    /// OAuth-эндпоинт (R1).
    auth_endpoint: Option<String>,
    /// API-эндпоинт chat/completions (R1).
    api_endpoint: Option<String>,
    /// Имя модели (R1).
    model: Option<String>,
    /// temperature (R1).
    temperature: Option<f64>,
    /// Таймаут сетевого запроса, сек (R1/R8).
    timeout_secs: Option<u64>,
    /// Запас обновления токена, сек (R1).
    leeway_secs: Option<u64>,
    /// Тема TUI: `light`/`dark`.
    theme: Option<String>,
    /// Запрошена справка (R8: текст в stdout, код 0 — успех, не прогон).
    help: bool,
    /// Запрошена версия (R8: текст в stdout, код 0 — успех, не прогон).
    version: bool,
}

/// Разбор аргументов командной строки (R8). Ошибка — текст в stderr и код 1
/// (только коды 0/1/3 по R8), не паника.
fn parse_args() -> Result<CliArgs, String> {
    let mut argv: Vec<String> = std::env::args().collect();
    let tokens = argv.split_off(1);
    parse_tokens(&tokens)
}

/// Значение флага, требующего параметр (R8): чистый Err без паники.
fn flag_value<'a>(
    iter: &mut std::iter::Peekable<std::slice::Iter<'a, String>>,
    flag: &str,
) -> Result<String, String> {
    iter.next()
        .cloned()
        .ok_or_else(|| format!("{BIN_NAME}: {flag} требует значение"))
}

/// Чистый разбор токенов CLI (R8) — без чтения процесса, тестируется.
fn parse_tokens(tokens: &[String]) -> Result<CliArgs, String> {
    let mut args = CliArgs::default();
    let mut iter = tokens.iter().peekable();
    while let Some(token) = iter.next() {
        match token.as_str() {
            "--headless" => {
                // Headless — режим по умолчанию для bin; флаг принимается
                // для совместимости и ничего не меняет.
                args.headless = true;
            }
            "--tui" => {
                // TUI — режим по умолчанию; флаг явный, поведение то же.
                args.tui = true;
            }
            "--prompt" => {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("{BIN_NAME}: --prompt требует значение"))?;
                args.prompt = Some(value.clone());
            }
            "--workspace" => {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("{BIN_NAME}: --workspace требует путь"))?;
                args.workspace = Some(PathBuf::from(value));
            }
            "--config" => {
                args.config_file = Some(PathBuf::from(flag_value(&mut iter, "--config")?));
            }
            "--client-id" => args.client_id = Some(flag_value(&mut iter, "--client-id")?),
            "--client-secret" => {
                args.client_secret = Some(flag_value(&mut iter, "--client-secret")?);
            }
            "--auth-endpoint" => {
                args.auth_endpoint = Some(flag_value(&mut iter, "--auth-endpoint")?);
            }
            "--api-endpoint" => {
                args.api_endpoint = Some(flag_value(&mut iter, "--api-endpoint")?);
            }
            "--model" => args.model = Some(flag_value(&mut iter, "--model")?),
            "--temperature" => {
                let raw = flag_value(&mut iter, "--temperature")?;
                args.temperature = Some(raw.parse::<f64>().map_err(|_| {
                    format!("{BIN_NAME}: --temperature требует число, получено {raw}")
                })?);
            }
            "--timeout" => {
                let raw = flag_value(&mut iter, "--timeout")?;
                args.timeout_secs = Some(raw.parse::<u64>().map_err(|_| {
                    format!("{BIN_NAME}: --timeout требует целое число секунд, получено {raw}")
                })?);
            }
            "--leeway" => {
                let raw = flag_value(&mut iter, "--leeway")?;
                args.leeway_secs = Some(raw.parse::<u64>().map_err(|_| {
                    format!("{BIN_NAME}: --leeway требует целое число секунд, получено {raw}")
                })?);
            }
            "--theme" => args.theme = Some(flag_value(&mut iter, "--theme")?),
            "--help" | "-h" => args.help = true,
            "--version" | "-V" => args.version = true,
            other => {
                if other.starts_with('-') {
                    return Err(format!("{BIN_NAME}: неизвестный аргумент: {other}"));
                }
                // Позиционный аргумент — промпт (первый позиционный).
                if args.prompt.is_some() {
                    return Err(format!(
                        "{BIN_NAME}: промпт задан дважды (позиционно и --prompt)"
                    ));
                }
                args.prompt = Some(other.to_string());
            }
        }
    }
    Ok(args)
}

/// Переопределения CLI из разобранных аргументов для сборки конфига.
fn cli_overrides(args: &CliArgs) -> CliOverrides {
    CliOverrides {
        client_id: args.client_id.clone(),
        client_secret: args.client_secret.clone(),
        auth_endpoint: args.auth_endpoint.clone(),
        api_endpoint: args.api_endpoint.clone(),
        model: args.model.clone(),
        temperature: args.temperature,
        timeout_secs: args.timeout_secs,
        leeway_secs: args.leeway_secs,
        workspace: args.workspace.clone(),
        theme: args.theme.clone(),
        config_file: args.config_file.clone(),
    }
}

/// Прочитать промпт из stdin, если он не задан аргументом (R8): асинхронное
/// построчное чтение tokio::io — не блокирующий IO. Пустой/закрытый stdin —
/// пустой промпт, не ошибка.
async fn read_prompt_from_stdin() -> String {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let mut lines: Vec<String> = Vec::new();
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break, // EOF
            Ok(_) => lines.push(line.clone()),
            Err(_) => break,
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n")
    }
}

/// Прочее headless-прогона (R8) — общий путь для `--headless`: конфиг уже
/// собран (провайдер из настроек), workspace из конфига. Одна JSON-строка и
/// код возврата 0 / 1 / 3, никогда не паника и не зависание.
async fn run_headless_mode(config: &faicode::config::Config, prompt: String) -> HeadlessOutput {
    let model: Arc<dyn faicode::agent::Model> =
        Arc::new(faicode::GigaChatProvider::from_config(config));
    let token = CancellationToken::new();
    // Ctrl-C (R8, по аналогии с R7): отмена токена -> чистый выход кодом 3.
    // Сигнал не поддерживается/вне TTY — просто не срабатывает, не ошибка.
    let cancel_token = token.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        cancel_token.cancel();
    });
    run_headless(model, &config.workspace, &prompt, &token).await
}

/// Напечатать результат headless-прогона (R8): ровно одна JSON-строка в stdout
/// (контракт R8 — «JSON в stdout»), пояснение — в stderr. Возвращает код для
/// `process::exit` (0 / 1 / 3 — других кодов не бывает).
fn emit(out: &HeadlessOutput) -> i32 {
    // JSON всегда одна строка (проверено r8-тестами); println! не добавляет
    // ничего лишнего к валидности.
    println!("{}", out.json);
    if out.code != 0 {
        let _ = writeln!(
            std::io::stderr(),
            "{BIN_NAME}: exit {code}: {json}",
            code = out.code,
            json = out.json
        );
    }
    out.code
}

#[tokio::main]
async fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(message) => {
            // R8: битый CLI — код 1 (только 0/1/3), JSON об ошибке в stdout
            // (контракт «JSON в stdout» держится и на ошибке разбора), пояснение
            // в stderr. Не паника, не зависание.
            let out = HeadlessOutput {
                json: format_headless_error(&message),
                code: 1,
            };
            let code = emit(&out);
            std::process::exit(code);
        }
    };
    if args.help {
        // Справка — не прогон: текст в stdout, код 0 (R8: 0 — успех).
        println!(
            "faicode — TUI agent (R7) with headless mode (R8)\n\
             usage: faicode [--tui | --headless] [--prompt TEXT] [--workspace PATH]\n\
                            [--config PATH] [--client-id ID] [--client-secret SECRET]\n\
                            [--auth-endpoint URL] [--api-endpoint URL] [--model NAME]\n\
                            [--temperature N] [--timeout SECS] [--leeway SECS] [--theme light|dark]\n\
                            [--help] [--version]\n\
             TUI by default; headless: stdout is one JSON line {{\"result\":\"...\"}} / {{\"error\":\"...\"}}\n\
             exit codes: 0 — success, 1 — error, 3 — cancelled\n"
        );
        std::process::exit(0);
    }
    if args.version {
        println!("faicode {}\n", env!("CARGO_PKG_VERSION"));
        std::process::exit(0);
    }

    let overrides = cli_overrides(&args);
    let config = match faicode::config::Config::load(&overrides).await {
        Ok(c) => c,
        Err(message) => {
            let out = HeadlessOutput {
                json: format_headless_error(&format!("config: {message}")),
                code: 1,
            };
            let code = emit(&out);
            let _ = writeln!(std::io::stderr(), "{BIN_NAME}: config: {message}");
            std::process::exit(code);
        }
    };

    if args.headless {
        // Headless (R8): промпт аргументом/stdin — как раньше; workspace из конфига.
        let prompt = match args.prompt {
            Some(p) => p,
            None => read_prompt_from_stdin().await,
        };
        let out = run_headless_mode(&config, prompt).await;
        let code = emit(&out);
        std::process::exit(code);
    }

    // TUI по умолчанию (R7): живой агент в трёх зонах, Ctrl-C — отмена/выход.
    if let Err(e) = run_app(&config, args.prompt).await {
        let _ = writeln!(std::io::stderr(), "{BIN_NAME}: tui: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r8_parse_tokens_prompt_and_workspace_from_flags() {
        let args = parse_tokens(&[
            "--headless".to_string(),
            "--prompt".to_string(),
            "hello".to_string(),
            "--workspace".to_string(),
            "C:\\tmp".to_string(),
        ])
        .unwrap();
        assert_eq!(args.prompt, Some("hello".to_string()));
        assert_eq!(args.workspace, Some(PathBuf::from("C:\\tmp")));
        assert!(!args.help);
    }

    #[test]
    fn r8_parse_tokens_positional_prompt_and_help_version_flags() {
        // Один позиционный аргумент — промпт, без «дважды».
        let args = parse_tokens(&["say".to_string(), "hello".to_string()]).unwrap_err();
        assert!(args.contains("промпт задан дважды"));
        let args = parse_tokens(&["say".to_string()]).unwrap();
        assert_eq!(args.prompt, Some("say".to_string()));
        let args = parse_tokens(&["--help".to_string(), "--version".to_string()]).unwrap();
        assert!(args.help);
        assert!(args.version);
        assert!(args.prompt.is_none());
    }

    #[test]
    fn r8_parse_tokens_positional_prompt_duplicate_is_error() {
        let err = parse_tokens(&["run".to_string(), "again".to_string()]).unwrap_err();
        assert!(err.contains("промпт задан дважды"));
    }

    #[test]
    fn r8_parse_tokens_unknown_flag_and_missing_value_are_errors_no_panic() {
        let err = parse_tokens(&["--unknown-flag".to_string()]).unwrap_err();
        assert!(err.contains("неизвестный аргумент"));
        let err = parse_tokens(&["--prompt".to_string()]).unwrap_err();
        assert!(err.contains("--prompt требует значение"));
        let err = parse_tokens(&["--workspace".to_string()]).unwrap_err();
        assert!(err.contains("--workspace требует путь"));
        // Флаги без значений не паникуют и не зависают — чистый Err.
    }

    #[test]
    fn r8_parse_tokens_settings_flags_parse_without_panic() {
        let args = parse_tokens(&[
            "--tui".to_string(),
            "--client-id".to_string(),
            "cid".to_string(),
            "--client-secret".to_string(),
            "sec".to_string(),
            "--auth-endpoint".to_string(),
            "https://a".to_string(),
            "--api-endpoint".to_string(),
            "https://b".to_string(),
            "--model".to_string(),
            "GigaChat".to_string(),
            "--temperature".to_string(),
            "0.5".to_string(),
            "--timeout".to_string(),
            "60".to_string(),
            "--leeway".to_string(),
            "90".to_string(),
            "--theme".to_string(),
            "dark".to_string(),
        ])
        .unwrap();
        assert!(args.tui);
        assert_eq!(args.client_id, Some("cid".to_string()));
        assert_eq!(args.client_secret, Some("sec".to_string()));
        assert_eq!(args.model, Some("GigaChat".to_string()));
        assert_eq!(args.temperature, Some(0.5));
        assert_eq!(args.timeout_secs, Some(60));
        assert_eq!(args.leeway_secs, Some(90));
        assert_eq!(args.theme, Some("dark".to_string()));

        let err = parse_tokens(&["--temperature".to_string(), "abc".to_string()]).unwrap_err();
        assert!(err.contains("--temperature требует число"));
        let err = parse_tokens(&["--timeout".to_string(), "abc".to_string()]).unwrap_err();
        assert!(err.contains("--timeout требует целое число секунд"));
        let err = parse_tokens(&["--leeway".to_string()]).unwrap_err();
        assert!(err.contains("--leeway требует значение"));
        let err = parse_tokens(&["--model".to_string()]).unwrap_err();
        assert!(err.contains("--model требует значение"));
    }

    /// Собрать (актуальный) бинарник fai для bin-тестов R8.
    ///
    /// `cargo test` не пересобирает dev-артефакт `target/debug/faicode.exe`
    /// (только тестовый бинарник), а `CARGO_BIN_EXE_fai` в unit-тестах самого
    /// bin-крейта cargo не выставляет — поэтому собираем `cargo build --bin
    /// fai` из теста один раз (OnceLock; блокирующий IO в тесте допустим —
    /// запрет касается async-путей, не приёмочных тестов). Падаем с причиной,
    /// если собрать невозможно: тест честно красный, а не «зелёный на старом
    /// артефакте» (именно старый faicode.exe и давал exit 0 вместо 1).
    fn fai_bin() -> &'static std::path::PathBuf {
        use std::sync::OnceLock;

        static BIN: OnceLock<std::path::PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let cand = manifest
                .join("target")
                .join("debug")
                .join(if cfg!(windows) {
                    "faicode.exe"
                } else {
                    "faicode"
                });
            let built = std::process::Command::new("cargo")
                .args(["build", "--bin", "faicode"])
                .current_dir(&manifest)
                .output();
            match built {
                Ok(o) if o.status.success() && cand.exists() => cand,
                _ => panic!(
                    "R8: не удалось собрать актуальный бинарник fai (cargo build --bin fai): {:?}",
                    cand
                ),
            }
        })
    }

    /// Запустить бинарник fai с таймаутом (R8 «не зависание»): висящий
    /// сетевой шаг не должен держать тест вечно — по истечении лимита тест
    /// падает с причиной вместо зависания. Возвращает None только при таймауте.
    fn run_fai_bin(args: &[&str], timeout_secs: u64) -> Option<std::process::Output> {
        let mut cmd = std::process::Command::new(fai_bin().as_os_str());
        cmd.args(args);
        cmd.env_remove("FAI_CLIENT_ID");
        cmd.env_remove("FAI_CLIENT_SECRET");
        cmd.stdin(std::process::Stdio::null());
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        let handle = std::thread::spawn(move || cmd.output());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
        loop {
            if handle.is_finished() {
                return handle.join().ok().and_then(|r| r.ok());
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    /// Приёмочный тест R8 (bin, как r4_/r6_/r7_ в src): запуск собранного
    /// бинарника без сети/секретов. Провайдер (R1) честно падает (пустой
    /// client_id -> OAuth-ошибка до/на сетевом шаге, таймаут reqwest рвёт
    /// зависшее соединение), не зависает: stdout — ровно одна валидная
    /// JSON-строка {"error":"..."}, код возврата 1.
    #[test]
    fn r8_binary_headless_runs_and_exits_one_with_single_error_json_line_without_network() {
        let output = run_fai_bin(&["--headless", "--prompt", "hello"], 240)
            .expect("R8: бинарник fai не собрался/не запустился/завис (лимит 240с)");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.code(),
            Some(1),
            "R8: без сети headless выходит кодом 1 (только 0/1/3), stdout:\n{stdout}"
        );
        assert_eq!(
            stdout.lines().count(),
            1,
            "R8: stdout — ровно одна строка, получено:\n{stdout}"
        );
        let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| {
            panic!("R8: stdout — одна валидная JSON-строка, получено:\n{stdout}")
        });
        assert!(
            parsed.get("error").is_some(),
            "R8: при ошибке в stdout ключ error, получено:\n{stdout}"
        );
        assert!(
            parsed.get("result").is_none(),
            "R8: при ошибке в stdout не должно быть result, получено:\n{stdout}"
        );
    }

    #[test]
    fn r8_binary_unknown_flag_exits_one_with_single_error_json_line() {
        let output = run_fai_bin(&["--headless", "--prompt", "hi", "--unknown-flag"], 90)
            .expect("R8: бинарник fai не собрался/не запустился/завис (лимит 90с)");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.code(),
            Some(1),
            "R8: битый аргумент -> код 1 (только 0/1/3), stdout:\n{stdout}"
        );
        assert_eq!(
            stdout.lines().count(),
            1,
            "R8: stdout — ровно одна строка, получено:\n{stdout}"
        );
        let _parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| {
            panic!("R8: stdout при битом аргументе — валидный JSON, получено:\n{stdout}")
        });
    }

    #[test]
    fn r8_binary_help_exits_zero_and_version_exits_zero() {
        let help = run_fai_bin(&["--help"], 90)
            .expect("R8: бинарник fai не собрался/не запустился/завис (лимит 90с)");
        assert_eq!(
            help.status.code(),
            Some(0),
            "R8: --help -> код 0 (успех, не прогон), stdout:\n{}",
            String::from_utf8_lossy(&help.stdout)
        );
        let version = run_fai_bin(&["--version"], 90)
            .expect("R8: бинарник fai не собрался/не запустился/завис (лимит 90с)");
        assert_eq!(
            version.status.code(),
            Some(0),
            "R8: --version -> код 0 (успех, не прогон), stdout:\n{}",
            String::from_utf8_lossy(&version.stdout)
        );
    }

    /// Headless без промпта и без stdin (stdin null) — пустой промпт, не
    /// паника: провайдер всё равно падает кодом 1 с одной JSON-строкой.
    #[test]
    fn r8_binary_headless_empty_prompt_exits_one_with_single_error_json_line() {
        let output = run_fai_bin(&["--headless"], 240)
            .expect("R8: бинарник fai не собрался/не запустился/завис (лимит 240с)");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.code(),
            Some(1),
            "R8: пустой промпт без сети -> код 1 (только 0/1/3), stdout:\n{stdout}"
        );
        assert_eq!(
            stdout.lines().count(),
            1,
            "R8: stdout — ровно одна строка, получено:\n{stdout}"
        );
        let _parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap_or_else(|_| {
            panic!("R8: stdout — одна валидная JSON-строка, получено:\n{stdout}")
        });
    }
}
