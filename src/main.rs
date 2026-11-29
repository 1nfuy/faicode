//! fai — headless entry point (R8): JSON в stdout, коды возврата 0 / 1 / 3.
//!
//! Бинарник всегда работает в headless-режиме (R8): промпт из `--prompt` /
//! позиционного аргумента / stdin, агентский цикл (R2/R3/R5) с инструментами
//! (R6) и песочницей workspace (R4) поверх провайдера (R1). В stdout печатается
//! ровно одна JSON-строка (`{"result":"..."}` / `{"error":"..."}`), процесс
//! выходит с кодом 0 (успех) / 1 (ошибка) / 3 (отмена). TUI (R7) живёт в
//! `crate::tui` и здесь не запускается.
//!
//! Никакого блокирующего IO в async: чтение stdin — tokio::io, Ctrl-C —
//! tokio::signal. Никаких unwrap/expect.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use fai::{format_headless_error, run_headless, HeadlessOutput};
use tokio_util::sync::CancellationToken;

/// Имя бинарника для сообщений об ошибках разбора CLI (R8).
const BIN_NAME: &str = "fai";

/// Разобранные аргументы CLI headless-режима (R8).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct CliArgs {
    /// Промпт: `--prompt TEXT` или позиционный аргумент, иначе stdin.
    prompt: Option<String>,
    /// Корень песочницы (R4): `--workspace PATH` или текущий каталог.
    workspace: Option<PathBuf>,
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

/// Чистый разбор токенов CLI (R8) — без чтения процесса, тестируется.
fn parse_tokens(tokens: &[String]) -> Result<CliArgs, String> {
    let mut args = CliArgs::default();
    let mut iter = tokens.iter().peekable();
    while let Some(token) = iter.next() {
        match token.as_str() {
            "--headless" => {
                // Headless — режим по умолчанию для bin; флаг принимается
                // для совместимости и ничего не меняет.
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

/// Запустить headless-прогон (R8): возвращает одну JSON-строку для stdout и
/// код возврата 0 / 1 / 3. Никогда не паникует и не зависает (лимит шагов R5
/// ограничивает цикл даже при «зацикленной» модели; отмена через токен —
/// чистый выход кодом 3).
async fn run(args: CliArgs) -> HeadlessOutput {
    if args.help {
        // Справка — не прогон: текст в stdout, код 0 (R8: 0 — успех).
        return HeadlessOutput {
            json: format!(
                "fai — headless-агент (R8)\n\
                 использование: fai [--prompt ТЕКСТ] [--workspace ПУТЬ] [--headless] [--help] [--version]\n\
                 stdout: одна JSON-строка {{\"result\":\"...\"}} / {{\"error\":\"...\"}}\n\
                 коды возврата: 0 — успех, 1 — ошибка, 3 — отмена\n"
            ),
            code: 0,
        };
    }
    if args.version {
        return HeadlessOutput {
            json: format!("fai {}\n", env!("CARGO_PKG_VERSION")),
            code: 0,
        };
    }
    let prompt = match args.prompt {
        Some(p) => p,
        None => read_prompt_from_stdin().await,
    };
    let workspace = match args.workspace {
        Some(w) => w,
        None => match std::env::current_dir() {
            Ok(c) => c,
            Err(e) => {
                return HeadlessOutput {
                    json: format_headless_error(&format!("workspace: {e}")),
                    code: 1,
                };
            }
        },
    };
    // R1: реальный провайдер внедряется в bin; без сети/без секретов шаг
    // модели честно падает -> код 1 с {"error":"model: ..."}, не паника и
    // не зависание (токен пуст, таймауты reqwest рвут запрос).
    let model: Arc<dyn fai::agent::Model> = Arc::new(fai::GigaChatProvider::new(
        &std::env::var("FAI_CLIENT_ID").unwrap_or_default(),
        &std::env::var("FAI_CLIENT_SECRET").unwrap_or_default(),
    ));
    let token = CancellationToken::new();
    // Ctrl-C (R8, по аналогии с R7): отмена токена -> чистый выход кодом 3.
    // Сигнал не поддерживается/вне TTY — просто не срабатывает, не ошибка.
    let cancel_token = token.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        cancel_token.cancel();
    });
    run_headless(model, &workspace, &prompt, &token).await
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
    let out = run(args).await;
    let code = emit(&out);
    std::process::exit(code);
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

    /// Собрать (актуальный) бинарник fai для bin-тестов R8.
    ///
    /// `cargo test` не пересобирает dev-артефакт `target/debug/fai.exe`
    /// (только тестовый бинарник), а `CARGO_BIN_EXE_fai` в unit-тестах самого
    /// bin-крейта cargo не выставляет — поэтому собираем `cargo build --bin
    /// fai` из теста один раз (OnceLock; блокирующий IO в тесте допустим —
    /// запрет касается async-путей, не приёмочных тестов). Падаем с причиной,
    /// если собрать невозможно: тест честно красный, а не «зелёный на старом
    /// артефакте» (именно старый fai.exe и давал exit 0 вместо 1).
    fn fai_bin() -> &'static std::path::PathBuf {
        use std::sync::OnceLock;

        static BIN: OnceLock<std::path::PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let cand = manifest
                .join("target")
                .join("debug")
                .join(if cfg!(windows) { "fai.exe" } else { "fai" });
            let built = std::process::Command::new("cargo")
                .args(["build", "--bin", "fai"])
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
        let parsed: serde_json::Value =
            serde_json::from_str(stdout.trim()).unwrap_or_else(|_| {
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
}