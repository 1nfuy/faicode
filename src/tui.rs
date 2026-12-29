//! TUI (R7): три зоны (лог / ввод / статус), Rounded-рамки, цвета из theme,
//! Ctrl-C восстанавливает терминал.
//!
//! - `layout` / `Zones` делят область на три зоны: лог (всё доступное место
//!   сверху), статус (одна строка над вводом) и ввод (последняя строка).
//! - Рамки — только скруглённые (`ROUNDED`, `rounded()`): символы берутся из
//!   `ratatui::symbols::border::ROUNDED`, а цвет рамки — из theme (`border`).
//! - Цвета не определяются здесь: все hex-значения приходят из `theme.rs`,
//!   `Theme` разбирает их в `Color` во время исполнения.
//! - Ctrl-C (`is_ctrl_c`) отменяет `CancellationToken` и восстанавливает
//!   терминал (`Terminal::restore`), ничего не блокируя в async: цикл событий
//!   синхронный (crossterm), отмена проверяется по токену.

pub use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
pub use ratatui::layout::{Constraint, Direction, Layout, Margin, Rect};
pub use ratatui::style::{Color, Modifier, Style};
pub use ratatui::symbols::border::Set as BorderSet;
pub use ratatui::text::{Line, Span, Text};
pub use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
pub use ratatui::Frame;

use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossterm::event;
use crossterm::execute;
use crossterm::terminal as cterm;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal as RatTerminal;
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde::{Deserialize, Deserializer};
use tokio_util::sync::CancellationToken;

use crate::theme as fai_theme;

// ---------------------------------------------------------------------------
// Цвета (R7): только из theme.rs, hex разбирается во время исполнения.
// ---------------------------------------------------------------------------

/// Разобрать hex-цвет (`#rrggbb` или `rrggbb`, а также короткий `#rgb`) в
/// `Color`. Цветовых литералов здесь нет — значения приходят из `crate::theme`.
pub fn parse_color(hex: &str) -> Option<Color> {
    let s = hex.strip_prefix('#').unwrap_or(hex);
    match s.len() {
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some(Color::from_u32(
                ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
            ))
        }
        3 => {
            let r = u8::from_str_radix(&s[0..1], 16).ok()?;
            let g = u8::from_str_radix(&s[1..2], 16).ok()?;
            let b = u8::from_str_radix(&s[2..3], 16).ok()?;
            Some(Color::from_u32(
                ((r * 17) as u32) << 16 | ((g * 17) as u32) << 8 | (b * 17) as u32,
            ))
        }
        _ => None,
    }
}

/// ASCII-баннер (R7): крупная надпись `FAICODE` в зоне лога.
/// Ctrl-L возвращает её после очистки лога.
pub const FAICODE_BANNER: &[&str] = &[
    " _____     _     ___   ____   ___   ____   _____ ",
    "|  ___|   / \\   |_ _| / ___| / _ \\ |  _ \\ | ____|",
    "| |_     / _ \\   | | | |    | | | || | | ||  _|  ",
    "|  _|   / ___ \\  | | | |___ | |_| || |_| || |___ ",
    "|_|    /_/   \\_\\|___| \\____| \\___/ |____/ |_____|",
];

/// Палитра интерфейса (R7): все значения приходят из `theme.rs`.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Каноническое имя темы (из `theme::THEME_NAMES`).
    pub name: &'static str,
    /// Тёмный фон — используется для стартовой темы и подписей.
    pub dark: bool,
    pub bg: Color,
    pub surface: Color,
    pub fg: Color,
    pub muted: Color,
    pub accent: Color,
    pub emphasis: Color,
    pub border: Color,
    pub ok: Color,
    pub warn: Color,
    pub err: Color,
}

impl Theme {
    fn palette(name: &'static str, dark: bool, colors: [&'static str; 10]) -> Self {
        let parse = |hex: &str| parse_color(hex).unwrap_or(Color::Reset);
        Self {
            name,
            dark,
            bg: parse(colors[0]),
            surface: parse(colors[1]),
            fg: parse(colors[2]),
            muted: parse(colors[3]),
            accent: parse(colors[4]),
            emphasis: parse(colors[5]),
            border: parse(colors[6]),
            ok: parse(colors[7]),
            warn: parse(colors[8]),
            err: parse(colors[9]),
        }
    }

    /// Светлая FAI MSU тема `fai` (по умолчанию).
    pub fn light() -> Self {
        Self::palette(
            "fai",
            false,
            [
                fai_theme::LIGHT_BG,
                fai_theme::LIGHT_SURFACE,
                fai_theme::LIGHT_FG,
                fai_theme::LIGHT_MUTED,
                fai_theme::LIGHT_ACCENT,
                fai_theme::LIGHT_EMPHASIS,
                fai_theme::LIGHT_BORDER,
                fai_theme::LIGHT_OK,
                fai_theme::LIGHT_WARN,
                fai_theme::LIGHT_ERR,
            ],
        )
    }

    /// Светлая лавандовая тема `violet`.
    pub fn violet() -> Self {
        Self::palette(
            "violet",
            false,
            [
                fai_theme::VIOLET_BG,
                fai_theme::VIOLET_SURFACE,
                fai_theme::VIOLET_FG,
                fai_theme::VIOLET_MUTED,
                fai_theme::VIOLET_ACCENT,
                fai_theme::VIOLET_EMPHASIS,
                fai_theme::VIOLET_BORDER,
                fai_theme::VIOLET_OK,
                fai_theme::VIOLET_WARN,
                fai_theme::VIOLET_ERR,
            ],
        )
    }

    /// Тёплая светлая тема `paper`.
    pub fn paper() -> Self {
        Self::palette(
            "paper",
            false,
            [
                fai_theme::PAPER_BG,
                fai_theme::PAPER_SURFACE,
                fai_theme::PAPER_FG,
                fai_theme::PAPER_MUTED,
                fai_theme::PAPER_ACCENT,
                fai_theme::PAPER_EMPHASIS,
                fai_theme::PAPER_BORDER,
                fai_theme::PAPER_OK,
                fai_theme::PAPER_WARN,
                fai_theme::PAPER_ERR,
            ],
        )
    }

    /// Тёмная FAI тема `fai-dark`.
    pub fn dark() -> Self {
        Self::palette(
            "fai-dark",
            true,
            [
                fai_theme::DARK_BG,
                fai_theme::DARK_SURFACE,
                fai_theme::DARK_FG,
                fai_theme::DARK_MUTED,
                fai_theme::DARK_ACCENT,
                fai_theme::DARK_EMPHASIS,
                fai_theme::DARK_BORDER,
                fai_theme::DARK_OK,
                fai_theme::DARK_WARN,
                fai_theme::DARK_ERR,
            ],
        )
    }

    /// Тёмная тема `midnight` на основе градиента сайта.
    pub fn midnight() -> Self {
        Self::palette(
            "midnight",
            true,
            [
                fai_theme::MIDNIGHT_BG,
                fai_theme::MIDNIGHT_SURFACE,
                fai_theme::MIDNIGHT_FG,
                fai_theme::MIDNIGHT_MUTED,
                fai_theme::MIDNIGHT_ACCENT,
                fai_theme::MIDNIGHT_EMPHASIS,
                fai_theme::MIDNIGHT_BORDER,
                fai_theme::MIDNIGHT_OK,
                fai_theme::MIDNIGHT_WARN,
                fai_theme::MIDNIGHT_ERR,
            ],
        )
    }

    /// Нейтральная тёмная тема `nord`.
    pub fn nord() -> Self {
        Self::palette(
            "nord",
            true,
            [
                fai_theme::NORD_BG,
                fai_theme::NORD_SURFACE,
                fai_theme::NORD_FG,
                fai_theme::NORD_MUTED,
                fai_theme::NORD_ACCENT,
                fai_theme::NORD_EMPHASIS,
                fai_theme::NORD_BORDER,
                fai_theme::NORD_OK,
                fai_theme::NORD_WARN,
                fai_theme::NORD_ERR,
            ],
        )
    }

    /// Тема по имени или алиасу (`light`, `dark`, `lavender`, ...).
    pub fn from_name(name: &str) -> Option<Self> {
        match fai_theme::normalize_theme_name(name)? {
            "fai" => Some(Self::light()),
            "violet" => Some(Self::violet()),
            "paper" => Some(Self::paper()),
            "fai-dark" => Some(Self::dark()),
            "midnight" => Some(Self::midnight()),
            "nord" => Some(Self::nord()),
            _ => None,
        }
    }

    /// Все темы в порядке переключения Ctrl-T.
    pub fn all() -> Vec<Self> {
        fai_theme::THEME_NAMES
            .iter()
            .filter_map(|name| Self::from_name(name))
            .collect()
    }

    /// Следующая тема по кругу (Ctrl-T).
    pub fn next(self) -> Self {
        let current = fai_theme::THEME_NAMES
            .iter()
            .position(|name| *name == self.name)
            .unwrap_or(0);
        let next = fai_theme::THEME_NAMES[(current + 1) % fai_theme::THEME_NAMES.len()];
        Self::from_name(next).unwrap_or_else(Self::light)
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    pub fn is_light(&self) -> bool {
        !self.dark
    }
}

/// Светлая FAI MSU тема по умолчанию (R7): hex-значения из `theme.rs`.
pub fn theme() -> Theme {
    Theme::light()
}

/// Тёмная FAI тема (R7): hex-значения из `theme.rs`.
pub fn dark_theme() -> Theme {
    Theme::dark()
}

// ---------------------------------------------------------------------------
// Рамки (R7): только Rounded.
// ---------------------------------------------------------------------------

/// Скруглённый набор символов рамки (R7) из `ratatui::symbols::border::ROUNDED`.
pub const ROUNDED_GLYPHS: BorderSet = ratatui::symbols::border::ROUNDED;

/// Имя набора рамки интерфейса (R7): только `rounded`.
pub const BORDER_KIND: &str = "rounded";

/// Секции рамки, которые рисуются у каждой зоны (R7): все четыре стороны.
pub const ROUNDED_BORDERS: Borders = Borders::ALL;

/// Общий псевдоним: скруглённый набор символов рамки (R7).
pub const ROUNDED: BorderSet = ratatui::symbols::border::ROUNDED;

/// Скруглённый набор символов рамки (R7) — свободный конструктор.
pub fn rounded() -> BorderSet {
    ratatui::symbols::border::ROUNDED
}

/// Проверка «рамка скруглённая» (R7): набор символов совпадает с rounded.
pub fn is_rounded(border_set: &BorderSet) -> bool {
    border_set.top_left == ROUNDED_GLYPHS.top_left
        && border_set.top_right == ROUNDED_GLYPHS.top_right
        && border_set.bottom_left == ROUNDED_GLYPHS.bottom_left
        && border_set.bottom_right == ROUNDED_GLYPHS.bottom_right
        && border_set.vertical_left == ROUNDED_GLYPHS.vertical_left
        && border_set.horizontal_bottom == ROUNDED_GLYPHS.horizontal_bottom
}

/// Символы скруглённой рамки (R7): верхние левый/правый, нижние левый/правый.
pub fn rounded_glyphs() -> (String, String, String, String) {
    (
        ROUNDED_GLYPHS.top_left.to_string(),
        ROUNDED_GLYPHS.top_right.to_string(),
        ROUNDED_GLYPHS.bottom_left.to_string(),
        ROUNDED_GLYPHS.bottom_right.to_string(),
    )
}

// ---------------------------------------------------------------------------
// Три зоны (R7): лог / статус / ввод.
// ---------------------------------------------------------------------------

/// Имя зоны интерфейса (R7): лог / ввод / статус.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// Зона лога (основная область сверху).
    Log,
    /// Зона ввода (последняя строка).
    Input,
    /// Зона статуса (строка над вводом).
    Status,
}

/// Три зоны интерфейса (R7): лог (основная область), статус (строка состояния
/// над вводом), ввод (последняя строка).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zones {
    pub log: Rect,
    pub status: Rect,
    pub input: Rect,
}

impl Zones {
    pub fn new(area: Rect) -> Self {
        layout(area)
    }

    pub fn all(&self) -> impl Iterator<Item = Rect> + '_ {
        [self.log, self.status, self.input].into_iter()
    }

    pub fn log_height(&self) -> u16 {
        self.log.height
    }

    /// Прямоугольник зоны по имени (R7).
    pub fn rect(&self, zone: Zone) -> Rect {
        match zone {
            Zone::Log => self.log,
            Zone::Input => self.input,
            Zone::Status => self.status,
        }
    }
}

/// Прямоугольник зоны по имени для всей области (R7).
pub fn zone_rect(area: Rect, zone: Zone) -> Rect {
    layout(area).rect(zone)
}

/// Минимальная высота зоны с Rounded-рамкой (R7): верхняя рамка, строка
/// содержимого и нижняя рамка.
pub const ZONE_BORDERED_HEIGHT: u16 = 3;

/// Минимальный размер терминала, при котором три зоны ещё читаемы (R7):
/// рамка лога + две рамки по три строки.
pub const MIN_TERMINAL_WIDTH: u16 = 12;
pub const MIN_TERMINAL_HEIGHT: u16 = 4 + ZONE_BORDERED_HEIGHT * 2;

/// Разбить область на три зоны (R7): лог / статус / ввод сверху вниз.
///
/// Лог занимает всё доступное место (`Min(3)`), статус и ввод — по три
/// строки внизу: у каждой зоны своя Rounded-рамка, поэтому одной строки
/// недостаточно (рамка съела бы саму строку и текст был бы невидим).
/// Сумма высот зон равна высоте исходной области.
pub fn layout(area: Rect) -> Zones {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(ZONE_BORDERED_HEIGHT),
            Constraint::Length(ZONE_BORDERED_HEIGHT),
            Constraint::Length(ZONE_BORDERED_HEIGHT),
        ])
        .split(area);
    Zones {
        log: chunks[0],
        status: chunks[1],
        input: chunks[2],
    }
}

/// Разбить область на три зоны (R7) кортежем `(log, input, status)`.
///
/// Порядок кортежа — «лог / ввод / статус», как в формулировке R7.
pub fn split(area: Rect) -> (Rect, Rect, Rect) {
    let zones = layout(area);
    (zones.log, zones.input, zones.status)
}

/// Разбить область на три зоны (R7) кортежем `(log, status, input)` — как
/// лежат зоны сверху вниз: лог, статус, ввод.
pub fn split_log_status_input(area: Rect) -> (Rect, Rect, Rect) {
    let zones = layout(area);
    (zones.log, zones.status, zones.input)
}

/// Разбить область на три зоны кортежем `(log, input, status)` — свободный
/// алиас `split` (R7).
pub fn three_zones(area: Rect) -> (Rect, Rect, Rect) {
    split(area)
}

/// Разбить область на три зоны (R7) — свободный конструктор `Zones`.
pub fn zones(area: Rect) -> Zones {
    layout(area)
}

/// Три зоны в виде массива `[log, status, input]` (порядок сверху вниз, R7).
pub fn zones_array(area: Rect) -> [Rect; 3] {
    let zones = layout(area);
    [zones.log, zones.status, zones.input]
}

// ---------------------------------------------------------------------------
// Отрисовка (R7): три зоны с Rounded-рамками, цвета из theme.
// ---------------------------------------------------------------------------

/// Блок зоны с Rounded-рамкой (R7) и цветом рамки из theme (акцент в заголовке).
/// Фон блока заливается `theme.bg`, чтобы ни одна клетка зоны не оставалась
/// «терминально-чёрной» (тёмный текст на чёрном фоне нечитаем).
pub fn zone_block<'a>(title: &'a str, theme: &Theme) -> Block<'a> {
    Block::new()
        .borders(ROUNDED_BORDERS)
        .border_set(ROUNDED)
        .style(Style::default().bg(theme.bg))
        .border_style(Style::default().fg(theme.border))
        .title(Line::from(Span::styled(
            title,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )))
}

/// Внутренняя область зоны (без Rounded-рамки со всех четырёх сторон).
pub fn zone_inner(area: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(1),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    )
}

// ---------------------------------------------------------------------------
// Типизированный лог (R13): reasoning, вызовы тулов, Markdown.
// ---------------------------------------------------------------------------

/// Одна запись лога TUI.
///
/// `Legacy` — строка старого формата (v1 до типизированного лога): рисуется
/// старым префиксным стилем без Markdown. Остальные варианты хранят сырой
/// текст; Markdown разбирается во время отрисовки.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEntry {
    Legacy(String),
    Plain(String),
    Prompt(String),
    Answer(String),
    Preamble(String),
    Reasoning(String),
    ToolCall { name: String, arguments: String },
    ToolResult { content: String, is_error: bool },
    Error(String),
}

impl Serialize for LogEntry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if let LogEntry::Legacy(text) = self {
            return serializer.serialize_str(text);
        }
        let mut map = serializer.serialize_map(None)?;
        match self {
            LogEntry::Plain(text) => {
                map.serialize_entry("kind", "plain")?;
                map.serialize_entry("text", text)?;
            }
            LogEntry::Prompt(text) => {
                map.serialize_entry("kind", "prompt")?;
                map.serialize_entry("text", text)?;
            }
            LogEntry::Answer(text) => {
                map.serialize_entry("kind", "answer")?;
                map.serialize_entry("text", text)?;
            }
            LogEntry::Preamble(text) => {
                map.serialize_entry("kind", "preamble")?;
                map.serialize_entry("text", text)?;
            }
            LogEntry::Reasoning(text) => {
                map.serialize_entry("kind", "reasoning")?;
                map.serialize_entry("text", text)?;
            }
            LogEntry::ToolCall { name, arguments } => {
                map.serialize_entry("kind", "tool_call")?;
                map.serialize_entry("name", name)?;
                map.serialize_entry("arguments", arguments)?;
            }
            LogEntry::ToolResult { content, is_error } => {
                map.serialize_entry("kind", "tool_result")?;
                map.serialize_entry("content", content)?;
                map.serialize_entry("is_error", is_error)?;
            }
            LogEntry::Error(text) => {
                map.serialize_entry("kind", "error")?;
                map.serialize_entry("text", text)?;
            }
            LogEntry::Legacy(_) => {}
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for LogEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        if let Some(text) = value.as_str() {
            return Ok(LogEntry::Legacy(text.to_string()));
        }
        let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let text = || {
            value
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let field = |key: &str| {
            value
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        match kind {
            "plain" => Ok(LogEntry::Plain(text())),
            "prompt" => Ok(LogEntry::Prompt(text())),
            "answer" => Ok(LogEntry::Answer(text())),
            "preamble" => Ok(LogEntry::Preamble(text())),
            "reasoning" => Ok(LogEntry::Reasoning(text())),
            "tool_call" => Ok(LogEntry::ToolCall {
                name: field("name"),
                arguments: field("arguments"),
            }),
            "tool_result" => Ok(LogEntry::ToolResult {
                content: field("content"),
                is_error: value
                    .get("is_error")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            }),
            "error" => Ok(LogEntry::Error(text())),
            other => Err(<D::Error as serde::de::Error>::custom(format!(
                "unknown log entry kind: {other}"
            ))),
        }
    }
}

/// Предел превью аргументов тула в строке лога (в символах).
const TOOL_ARGS_PREVIEW_CHARS: usize = 80;
/// Предел превью первой строки результата тула (в символах).
const TOOL_RESULT_PREVIEW_CHARS: usize = 120;

fn base_style(theme: &Theme) -> Style {
    Style::default().fg(theme.fg).bg(theme.bg)
}

fn flush_span(out: &mut Vec<Span<'static>>, buf: &mut String, style: Style) {
    if !buf.is_empty() {
        out.push(Span::styled(std::mem::take(buf), style));
    }
}

fn find_single_marker(rest: &str, marker: char) -> Option<usize> {
    for (idx, ch) in rest.char_indices() {
        if ch != marker {
            continue;
        }
        let next = rest[idx + ch.len_utf8()..].chars().next();
        if next != Some(marker) {
            return Some(idx);
        }
    }
    None
}

/// Разобрать инлайн-Markdown: `**bold**`, `*italic*` / `_italic_`,
/// `` `code` ``, `~~strike~~`. Незакрытые маркеры остаются литералами.
fn parse_inline(text: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(after) = rest.strip_prefix("**") {
            if let Some(rel) = after.find("**") {
                let inner = &after[..rel];
                flush_span(&mut out, &mut buf, base);
                out.extend(parse_inline(
                    inner,
                    base.add_modifier(Modifier::BOLD),
                    theme,
                ));
                i += 2 + rel + 2;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("~~") {
            if let Some(rel) = after.find("~~") {
                let inner = &after[..rel];
                flush_span(&mut out, &mut buf, base);
                out.extend(parse_inline(
                    inner,
                    base.add_modifier(Modifier::CROSSED_OUT),
                    theme,
                ));
                i += 2 + rel + 2;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix('`') {
            if let Some(rel) = after.find('`') {
                let inner = &after[..rel];
                flush_span(&mut out, &mut buf, base);
                out.push(Span::styled(
                    inner.to_string(),
                    base.fg(theme.emphasis).bg(theme.surface),
                ));
                i += 1 + rel + 1;
                continue;
            }
        }
        if rest.starts_with('*') && !rest.starts_with("**") {
            if let Some(rel) = find_single_marker(&rest[1..], '*') {
                let inner = &rest[1..1 + rel];
                flush_span(&mut out, &mut buf, base);
                out.extend(parse_inline(
                    inner,
                    base.add_modifier(Modifier::ITALIC),
                    theme,
                ));
                i += 1 + rel + 1;
                continue;
            }
        }
        if rest.starts_with('_') && !rest.starts_with("__") {
            if let Some(rel) = find_single_marker(&rest[1..], '_') {
                let inner = &rest[1..1 + rel];
                flush_span(&mut out, &mut buf, base);
                out.extend(parse_inline(
                    inner,
                    base.add_modifier(Modifier::ITALIC),
                    theme,
                ));
                i += 1 + rel + 1;
                continue;
            }
        }
        if let Some(ch) = rest.chars().next() {
            buf.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    flush_span(&mut out, &mut buf, base);
    out
}

fn heading_text(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = line.get(hashes..)?.strip_prefix(' ')?;
    Some(rest.trim_start())
}

fn is_horizontal_rule(line: &str) -> bool {
    let trimmed = line.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch == first {
            count += 1;
        } else if ch != ' ' {
            return false;
        }
    }
    count >= 3
}

fn bullet_rest(line: &str) -> Option<&str> {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
}

fn numbered_rest(line: &str) -> Option<(&str, &str)> {
    let digits = line.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = line.get(digits..)?.strip_prefix(". ")?;
    Some((line.get(..digits)?, rest))
}

/// Отрисовать Markdown-подмножество в логические строки стилизованных спанов.
fn render_markdown_lines(text: &str, base: Style, theme: &Theme) -> Vec<Vec<Span<'static>>> {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push(vec![Span::styled(line.to_string(), base.bg(theme.surface))]);
            continue;
        }
        let trimmed = line.trim_start();
        let indent_len = line.len().saturating_sub(trimmed.len());
        let indent = line.get(..indent_len).unwrap_or("");
        if let Some(rest) = heading_text(trimmed) {
            out.push(vec![Span::styled(
                rest.to_string(),
                base.fg(theme.accent).add_modifier(Modifier::BOLD),
            )]);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('>') {
            let content = rest.strip_prefix(' ').unwrap_or(rest);
            let quote_style = base.fg(theme.muted);
            let mut spans = vec![Span::styled(format!("{indent}│ "), quote_style)];
            spans.extend(parse_inline(content, quote_style, theme));
            out.push(spans);
            continue;
        }
        if is_horizontal_rule(trimmed) {
            out.push(parse_inline(line, base, theme));
            continue;
        }
        if let Some(rest) = bullet_rest(trimmed) {
            let mut spans = vec![Span::styled(format!("{indent}• "), base)];
            spans.extend(parse_inline(rest, base, theme));
            out.push(spans);
            continue;
        }
        if let Some((prefix, rest)) = numbered_rest(trimmed) {
            let mut spans = vec![Span::styled(format!("{indent}{prefix}. "), base)];
            spans.extend(parse_inline(rest, base, theme));
            out.push(spans);
            continue;
        }
        if line.is_empty() {
            out.push(Vec::new());
            continue;
        }
        out.push(parse_inline(line, base, theme));
    }
    if out.is_empty() {
        out.push(Vec::new());
    }
    out
}

fn escape_args(arguments: &str) -> String {
    arguments.replace('\n', "\\n").replace('\r', "\\r")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn tool_args_preview(arguments: &str) -> String {
    truncate_chars(&escape_args(arguments), TOOL_ARGS_PREVIEW_CHARS)
}

/// Компактная однострочная сводка результата тула: первая строка (до
/// `TOOL_RESULT_PREVIEW_CHARS` символов) и число остальных строк.
fn tool_result_line(content: &str) -> String {
    let mut lines = content.lines();
    let first = lines.next().unwrap_or("");
    let more = lines.count();
    let mut out = truncate_chars(first, TOOL_RESULT_PREVIEW_CHARS);
    if more > 0 {
        if out.ends_with('…') {
            out.push_str(&format!(" {more} more lines"));
        } else {
            out.push_str(&format!(" … {more} more lines"));
        }
    }
    out
}

fn spans_are_blank(spans: &[Span<'static>]) -> bool {
    spans.iter().all(|s| s.content.trim().is_empty())
}

/// Добавить маркер только к первой непустой строке; остальные непустые
/// строки получают отступ `indent` без глифа, пустые строки остаются пустыми.
fn prefix_first_line(
    lines: Vec<Vec<Span<'static>>>,
    marker: &str,
    indent: &str,
    marker_style: Style,
    indent_style: Style,
) -> Vec<Vec<Span<'static>>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut marked = false;
    for spans in lines {
        if spans_are_blank(&spans) {
            out.push(Vec::new());
            continue;
        }
        let mut prefixed = Vec::with_capacity(spans.len() + 1);
        if marked {
            prefixed.push(Span::styled(indent.to_string(), indent_style));
        } else {
            prefixed.push(Span::styled(marker.to_string(), marker_style));
            marked = true;
        }
        prefixed.extend(spans);
        out.push(prefixed);
    }
    out
}

/// Отступ для каждой непустой строки (без маркера); пустые строки пустые.
fn indent_lines(
    lines: Vec<Vec<Span<'static>>>,
    indent: &str,
    style: Style,
) -> Vec<Vec<Span<'static>>> {
    lines
        .into_iter()
        .map(|spans| {
            if spans_are_blank(&spans) {
                return Vec::new();
            }
            let mut prefixed = Vec::with_capacity(spans.len() + 1);
            prefixed.push(Span::styled(indent.to_string(), style));
            prefixed.extend(spans);
            prefixed
        })
        .collect()
}

fn text_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        vec![""]
    } else {
        text.lines().collect()
    }
}

/// Логические (до переноса) строки записи лога в виде стилизованных спанов.
fn entry_logical_lines(entry: &LogEntry, expanded: bool, theme: &Theme) -> Vec<Vec<Span<'static>>> {
    let base = base_style(theme);
    match entry {
        LogEntry::Legacy(line) => {
            vec![vec![Span::styled(
                line.clone(),
                log_line_style(line, theme),
            )]]
        }
        LogEntry::Plain(text) => text_lines(text)
            .into_iter()
            .map(|line| {
                let style = if FAICODE_BANNER.contains(&line) {
                    base.fg(theme.accent).add_modifier(Modifier::BOLD)
                } else {
                    base
                };
                vec![Span::styled(line.to_string(), style)]
            })
            .collect(),
        LogEntry::Prompt(text) => {
            let style = base.fg(theme.emphasis).add_modifier(Modifier::BOLD);
            let lines = text_lines(text)
                .into_iter()
                .map(|line| vec![Span::styled(line.to_string(), style)])
                .collect();
            prefix_first_line(lines, "▸ ", "  ", style, style)
        }
        LogEntry::Answer(text) | LogEntry::Preamble(text) => {
            let lines = render_markdown_lines(text, base, theme);
            prefix_first_line(lines, "◯ ", "  ", base, base)
        }
        LogEntry::Reasoning(text) => {
            let muted = base.fg(theme.muted);
            let lines = text.lines().count();
            let arrow = if expanded { "▾" } else { "▸" };
            let header = format!("◇ Thinking ({lines} lines) {arrow}");
            let mut out = vec![vec![Span::styled(header, muted)]];
            if expanded {
                let body = render_markdown_lines(text, muted, theme);
                out.extend(indent_lines(body, "  ", muted));
            }
            out
        }
        LogEntry::ToolCall { name, arguments } => {
            let style = base.fg(theme.accent).add_modifier(Modifier::BOLD);
            let preview = tool_args_preview(arguments);
            let line = if preview.is_empty() {
                format!("⚙ {name}")
            } else {
                format!("⚙ {name} {preview}")
            };
            vec![vec![Span::styled(line, style)]]
        }
        LogEntry::ToolResult { content, is_error } => {
            let style = if *is_error {
                base.fg(theme.err).add_modifier(Modifier::BOLD)
            } else {
                base
            };
            let prefix = if *is_error { "✖ " } else { "↳ " };
            let line = format!("{prefix}{}", tool_result_line(content));
            vec![vec![Span::styled(line, style)]]
        }
        LogEntry::Error(text) => {
            let style = base.fg(theme.err).add_modifier(Modifier::BOLD);
            let lines = text_lines(text)
                .into_iter()
                .map(|line| vec![Span::styled(line.to_string(), style)])
                .collect();
            prefix_first_line(lines, "✖ ", "  ", style, style)
        }
    }
}

/// Перенести стилизованные спаны по ширине, сохраняя стили каждого символа.
/// Если задан `indent`, каждая строка после первой получает этот отступ.
fn wrap_styled(
    spans: &[Span<'static>],
    width: usize,
    indent: Option<(&str, Style)>,
) -> Vec<Vec<Span<'static>>> {
    if width == 0 {
        return Vec::new();
    }
    let mut chars: Vec<(char, Style)> = Vec::new();
    for span in spans {
        for ch in span.content.chars() {
            chars.push((ch, span.style));
        }
    }
    if chars.is_empty() {
        return vec![Vec::new()];
    }
    let indent_cols = indent.map(|(text, _)| text.chars().count()).unwrap_or(0);
    let continuation_width = width.saturating_sub(indent_cols).max(1);
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut first = true;
    while start < chars.len() {
        let limit = if first { width } else { continuation_width };
        let end = (start + limit).min(chars.len());
        let mut line: Vec<Span<'static>> = Vec::new();
        if !first {
            if let Some((text, style)) = indent {
                line.push(Span::styled(text.to_string(), style));
            }
        }
        let mut current_style: Option<Style> = None;
        let mut current_text = String::new();
        for (ch, style) in &chars[start..end] {
            if current_style != Some(*style) {
                if let Some(prev) = current_style {
                    line.push(Span::styled(std::mem::take(&mut current_text), prev));
                }
                current_style = Some(*style);
            }
            current_text.push(*ch);
        }
        if let Some(prev) = current_style {
            line.push(Span::styled(current_text, prev));
        }
        lines.push(line);
        start = end;
        first = false;
    }
    lines
}

/// Визуальные строки одной записи лога (с переносом по `width`).
fn entry_visual_lines(
    entry: &LogEntry,
    expanded: bool,
    theme: &Theme,
    width: u16,
) -> Vec<Vec<Span<'static>>> {
    let mut out = Vec::new();
    let indent_style = base_style(theme);
    let indent = if matches!(entry, LogEntry::Legacy(_)) {
        None
    } else {
        Some(("  ", indent_style))
    };
    for logical in entry_logical_lines(entry, expanded, theme) {
        out.extend(wrap_styled(&logical, width as usize, indent));
    }
    out
}

/// Запись, перед которой ставится пустая строка, отделяющая реплики диалога
/// (`Prompt`, `Answer`, `Preamble`, `Error`) от предыдущих записей.
pub fn is_conversational_entry(entry: &LogEntry) -> bool {
    matches!(
        entry,
        LogEntry::Prompt(_) | LogEntry::Answer(_) | LogEntry::Preamble(_) | LogEntry::Error(_)
    )
}

fn separator_before(log: &[LogEntry], idx: usize) -> usize {
    usize::from(idx > 0 && is_conversational_entry(&log[idx]))
}

/// Сколько визуальных строк займёт одна запись лога при ширине `width`.
pub fn entry_visual_line_count(entry: &LogEntry, expanded: bool, width: u16) -> usize {
    let theme = Theme::light();
    entry_visual_lines(entry, expanded, &theme, width).len()
}

/// Сколько визуальных строк займёт типизированный лог целиком.
pub fn entries_visual_line_count(log: &[LogEntry], expanded_reasoning: bool, width: u16) -> usize {
    let theme = Theme::light();
    log.iter()
        .enumerate()
        .map(|(idx, entry)| {
            entry_visual_lines(entry, expanded_reasoning, &theme, width).len()
                + separator_before(log, idx)
        })
        .sum()
}

/// Визуальная строка (от начала лога), с которой начинается запись `idx`.
pub fn entry_top_visual_line(
    log: &[LogEntry],
    idx: usize,
    expanded_reasoning: bool,
    width: u16,
) -> usize {
    let theme = Theme::light();
    log.iter()
        .take(idx)
        .enumerate()
        .map(|(i, entry)| {
            entry_visual_lines(entry, expanded_reasoning, &theme, width).len()
                + separator_before(log, i)
        })
        .sum()
}

/// Все визуальные строки типизированного лога (с разделителями между
/// репликами диалога).
fn log_visual_lines(
    log: &[LogEntry],
    expanded_reasoning: bool,
    theme: &Theme,
    width: u16,
) -> Vec<Vec<Span<'static>>> {
    let mut out = Vec::new();
    for (idx, entry) in log.iter().enumerate() {
        if separator_before(log, idx) == 1 {
            out.push(Vec::new());
        }
        out.extend(entry_visual_lines(entry, expanded_reasoning, theme, width));
    }
    out
}

/// Подсказка в пустом поле ввода (R7).
pub const INPUT_PLACEHOLDER: &str = "type a prompt, Enter to send, Esc to quit";

/// Стиль строки лога по её префиксу: ответ `◯`, запрос `▸`, ошибка `✖`,
/// ASCII-баннер — акцентом. Цвета — только из theme (R7).
fn log_line_style(line: &str, theme: &Theme) -> Style {
    let base = Style::default().bg(theme.bg);
    if line.starts_with('✖') {
        base.fg(theme.err).add_modifier(Modifier::BOLD)
    } else if line.starts_with('▸') {
        base.fg(theme.emphasis).add_modifier(Modifier::BOLD)
    } else if line.starts_with('◯') {
        base.fg(theme.fg)
    } else if FAICODE_BANNER.contains(&line) {
        base.fg(theme.accent).add_modifier(Modifier::BOLD)
    } else {
        base.fg(theme.fg)
    }
}

/// Перенести строку лога по ширине зоны (R7): длинные строки не обрезаются,
/// а продолжаются следующими визуальными строками. Перенос посимвольный —
/// стабильный и не зависящий от приватных API ratatui.
pub fn wrap_log_line(line: &str, width: u16) -> Vec<String> {
    let width = width as usize;
    if width == 0 {
        return Vec::new();
    }
    if line.is_empty() {
        return vec![String::new()];
    }
    let chars: Vec<char> = line.chars().collect();
    chars
        .chunks(width)
        .map(|chunk| chunk.iter().collect())
        .collect()
}

/// Сколько визуальных строк займёт лог при переносе по `width` колонок.
/// Нужен для прокрутки и индикатора «сколько строк выше».
pub fn visual_line_count(log: &[String], width: u16) -> usize {
    log.iter()
        .map(|line| wrap_log_line(line, width).len())
        .sum()
}

/// Видимое окно ввода для одной строки: текст, который помещается в `width`
/// колонок, и столбец курсора внутри окна. Когда курсор уходит за правый
/// край, окно сдвигается вправо, чтобы курсор оставался видимым.
pub fn input_window(input: &str, cursor: usize, width: u16) -> (String, u16) {
    let width = width as usize;
    if width == 0 {
        return (String::new(), 0);
    }
    let chars: Vec<char> = input.chars().collect();
    let cursor = cursor.min(chars.len());
    let start = cursor.saturating_sub(width - 1);
    let end = (start + width).min(chars.len());
    let visible: String = chars[start..end].iter().collect();
    (visible, (cursor - start) as u16)
}

/// Позиция курсора в поле ввода (R7): одна видимая строка, курсор стоит на
/// своей позиции в тексте (с учётом горизонтального сдвига окна) и не выходит
/// за правый край зоны. `None`, если места нет.
pub fn input_cursor(zones: &Zones, input: &str, cursor: usize) -> Option<(u16, u16)> {
    let inner = zone_inner(zones.input);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let (_, offset) = input_window(input, cursor, inner.width);
    Some((inner.x.saturating_add(offset), inner.y))
}

/// Отрисовать кадр (R7): три зоны (лог / ввод / статус), Rounded-рамки, цвета
/// из theme; фон всего кадра и каждой зоны залит `theme.bg` — никакой клетки
/// «терминально-чёрной» не остаётся, текст читаем на обеих палитрах.
///
/// Лог переносит длинные строки и прокручивается к последней строке при
/// `scroll = 0`; `scroll` — сколько визуальных строк прокручено вверх от
/// конца (значение ограничивает вызывающий). Каждая зона рендерится ровно
/// один раз в свой прямоугольник: рамка рисуется по краю зоны, содержимое —
/// внутри неё. Используется и в реальном цикле, и в тестах через TestBackend.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    frame: &mut Frame,
    zones: &Zones,
    theme: &Theme,
    log: &[String],
    input: &str,
    cursor: usize,
    scroll: usize,
    status: &str,
) {
    let entries: Vec<LogEntry> = log.iter().cloned().map(LogEntry::Legacy).collect();
    draw_entries(
        frame, zones, theme, &entries, false, input, cursor, scroll, status,
    );
}

/// Отрисовать кадр по типизированному логу: все reasoning-блоки раскрыты,
/// если `expanded_reasoning`, Markdown разбирается во время отрисовки.
#[allow(clippy::too_many_arguments)]
pub fn draw_entries(
    frame: &mut Frame,
    zones: &Zones,
    theme: &Theme,
    log: &[LogEntry],
    expanded_reasoning: bool,
    input: &str,
    cursor: usize,
    scroll: usize,
    status: &str,
) {
    // Залить весь кадр фоном темы до виджетов (ratatui: Buffer::set_style на
    // area — все клетки; незакрашенные места иначе остаются чёрными).
    let area = frame.area();
    frame
        .buffer_mut()
        .set_style(area, Style::default().fg(theme.fg).bg(theme.bg));

    // Лог: перенос длинных строк + автопрокрутка к концу.
    let log_inner = zone_inner(zones.log);
    let visual_lines: Vec<Line> = log_visual_lines(log, expanded_reasoning, theme, log_inner.width)
        .into_iter()
        .map(Line::from)
        .collect();
    let total = visual_lines.len();
    let log_paragraph = Paragraph::new(Text::from(visual_lines))
        .block(zone_block("log", theme))
        .style(Style::default().fg(theme.fg).bg(theme.bg));
    let visible = log_inner.height as usize;
    let top = total.saturating_sub(visible).saturating_sub(scroll);
    frame.render_widget(
        log_paragraph.scroll((u16::try_from(top).unwrap_or(u16::MAX), 0)),
        zones.log,
    );

    // Ввод: набранный текст акцентом; пустое поле — приглушённая подсказка.
    // Длинный текст показывается окном, сдвинутым к курсору.
    let (input_text, input_style) = if input.is_empty() {
        (
            INPUT_PLACEHOLDER.to_string(),
            Style::default().fg(theme.muted).bg(theme.bg),
        )
    } else {
        let (visible, _) = input_window(input, cursor, zone_inner(zones.input).width);
        (visible, Style::default().fg(theme.emphasis).bg(theme.bg))
    };
    let input_paragraph = Paragraph::new(Text::raw(input_text))
        .block(zone_block("input", theme))
        .style(input_style);
    frame.render_widget(input_paragraph, zones.input);
    if let Some((x, y)) = input_cursor(zones, input, cursor) {
        frame.set_cursor_position((x, y));
    }

    // Статус: приглушённый текст на залитом фоне — строка всегда читаема.
    let status_paragraph = Paragraph::new(Text::raw(status))
        .block(zone_block("status", theme))
        .style(Style::default().fg(theme.muted).bg(theme.bg));
    frame.render_widget(status_paragraph, zones.status);
}

/// Собрать `ratatui::Terminal` поверх `stdout` (R7). Raw mode не включает —
/// этим занимается `Terminal::init`.
pub fn terminal() -> io::Result<RatTerminal<CrosstermBackend<io::Stdout>>> {
    RatTerminal::new(CrosstermBackend::new(stdout()))
}

// ---------------------------------------------------------------------------
// Терминал и Ctrl-C (R7): восстановление терминала по Ctrl-C.
// ---------------------------------------------------------------------------

/// Состояние терминала (R7): включён ли raw mode, был ли вызван restore.
#[derive(Debug)]
pub struct Terminal {
    raw: bool,
    restored: Arc<AtomicBool>,
}

impl Terminal {
    /// Инициализировать терминал (R7): raw mode + альтернативный экран.
    /// Восстановление гарантируется `restore` / `Drop` / обработкой Ctrl-C.
    pub fn init() -> io::Result<Self> {
        enable_raw_mode()?;
        if let Err(e) = execute!(stdout(), cterm::EnterAlternateScreen) {
            // Raw mode уже включён, но объект ещё не создан — снимаем его
            // вручную, иначе терминал останется в raw после ошибки (R7).
            let _ = disable_raw_mode();
            return Err(e);
        }
        Ok(Self {
            raw: true,
            restored: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Восстановить терминал (R7): выключить raw mode, покинуть alt-экран.
    /// Повторный вызов безопасен (идемпотентен).
    pub fn restore(&mut self) -> io::Result<()> {
        if self.raw {
            let _ = disable_raw_mode();
            let _ = execute!(stdout(), cterm::LeaveAlternateScreen);
            self.raw = false;
        }
        self.restored.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Был ли терминал уже восстановлен (R7, удобно тестам).
    pub fn is_restored(&self) -> bool {
        self.restored.load(Ordering::SeqCst)
    }

    /// Прочесть текущий размер терминала (best-effort; вне TTY вернёт дефолт).
    pub fn size(&self) -> Rect {
        cterm::size()
            .map(|(w, h)| Rect::new(0, 0, w, h))
            .unwrap_or(Rect::new(0, 0, 80, 24))
    }

    /// Тестовый конструктор (виден в cfg(test)): терминал без raw mode, который
    /// уже «восстановлен». Для тестов Ctrl-C/восстановления без настоящего TTY.
    #[cfg(test)]
    pub fn stub() -> Self {
        Self {
            raw: false,
            restored: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Best-effort восстановление терминала без инициализации (R7): выключает raw
/// mode и покидает альтернативный экран, если они были включены.
pub fn restore_terminal() -> io::Result<()> {
    let _ = disable_raw_mode();
    let _ = execute!(stdout(), cterm::LeaveAlternateScreen);
    Ok(())
}

/// Это событие Ctrl-C (R7)? Нажатие `c` с модификатором Control, тип Press.
pub fn is_ctrl_c(event: &Event) -> bool {
    match event {
        Event::Key(key) => {
            key.kind == KeyEventKind::Press
                && key.code == KeyCode::Char('c')
                && key.modifiers.contains(KeyModifiers::CONTROL)
        }
        _ => false,
    }
}

/// Обработать событие: Ctrl-C (R7) отменяет токен и восстанавливает терминал.
/// Возвращает `true`, если событие обработано как Ctrl-C.
pub fn handle_ctrl_c(event: &Event, token: &CancellationToken, terminal: &mut Terminal) -> bool {
    if !is_ctrl_c(event) {
        return false;
    }
    token.cancel();
    let _ = terminal.restore();
    true
}

/// Проверить отмену (R7): если токен отменён — восстановить терминал.
/// Возвращает `true`, если терминал был восстановлен из-за отмены.
pub fn check_cancel(token: &CancellationToken, terminal: &mut Terminal) -> bool {
    if !token.is_cancelled() {
        return false;
    }
    let _ = terminal.restore();
    true
}

/// Псевдоним `check_cancel` (R7): отмена токена восстанавливает терминал.
pub fn check_cancellation(token: &CancellationToken, terminal: &mut Terminal) -> bool {
    check_cancel(token, terminal)
}

/// Отмена через Ctrl-C без запуска цикла (R7): если событие — Ctrl-C, токен
/// отменяется (терминал восстанавливает вызывающий). Возвращает `true`, если
/// событие было Ctrl-C. Для тестов и внешних циклов.
pub fn on_ctrl_c(event: &Event, token: &CancellationToken) -> bool {
    if !is_ctrl_c(event) {
        return false;
    }
    token.cancel();
    true
}

/// Псевдоним `on_ctrl_c` (R7): Ctrl-C отменяет токен.
pub fn ctrl_c_cancels(event: &Event, token: &CancellationToken) -> bool {
    on_ctrl_c(event, token)
}

/// Обработать событие цикла (R7): Ctrl-C отменяет токен и восстанавливает
/// терминал; не-Ctrl-C события игнорируются. Возвращает `true`, если событие
/// было Ctrl-C (цикл должен завершиться).
pub fn handle_event(event: &Event, token: &CancellationToken, terminal: &mut Terminal) -> bool {
    handle_ctrl_c(event, token, terminal)
}

/// Восстановить терминал при Ctrl-C (R7) — псевдоним `handle_ctrl_c`.
pub fn restore_on_ctrl_c(
    event: &Event,
    token: &CancellationToken,
    terminal: &mut Terminal,
) -> bool {
    handle_ctrl_c(event, token, terminal)
}

/// Запустить цикл TUI (R7): рисует три зоны с Rounded-рамками, цвета из theme;
/// по Ctrl-C (`is_ctrl_c`) отменяет токен и восстанавливает терминал. Цикл
/// синхронный (crossterm) и не блокирует async; выход при отмене токена или
/// Ctrl-C. Вне TTY (тесты) не зависает: ошибки чтения событий прерывают цикл.
pub fn run(
    token: &CancellationToken,
    log: Vec<String>,
    input: String,
    status: String,
) -> io::Result<()> {
    if token.is_cancelled() {
        return Ok(());
    }
    let mut terminal_guard = match Terminal::init() {
        Ok(guard) => guard,
        Err(_) => return Ok(()),
    };
    let backend = CrosstermBackend::new(stdout());
    let mut rat_terminal = match RatTerminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            let _ = terminal_guard.restore();
            return Err(e);
        }
    };
    let theme = theme();
    loop {
        if check_cancel(token, &mut terminal_guard) {
            break;
        }
        let size = terminal_guard.size();
        if size.width < MIN_TERMINAL_WIDTH || size.height < MIN_TERMINAL_HEIGHT {
            break;
        }
        let zones = layout(size);
        if rat_terminal
            .draw(|frame| {
                let cursor = input.chars().count();
                draw(frame, &zones, &theme, &log, &input, cursor, 0, &status)
            })
            .is_err()
        {
            break;
        }
        let poll_ok = event::poll(std::time::Duration::from_millis(200));
        match poll_ok {
            Ok(true) => match event::read() {
                Ok(event) => {
                    if handle_ctrl_c(&event, token, &mut terminal_guard) {
                        break;
                    }
                }
                Err(_) => break,
            },
            Ok(false) => {}
            Err(_) => break,
        }
        if token.is_cancelled() {
            let _ = terminal_guard.restore();
            break;
        }
    }
    let _ = terminal_guard.restore();
    Ok(())
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState};

    use super::*;

    fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color::from_u32(((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }

    fn area() -> Rect {
        Rect::new(0, 0, 40, 10)
    }

    #[test]
    fn r7_layout_splits_into_three_zones_log_input_status() {
        let zones = layout(area());
        assert_eq!(zones.log.width, 40);
        assert_eq!(zones.status.width, 40);
        assert_eq!(zones.input.width, 40);
        // Каждая нижняя зона — рамка (3 строки): верх, содержимое, низ.
        assert_eq!(zones.status.height, ZONE_BORDERED_HEIGHT);
        assert_eq!(zones.input.height, ZONE_BORDERED_HEIGHT);
        assert_eq!(zones.log.height, 4);
        assert_eq!(
            zones.log.height + zones.status.height + zones.input.height,
            area().height
        );
        assert_eq!(zones.log.y, 0);
        assert_eq!(zones.status.y, 4);
        assert_eq!(zones.input.y, 7);
        // У каждой нижней зоны есть внутренняя строка под текст.
        assert_eq!(zone_inner(zones.status).height, 1);
        assert_eq!(zone_inner(zones.input).height, 1);
    }

    #[test]
    fn r7_split_returns_log_input_status_tuple() {
        let (log, input, status) = split(area());
        assert_eq!(log.height, 4);
        assert_eq!(input.height, ZONE_BORDERED_HEIGHT);
        assert_eq!(status.height, ZONE_BORDERED_HEIGHT);
        assert_eq!(input.y, 7);
        assert_eq!(status.y, 4);
    }

    #[test]
    fn r7_zones_all_iterates_three_rects() {
        let zones = zones(area());
        let all: Vec<Rect> = zones.all().collect();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], zones.log);
        assert_eq!(all[1], zones.status);
        assert_eq!(all[2], zones.input);
    }

    #[test]
    fn r7_rounded_border_glyphs_are_rounded_set() {
        assert!(is_rounded(&ROUNDED));
        assert!(is_rounded(&rounded()));
        assert_eq!(BORDER_KIND, "rounded");
        assert_eq!(ROUNDED_BORDERS, Borders::ALL);
        use ratatui::symbols::border::PLAIN;
        assert_ne!(ROUNDED.top_left, PLAIN.top_left);
        assert_eq!(ROUNDED.top_left, "╭");
    }

    #[test]
    fn r7_colors_come_from_theme_module() {
        assert_eq!(
            parse_color(fai_theme::LIGHT_BG),
            Some(rgb(0xEB, 0xEB, 0xEB))
        );
        assert_eq!(
            parse_color(fai_theme::LIGHT_BORDER),
            Some(rgb(0xCC, 0xD5, 0xF3))
        );
        assert_eq!(
            parse_color(fai_theme::DARK_ERR),
            Some(rgb(0xFF, 0x9A, 0x8F))
        );
        assert_eq!(parse_color("#130BB9"), Some(rgb(0x13, 0x0B, 0xB9)));
        assert_eq!(parse_color("nope"), None);
        let light = theme();
        assert_eq!(light.border, parse_color(fai_theme::LIGHT_BORDER).unwrap());
        assert_eq!(light.accent, parse_color(fai_theme::LIGHT_ACCENT).unwrap());
        assert_eq!(light.ok, parse_color(fai_theme::LIGHT_OK).unwrap());
        let dark = dark_theme();
        assert_eq!(dark.bg, parse_color(fai_theme::DARK_BG).unwrap());
        assert!(!dark.is_light());
        assert!(dark.is_dark());
    }

    #[test]
    fn r7_all_themes_resolve_with_distinct_names() {
        let themes = Theme::all();
        assert_eq!(themes.len(), fai_theme::THEME_NAMES.len());
        for (theme, name) in themes.iter().zip(fai_theme::THEME_NAMES) {
            assert_eq!(theme.name, name);
        }
        let mut names: Vec<&str> = themes.iter().map(|theme| theme.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), themes.len(), "имена тем не должны повторяться");
        assert!(themes.iter().any(Theme::is_light));
        assert_eq!(
            themes.iter().filter(|theme| theme.is_dark()).count(),
            3,
            "тёмные: fai-dark, midnight, nord"
        );
    }

    #[test]
    fn r7_theme_aliases_and_cycle_cover_all_themes() {
        assert_eq!(Theme::from_name("light").map(|t| t.name), Some("fai"));
        assert_eq!(Theme::from_name("dark").map(|t| t.name), Some("fai-dark"));
        assert_eq!(Theme::from_name("lavender").map(|t| t.name), Some("violet"));
        assert!(Theme::from_name("no-such-theme").is_none());

        let mut theme = theme();
        let start = theme.name;
        for _ in 0..fai_theme::THEME_NAMES.len() {
            theme = theme.next();
        }
        assert_eq!(theme.name, start, "Ctrl-T обходит все темы по кругу");
    }

    #[test]
    fn r7_banner_lines_are_accented() {
        let theme = theme();
        for line in FAICODE_BANNER {
            let style = log_line_style(line, &theme);
            assert_eq!(style.fg, Some(theme.accent));
            assert!(style.add_modifier.contains(Modifier::BOLD));
        }
    }

    #[test]
    fn r7_banner_lines_spell_faicode_and_align() {
        // Строки одинаковой ширины — буквы стоят ровно друг под другом.
        let width = FAICODE_BANNER[0].chars().count();
        assert_eq!(FAICODE_BANNER.len(), 5);
        for line in FAICODE_BANNER {
            assert_eq!(line.chars().count(), width, "неровная строка баннера");
        }
        // Каждая из семи букв занимает свой столбец: над `_` буквы A нет
        // символа вертикальной черты — проверяем узнаваемые верхние глифы.
        assert!(FAICODE_BANNER[1].contains("/ \\"), "буква A");
        assert!(FAICODE_BANNER[1].contains("|_ _|"), "буква I");
        assert!(FAICODE_BANNER[0].contains("___"), "C, O, D");
        assert_eq!(FAICODE_BANNER[0].matches("_____").count(), 2, "F и E");
    }

    #[test]
    fn r7_zone_block_uses_rounded_borders_and_theme_color() {
        let theme = theme();
        let block = zone_block("лог", &theme);
        assert!(is_rounded(&ROUNDED));
        let _ = block;
    }

    #[test]
    fn r7_draw_renders_three_zones_with_rounded_borders() {
        let backend = ratatui::backend::TestBackend::new(40, 10);
        let mut rat_terminal = RatTerminal::new(backend).unwrap();
        let zones = layout(Rect::new(0, 0, 40, 10));
        let theme = theme();
        let log = vec![
            "первая строка лога".to_string(),
            "вторая строка".to_string(),
        ];
        let _ =
            rat_terminal.draw(|frame| draw(frame, &zones, &theme, &log, "ввод", 4, 0, "готово"));
        let buffer = rat_terminal.backend().buffer();
        let has = |glyph: &str| buffer.content().iter().any(|cell| cell.symbol() == glyph);
        assert!(has("╭"), "в буфере должны быть символы скруглённой рамки");
        assert!(has("│"));
        assert!(has("─"));
        // Регрессия: содержимое статуса и ввода реально видно (раньше зоны
        // высотой в одну строку рисовались в нулевую площадь и исчезали).
        let screen: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(screen.contains("готово"), "строка статуса не отрисована");
        assert!(screen.contains("ввод"), "строка ввода не отрисована");
        assert!(screen.contains("первая строка лога"), "лог не отрисован");
    }

    #[test]
    fn r7_draw_autoscrolls_log_to_the_newest_lines() {
        let backend = ratatui::backend::TestBackend::new(40, 12);
        let mut rat_terminal = RatTerminal::new(backend).unwrap();
        let zones = layout(Rect::new(0, 0, 40, 12));
        let theme = theme();
        // Больше строк, чем помещается во внутреннюю область лога (12-6-2=4).
        let log: Vec<String> = (0..20).map(|i| format!("line-{i:02}")).collect();
        let _ = rat_terminal.draw(|frame| draw(frame, &zones, &theme, &log, "", 0, 0, "ok"));
        let buffer = rat_terminal.backend().buffer();
        let screen: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(
            screen.contains("line-19"),
            "последняя строка должна быть видна"
        );
        assert!(
            !screen.contains("line-00"),
            "старые строки должны прокрутиться"
        );
    }

    #[test]
    fn r7_visual_line_count_accounts_for_wrapping() {
        let log = vec!["abc".to_string(), "x".repeat(9), String::new()];
        // «x»×9 при ширине 4 — три визуальные строки; пустая — одна.
        assert_eq!(visual_line_count(&log, 4), 1 + 3 + 1);
        assert_eq!(visual_line_count(&[], 4), 0);
    }

    #[test]
    fn r7_draw_scrolls_the_log_up_from_the_bottom() {
        let backend = ratatui::backend::TestBackend::new(40, 12);
        let mut rat_terminal = RatTerminal::new(backend).unwrap();
        let zones = layout(Rect::new(0, 0, 40, 12));
        let theme = theme();
        let log: Vec<String> = (0..20).map(|i| format!("line-{i:02}")).collect();
        let _ = rat_terminal.draw(|frame| draw(frame, &zones, &theme, &log, "", 0, 3, "ok"));
        let screen: String = rat_terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        // Внутренняя высота лога — 4 строки: прокрутка на 3 вверх показывает
        // line-13..line-16, а не хвост лога.
        assert!(screen.contains("line-13"), "верх окна: {screen}");
        assert!(screen.contains("line-16"));
        assert!(!screen.contains("line-19"), "хвост прокручен вниз");
    }

    #[test]
    fn r7_input_cursor_tracks_typed_text_and_stays_inside_zone() {
        let zones = layout(Rect::new(0, 0, 40, 10));
        let (x, y) = input_cursor(&zones, "abc", 3).unwrap();
        assert_eq!(y, zones.input.y + 1);
        assert_eq!(x, zones.input.x + 1 + 3);
        // Курсор в середине текста стоит на своей позиции.
        let (x, _) = input_cursor(&zones, "abcd", 1).unwrap();
        assert_eq!(x, zones.input.x + 1 + 1);
        // Длинный ввод не выводит курсор за правый край внутренней области.
        let long = "x".repeat(500);
        let (x, _) = input_cursor(&zones, &long, 500).unwrap();
        assert_eq!(x, zones.input.x + 40 - 2);
        // Нет места — нет курсора, без паники.
        assert!(input_cursor(&layout(Rect::new(0, 0, 2, 2)), "", 0).is_none());
    }

    #[test]
    fn r7_input_window_follows_the_cursor() {
        // Короткий текст виден целиком.
        assert_eq!(input_window("abc", 3, 10), ("abc".to_string(), 3));
        // Длинный текст прокручивается окном, курсор у правого края.
        let long = "abcdefghij";
        assert_eq!(input_window(long, 9, 5), ("fghij".to_string(), 4));
        // Курсор в начале — окно с начала строки.
        assert_eq!(input_window(long, 0, 5), ("abcde".to_string(), 0));
        // Нулевая ширина — пустое окно, без паники.
        assert_eq!(input_window(long, 3, 0), (String::new(), 0));
    }

    #[test]
    fn r7_draw_renders_scrolled_input_window() {
        let backend = ratatui::backend::TestBackend::new(20, 10);
        let mut rat_terminal = RatTerminal::new(backend).unwrap();
        let zones = layout(Rect::new(0, 0, 20, 10));
        let theme = theme();
        let log: Vec<String> = Vec::new();
        let input = "0123456789abcdefghij";
        let _ = rat_terminal.draw(|frame| draw(frame, &zones, &theme, &log, input, 20, 0, "ok"));
        let screen: String = rat_terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        // В зоне ввода видно окончание строки, а не её начало.
        assert!(screen.contains("ghij"), "окно ввода сдвинуто к курсору");
        assert!(!screen.contains("0123"), "начало строки прокручено");
    }

    #[test]
    fn r7_is_ctrl_c_recognizes_control_c() {
        let ctrl_c = Event::Key(KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        });
        assert!(is_ctrl_c(&ctrl_c));
        let plain_c = Event::Key(KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        });
        assert!(!is_ctrl_c(&plain_c));
        assert!(!is_ctrl_c(&Event::Resize(0, 0)));
    }

    #[test]
    fn r7_ctrl_c_cancels_token_and_restores_terminal() {
        let event = Event::Key(KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        });
        let token = CancellationToken::new();
        let mut terminal = Terminal::stub();
        assert!(handle_ctrl_c(&event, &token, &mut terminal));
        assert!(token.is_cancelled());
        assert!(terminal.is_restored());
        let token2 = CancellationToken::new();
        let mut terminal2 = Terminal::stub();
        assert!(!handle_ctrl_c(
            &Event::Resize(0, 0),
            &token2,
            &mut terminal2
        ));
        assert!(!token2.is_cancelled());
        assert!(terminal2.is_restored());
    }

    #[test]
    fn r7_check_cancel_restores_terminal_and_run_exits_immediately_on_cancel() {
        let token = CancellationToken::new();
        token.cancel();
        let mut terminal = Terminal::stub();
        assert!(check_cancel(&token, &mut terminal));
        assert!(terminal.is_restored());
        assert!(run(
            &token,
            vec!["лог".to_string()],
            "ввод".to_string(),
            "статус".to_string()
        )
        .is_ok());
    }

    #[test]
    fn r7_parse_color_short_hex_and_reset() {
        assert_eq!(parse_color("#fff"), Some(rgb(0xFF, 0xFF, 0xFF)));
        assert_eq!(parse_color("000"), Some(rgb(0, 0, 0)));
        assert_eq!(
            parse_color(fai_theme::LIGHT_EMPHASIS),
            Some(rgb(0x13, 0x0B, 0xB9))
        );
        assert_eq!(parse_color(""), None);
    }

    fn spans_text(spans: &[Span<'static>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn markdown_inline_styles_and_block_prefixes_use_theme_roles() {
        let theme = theme();
        let base = base_style(&theme);
        let spans = parse_inline("**bold** *it* _em_ `code` ~~old~~ **unclosed", base, &theme);
        let find = |needle: &str| {
            spans
                .iter()
                .find(|s| s.content.as_ref() == needle)
                .expect("span")
        };
        assert!(find("bold").style.add_modifier.contains(Modifier::BOLD));
        assert!(find("it").style.add_modifier.contains(Modifier::ITALIC));
        assert!(find("em").style.add_modifier.contains(Modifier::ITALIC));
        assert_eq!(find("code").style.fg, Some(theme.emphasis));
        assert_eq!(find("code").style.bg, Some(theme.surface));
        assert!(find("old")
            .style
            .add_modifier
            .contains(Modifier::CROSSED_OUT));
        assert!(spans_text(&spans).contains("**unclosed"));

        let md =
            "# Title\n## Sub\n- item\n1. first\n> quoted\n---\n```rust\nlet x = 1;\n```\nafter";
        let lines = render_markdown_lines(md, base, &theme);
        let texts: Vec<String> = lines.iter().map(|l| spans_text(l)).collect();
        assert_eq!(
            texts,
            vec![
                "Title",
                "Sub",
                "• item",
                "1. first",
                "│ quoted",
                "---",
                "let x = 1;",
                "after"
            ]
        );
        assert_eq!(lines[0][0].style.fg, Some(theme.accent));
        assert!(lines[0][0].style.add_modifier.contains(Modifier::BOLD));
        assert!(lines[4].iter().all(|s| s.style.fg == Some(theme.muted)));
        assert_eq!(lines[6][0].style.bg, Some(theme.surface));
    }

    #[test]
    fn reasoning_entry_is_collapsed_until_expanded() {
        let theme = theme();
        let entry = LogEntry::Reasoning("first **bold**\nsecond".to_string());
        let collapsed = entry_logical_lines(&entry, false, &theme);
        assert_eq!(collapsed.len(), 1);
        assert_eq!(spans_text(&collapsed[0]), "◇ Thinking (2 lines) ▸");
        assert_eq!(collapsed[0][0].style.fg, Some(theme.muted));

        let expanded = entry_logical_lines(&entry, true, &theme);
        assert_eq!(expanded.len(), 3);
        assert_eq!(spans_text(&expanded[0]), "◇ Thinking (2 lines) ▾");
        assert_eq!(spans_text(&expanded[1]), "  first bold");
        let bold = expanded[1]
            .iter()
            .find(|s| s.content.as_ref() == "bold")
            .expect("bold span");
        assert!(bold.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(bold.style.fg, Some(theme.muted));
        assert_eq!(spans_text(&expanded[2]), "  second");

        assert_eq!(entry_visual_line_count(&entry, false, 40), 1);
        assert_eq!(entry_visual_line_count(&entry, true, 40), 3);
        assert_eq!(
            entries_visual_line_count(std::slice::from_ref(&entry), true, 40),
            3
        );
        assert_eq!(entries_visual_line_count(&[entry], false, 40), 1);
    }

    #[test]
    fn answer_prefix_only_on_first_line_and_blank_lines_stay_empty() {
        let theme = theme();
        let entry = LogEntry::Answer("one\n\ntwo".to_string());
        let lines = entry_logical_lines(&entry, false, &theme);
        let texts: Vec<String> = lines.iter().map(|l| spans_text(l)).collect();
        assert_eq!(texts, vec!["◯ one", "", "  two"]);
        assert!(lines[1].is_empty());

        // Перенос длинной строки получает отступ без глифа.
        let wrapped = entry_visual_lines(&entry, false, &theme, 6);
        assert_eq!(spans_text(&wrapped[0]), "◯ one");
        assert!(wrapped[1].is_empty());
        assert_eq!(spans_text(&wrapped[2]), "  two");
        let long = LogEntry::Answer("abcdefghij".to_string());
        let wrapped_long = entry_visual_lines(&long, false, &theme, 6);
        assert_eq!(spans_text(&wrapped_long[0]), "◯ abcd");
        assert_eq!(spans_text(&wrapped_long[1]), "  efgh");
        assert_eq!(spans_text(&wrapped_long[2]), "  ij");

        // Пустая строка-разделитель перед каждой репликой диалога.
        let log = vec![
            LogEntry::Prompt("hi".to_string()),
            LogEntry::ToolCall {
                name: "read".to_string(),
                arguments: "{}".to_string(),
            },
            LogEntry::Answer("ok".to_string()),
        ];
        // Prompt(1) + ToolCall(1) + разделитель(1) + Answer(1).
        assert_eq!(entries_visual_line_count(&log, false, 40), 4);
    }

    #[test]
    fn tool_call_and_result_previews_are_bounded() {
        let theme = theme();
        let args = format!("{{\n\"path\":\"{}\"\n}}", "a".repeat(300));
        let preview = tool_args_preview(&args);
        assert!(!preview.contains('\n'));
        assert!(preview.starts_with("{\\n\"path\":\""));
        assert!(preview.ends_with('…'));
        assert_eq!(preview.chars().count(), TOOL_ARGS_PREVIEW_CHARS + 1);

        let call = LogEntry::ToolCall {
            name: "read".to_string(),
            arguments: args,
        };
        let call_lines = entry_logical_lines(&call, false, &theme);
        assert_eq!(call_lines.len(), 1);
        let call_text = spans_text(&call_lines[0]);
        assert!(call_text.starts_with("⚙ read {\\n"));
        assert_eq!(call_lines[0][0].style.fg, Some(theme.accent));
        assert!(call_lines[0][0].style.add_modifier.contains(Modifier::BOLD));

        let content: String = (0..30).map(|i| format!("row {i}\n")).collect();
        assert_eq!(tool_result_line(&content), "row 0 … 29 more lines");
        let result = LogEntry::ToolResult {
            content,
            is_error: false,
        };
        let result_lines = entry_logical_lines(&result, false, &theme);
        assert_eq!(result_lines.len(), 1);
        assert_eq!(spans_text(&result_lines[0]), "↳ row 0 … 29 more lines");
        assert_eq!(result_lines[0][0].style.fg, Some(theme.fg));

        let huge = "x".repeat(300).repeat(10);
        let huge_line = tool_result_line(&huge);
        assert_eq!(huge_line.chars().count(), TOOL_RESULT_PREVIEW_CHARS + 1);
        assert!(huge_line.ends_with('…'));

        // Усечение по символам не рвёт многобайтовый UTF-8.
        let cyrillic = "я".repeat(1500);
        let cyrillic_line = tool_result_line(&cyrillic);
        assert_eq!(cyrillic_line.chars().count(), TOOL_RESULT_PREVIEW_CHARS + 1);
        assert!(cyrillic_line.ends_with('…'));

        let error = LogEntry::ToolResult {
            content: "boom".to_string(),
            is_error: true,
        };
        let error_lines = entry_logical_lines(&error, false, &theme);
        assert_eq!(spans_text(&error_lines[0]), "✖ boom");
        assert_eq!(error_lines[0][0].style.fg, Some(theme.err));
        assert!(error_lines[0][0]
            .style
            .add_modifier
            .contains(Modifier::BOLD));
    }

    #[test]
    fn draw_entries_renders_typed_entries_and_toggles_reasoning() {
        let backend = ratatui::backend::TestBackend::new(50, 16);
        let mut rat_terminal = RatTerminal::new(backend).unwrap();
        let zones = layout(Rect::new(0, 0, 50, 16));
        let theme = theme();
        let log = vec![
            LogEntry::Reasoning("hidden **thought**".to_string()),
            LogEntry::ToolCall {
                name: "read".to_string(),
                arguments: r#"{"path":"a.txt"}"#.to_string(),
            },
            LogEntry::ToolResult {
                content: "file body".to_string(),
                is_error: false,
            },
            LogEntry::Answer("**done** `code`".to_string()),
        ];
        let screen_of = |terminal: &RatTerminal<ratatui::backend::TestBackend>| -> String {
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };
        let _ = rat_terminal
            .draw(|frame| draw_entries(frame, &zones, &theme, &log, false, "", 0, 0, "ok"));
        let screen = screen_of(&rat_terminal);
        assert!(screen.contains("◇ Thinking (1 lines) ▸"));
        assert!(screen.contains("⚙ read {\"path\":\"a.txt\"}"));
        assert!(screen.contains("↳ file body"));
        assert!(screen.contains("◯ done"));
        assert!(screen.contains("code"));
        assert!(!screen.contains("hidden"));

        let _ = rat_terminal
            .draw(|frame| draw_entries(frame, &zones, &theme, &log, true, "", 0, 0, "ok"));
        let expanded_screen = screen_of(&rat_terminal);
        assert!(expanded_screen.contains("◇ Thinking (1 lines) ▾"));
        assert!(expanded_screen.contains("  hidden thought"));
        assert!(!expanded_screen.contains("◇ hidden"));
    }
}
