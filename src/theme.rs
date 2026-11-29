//! Палитра FAI (ФИИ МГУ). Светлая тема по умолчанию.
//!
//! `muted` светлой темы затемнён из `#9b9fb6`, потому что исходный даёт
//! контраст 2.19 на `bg` — нечитаемо. `accent` на `bg` даёт 4.02,
//! использовать только для bold и рамок, не для основного текста.
//! `ok`/`warn`/`err` — добавка вне бренда.

/// Светлая тема (по умолчанию).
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

/// Тёмная тема.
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
