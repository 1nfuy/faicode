//! Палитры FAI (ФИИ МГУ, ai.msu.ru) и дополнительные темы.
//!
//! Все цвета интерфейса живут только здесь: `tui.rs` разбирает hex в `Color`
//! и не содержит цветовых литералов. `fai` — светлая тема FAI MSU по
//! умолчанию; `violet` — светлая лавандовая на основе поверхности сайта;
//! `paper` — тёплая светлая; `fai-dark` — тёмная FAI; `midnight` — почти
//! чёрная с фиолетовыми акцентами из градиента сайта; `nord` — нейтральная
//! тёмная.
//!
//! `muted` светлой темы затемнён из `#9b9fb6`, потому что исходный даёт
//! контраст 2.19 на `bg` — нечитаемо. `accent` на `bg` даёт 4.02,
//! использовать только для bold и рамок, не для основного текста.
//! `ok`/`warn`/`err` — добавка вне бренда.

// ---------------------------------------------------------------------------
// Имена тем и нормализация.
// ---------------------------------------------------------------------------

/// Канонические имена тем в порядке переключения Ctrl-T.
pub const THEME_NAMES: [&str; 6] = ["fai", "violet", "paper", "fai-dark", "midnight", "nord"];

/// Тема по умолчанию (светлая FAI MSU).
pub const DEFAULT_THEME: &str = "fai";

/// Каноническое имя темы из значения CLI/env/файла.
///
/// `None` — имя неизвестно: файл/env такое значение игнорируют, а CLI
/// сообщает об ошибке.
pub fn normalize_theme_name(value: &str) -> Option<&'static str> {
    let lowered = value.trim().to_ascii_lowercase();
    let normalized = lowered.replace('_', "-");
    match normalized.as_str() {
        "light" | "fai" | "fai-light" => Some("fai"),
        "violet" | "lavender" | "fai-violet" => Some("violet"),
        "paper" | "sepia" => Some("paper"),
        "dark" | "fai-dark" => Some("fai-dark"),
        "midnight" | "night" | "fai-midnight" => Some("midnight"),
        "nord" => Some("nord"),
        _ => None,
    }
}

/// Тёмная ли тема с таким именем (неизвестное имя — светлая, как дефолт).
pub fn is_dark_theme_name(name: &str) -> bool {
    matches!(
        normalize_theme_name(name),
        Some("fai-dark") | Some("midnight") | Some("nord")
    )
}

// ---------------------------------------------------------------------------
// Палитры.
// ---------------------------------------------------------------------------

/// Светлая тема `fai` (по умолчанию).
pub const LIGHT_BG: &str = "#ebebeb";
pub const LIGHT_SURFACE: &str = "#eef1f6";
pub const LIGHT_FG: &str = "#12163a";
pub const LIGHT_MUTED: &str = "#656776";
pub const LIGHT_ACCENT: &str = "#3b62ff";
pub const LIGHT_EMPHASIS: &str = "#130BB9";
pub const LIGHT_BORDER: &str = "#ccd5f3";
pub const LIGHT_OK: &str = "#1c7046";
pub const LIGHT_WARN: &str = "#8a5a00";
pub const LIGHT_ERR: &str = "#b3261e";

/// Тёмная тема `fai-dark`.
pub const DARK_BG: &str = "#061049";
pub const DARK_SURFACE: &str = "#12163a";
pub const DARK_FG: &str = "#ffffff";
pub const DARK_MUTED: &str = "#aab0d6";
pub const DARK_ACCENT: &str = "#6683ff";
pub const DARK_EMPHASIS: &str = "#ccd5f3";
pub const DARK_BORDER: &str = "#3b62ff";
pub const DARK_OK: &str = "#5fd39a";
pub const DARK_WARN: &str = "#ffcf70";
pub const DARK_ERR: &str = "#ff9a8f";

/// Светлая лавандовая тема `violet` (surface/sky/lavender сайта ai.msu.ru).
pub const VIOLET_BG: &str = "#f5f6fa";
pub const VIOLET_SURFACE: &str = "#eef1f6";
pub const VIOLET_FG: &str = "#12163a";
pub const VIOLET_MUTED: &str = "#5f6478";
pub const VIOLET_ACCENT: &str = "#6449ff";
pub const VIOLET_EMPHASIS: &str = "#310ad2";
pub const VIOLET_BORDER: &str = "#ccd5f3";
pub const VIOLET_OK: &str = "#1c7046";
pub const VIOLET_WARN: &str = "#8a5a00";
pub const VIOLET_ERR: &str = "#b3261e";

/// Тёплая светлая тема `paper`.
pub const PAPER_BG: &str = "#f8f6f1";
pub const PAPER_SURFACE: &str = "#efece3";
pub const PAPER_FG: &str = "#1f1b16";
pub const PAPER_MUTED: &str = "#6a6255";
pub const PAPER_ACCENT: &str = "#001ca2";
pub const PAPER_EMPHASIS: &str = "#1a0cc0";
pub const PAPER_BORDER: &str = "#d9cfb9";
pub const PAPER_OK: &str = "#1c7046";
pub const PAPER_WARN: &str = "#8a5a00";
pub const PAPER_ERR: &str = "#a3261c";

/// Тёмная тема `midnight` (градиент сайта: чёрный → navy → фиолетовый).
pub const MIDNIGHT_BG: &str = "#000000";
pub const MIDNIGHT_SURFACE: &str = "#000b46";
pub const MIDNIGHT_FG: &str = "#ffffff";
pub const MIDNIGHT_MUTED: &str = "#aab0d6";
pub const MIDNIGHT_ACCENT: &str = "#6449ff";
pub const MIDNIGHT_EMPHASIS: &str = "#d9ecff";
pub const MIDNIGHT_BORDER: &str = "#3b62ff";
pub const MIDNIGHT_OK: &str = "#5fd39a";
pub const MIDNIGHT_WARN: &str = "#ffcf70";
pub const MIDNIGHT_ERR: &str = "#ff9a8f";

/// Нейтральная тёмная тема `nord`.
pub const NORD_BG: &str = "#2e3440";
pub const NORD_SURFACE: &str = "#3b4252";
pub const NORD_FG: &str = "#eceff4";
pub const NORD_MUTED: &str = "#a3abbd";
pub const NORD_ACCENT: &str = "#88c0d0";
pub const NORD_EMPHASIS: &str = "#8fbcbb";
pub const NORD_BORDER: &str = "#4c566a";
pub const NORD_OK: &str = "#a3be8c";
pub const NORD_WARN: &str = "#ebcb8b";
pub const NORD_ERR: &str = "#bf616a";
