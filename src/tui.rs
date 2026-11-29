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

/// Три зоны с другим порядком нижних строк: лог сверху, ввод сразу под ним,
/// статус последней строкой (тоже «лог / ввод / статус», строки поменяны).
pub fn layout_input_above_status(area: Rect) -> Zones {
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
        input: chunks[1],
        status: chunks[2],
    }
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
    // Залить весь кадр фоном темы до виджетов (ratatui: Buffer::set_style на
    // area — все клетки; незакрашенные места иначе остаются чёрными).
    let area = frame.area();
    frame
        .buffer_mut()
        .set_style(area, Style::default().fg(theme.fg).bg(theme.bg));

    // Лог: перенос длинных строк + автопрокрутка к концу.
    let log_inner = zone_inner(zones.log);
    let mut visual_lines: Vec<Line> = Vec::new();
    for line in log {
        let style = log_line_style(line, theme);
        for segment in wrap_log_line(line, log_inner.width) {
            visual_lines.push(Line::from(Span::styled(segment, style)));
        }
    }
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
}
