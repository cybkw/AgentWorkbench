use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

use rune::{Color, El, GridRow, Key, KeyEvent, Mods, Span, TextStyle, el, grid};

pub fn terminal_key(id: u64) -> String {
    format!("terminal-{id}")
}

const ROW_HEIGHT: f32 = 19.0;
const VIEW_INSET: f32 = 12.0;
const FONT: TextStyle = TextStyle::new(14.0, 400.0)
    .mono()
    .lh(ROW_HEIGHT)
    .features("'liga' 0, 'clig' 0, 'calt' 0");
const BACKGROUND: Color = Color {
    r: 0.0052,
    g: 0.0075,
    b: 0.0123,
    a: 1.0,
};
const FOREGROUND: Color = Color {
    r: 0.694,
    g: 0.753,
    b: 0.807,
    a: 1.0,
};

pub struct TerminalDisplay {
    parser: vt100::Parser<ShellMetadata>,
    rows: Vec<CachedRow>,
    copy_text: Rc<str>,
    dirty: bool,
}

#[derive(Default)]
struct ShellMetadata {
    cwd: Option<PathBuf>,
    prompt_epoch: u64,
}

impl vt100::Callbacks for ShellMetadata {
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if let [b"9", b"9", parts @ ..] = params {
            let path = parts.join(&b';');
            if let Ok(path) = std::str::from_utf8(&path) {
                let path = PathBuf::from(
                    path.strip_prefix('"')
                        .and_then(|p| p.strip_suffix('"'))
                        .unwrap_or(path),
                );
                if path.is_absolute() {
                    self.cwd = Some(path);
                    self.prompt_epoch = self.prompt_epoch.wrapping_add(1);
                }
            }
        }
    }
}

struct CachedRow {
    cells: Vec<Option<vt100::Cell>>,
    wrapped: bool,
    row: Rc<GridRow>,
}

impl TerminalDisplay {
    pub fn new(cols: u16, rows: u16) -> Self {
        let (rows, cols) = grid_size(cols, rows);
        let mut display = Self {
            parser: vt100::Parser::new_with_callbacks(rows, cols, 2_000, ShellMetadata::default()),
            rows: Vec::new(),
            copy_text: Rc::from(""),
            dirty: true,
        };
        display.refresh();
        display
    }

    pub fn process(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.parser.process(bytes);
            self.dirty = true;
        }
    }

    /// Publish the current visible rows. Hidden terminals can keep parsing output without a grid rebuild.
    pub fn refresh(&mut self) -> bool {
        if !std::mem::take(&mut self.dirty) {
            return false;
        }
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let mut changed = self.rows.len() != usize::from(rows);
        self.rows.truncate(usize::from(rows));
        for row in 0..rows {
            let index = usize::from(row);
            let wrapped = screen.row_wrapped(row);
            if self.rows.get(index).is_some_and(|prior| {
                prior.wrapped == wrapped
                    && prior.cells.len() == usize::from(cols)
                    && prior
                        .cells
                        .iter()
                        .enumerate()
                        .all(|(column, cell)| cell.as_ref() == screen.cell(row, column as u16))
            }) {
                continue;
            }

            let cells: Vec<_> = (0..cols)
                .map(|col| screen.cell(row, col).cloned())
                .collect();
            let rendered = Rc::new(render_row(&cells, wrapped));
            let current = CachedRow {
                cells,
                wrapped,
                row: rendered,
            };
            if index < self.rows.len() {
                self.rows[index] = current;
            } else {
                self.rows.push(current);
            }
            changed = true;
        }
        if changed {
            self.copy_text = self.text().into();
        }
        changed
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (rows, cols) = grid_size(cols, rows);
        if self.parser.screen().size() != (rows, cols) {
            self.parser.set_size(rows, cols);
            self.dirty = true;
            self.refresh();
        }
    }

    /// Positive lines move back in history. Zero returns to live output when typing resumes.
    pub fn scroll(&mut self, lines: i32) {
        let screen = self.parser.screen_mut();
        let current = screen.scrollback();
        let target = if lines == 0 {
            0
        } else {
            current.saturating_add_signed(lines as isize)
        };
        screen.set_scrollback(target);
        if screen.scrollback() != current {
            self.dirty = true;
            self.refresh();
        }
    }

    pub fn text(&self) -> String {
        self.parser.screen().contents()
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.parser.callbacks().cwd.as_deref()
    }

    pub fn prompt_epoch(&self) -> u64 {
        self.parser.callbacks().prompt_epoch
    }

    pub fn live_screen(&mut self) -> String {
        let screen = self.parser.screen_mut();
        let offset = screen.scrollback();
        if offset != 0 {
            screen.set_scrollback(0);
        }
        let (rows, cols) = screen.size();
        let tail = usize::from(rows.get()).saturating_sub(28);
        let mut text = String::new();
        for line in screen
            .rows(0, cols.get())
            .take(tail.min(4))
            .chain(screen.rows(0, cols.get()).skip(tail))
        {
            text.push_str(&line);
            text.push('\n');
        }
        if offset != 0 {
            screen.set_scrollback(offset);
        }
        text
    }
}

fn grid_size(cols: u16, rows: u16) -> (NonZeroU16, NonZeroU16) {
    (
        NonZeroU16::new(rows.max(1)).unwrap(),
        NonZeroU16::new(cols.max(2)).unwrap(),
    )
}

#[derive(Clone, Copy, PartialEq)]
struct Ink {
    fg: Color,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl Ink {
    fn span(self, start: usize, end: usize) -> Span {
        let mut span = Span::new(start, end).color(self.fg);
        if self.bold {
            span = span.weight(700.0);
        }
        if self.italic {
            span = span.italic();
        }
        if self.underline {
            span = span.underline(self.fg);
        }
        span
    }
}

fn render_row(cells: &[Option<vt100::Cell>], wrapped: bool) -> GridRow {
    let default_ink = Ink {
        fg: FOREGROUND,
        bold: false,
        italic: false,
        underline: false,
    };
    let mut line = String::with_capacity(cells.len());
    let mut spans = Vec::new();
    let mut fills = Vec::new();
    let mut pinned = Vec::new();
    let mut text_run = (0, default_ink);
    let mut fill_run = (0, BACKGROUND);

    for (index, cell) in cells.iter().enumerate() {
        let col = index as u16;
        let (ink, bg, contents, wide) = if let Some(cell) = cell {
            // The parser gives a continuation cell default attributes. Paint both columns with
            // the leading cell's background and decoration.
            let styled = if cell.is_wide_continuation() && index > 0 {
                cells[index - 1]
                    .as_ref()
                    .filter(|lead| lead.is_wide())
                    .unwrap_or(cell)
            } else {
                cell
            };
            let mut fg = terminal_color(styled.fgcolor(), FOREGROUND);
            let mut bg = terminal_color(styled.bgcolor(), BACKGROUND);
            if styled.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if styled.dim() {
                fg = fg.mix(bg, 0.45);
            }
            (
                Ink {
                    fg,
                    bold: styled.bold(),
                    italic: styled.italic(),
                    underline: styled.underline(),
                },
                bg,
                cell.contents(),
                cell.is_wide(),
            )
        } else {
            (default_ink, BACKGROUND, "", false)
        };

        if text_run.1 != ink {
            if text_run.0 < line.len() {
                spans.push(text_run.1.span(text_run.0, line.len()));
            }
            text_run = (line.len(), ink);
        }
        if fill_run.1 != bg {
            if fill_run.1 != BACKGROUND {
                fills.push((fill_run.0, col, fill_run.1));
            }
            fill_run = (col, bg);
        }

        if contents.len() == 1 && contents.as_bytes()[0].is_ascii() && !wide {
            line.push_str(contents);
        } else {
            if !contents.is_empty() {
                pinned.push((col, if wide { 2 } else { 1 }, contents, ink));
            }
            line.push(' ');
        }
    }
    if text_run.0 < line.len() {
        spans.push(text_run.1.span(text_run.0, line.len()));
    }
    if fill_run.1 != BACKGROUND {
        fills.push((fill_run.0, cells.len() as u16, fill_run.1));
    }

    let mut row = GridRow::new(line, spans, FONT).wraps(wrapped);
    for (col, width, contents, ink) in pinned {
        let style = TextStyle {
            weight: if ink.bold { 700.0 } else { FONT.weight },
            italic: ink.italic,
            ..FONT
        };
        row = row.cell(col, width, contents, style, ink.fg);
    }
    for (start, end, color) in fills {
        row = row.fill(start, end, color);
    }
    row
}

fn terminal_color(color: vt100::Color, fallback: Color) -> Color {
    fn rgb(r: u8, g: u8, b: u8) -> Color {
        let linear = |c: u8| rune::color::srgb_decode(f32::from(c) / 255.0);
        Color {
            r: linear(r),
            g: linear(g),
            b: linear(b),
            a: 1.0,
        }
    }

    static PALETTE: OnceLock<[Color; 256]> = OnceLock::new();
    match color {
        vt100::Color::Default => fallback,
        vt100::Color::Rgb(r, g, b) => rgb(r, g, b),
        vt100::Color::Idx(index) => PALETTE.get_or_init(|| {
            let base = [
                (36, 43, 53),
                (232, 95, 108),
                (134, 200, 139),
                (230, 193, 115),
                (116, 169, 250),
                (200, 141, 226),
                (112, 199, 208),
                (210, 218, 229),
                (119, 133, 151),
                (255, 129, 139),
                (171, 233, 166),
                (254, 224, 154),
                (155, 194, 255),
                (230, 173, 250),
                (147, 226, 230),
                (248, 250, 252),
            ];
            let levels = [0, 95, 135, 175, 215, 255];
            std::array::from_fn(|i| {
                let (r, g, b) = match i {
                    0..16 => base[i],
                    16..232 => (
                        levels[(i - 16) / 36],
                        levels[(i - 16) / 6 % 6],
                        levels[(i - 16) % 6],
                    ),
                    _ => {
                        let value = 8 + (i as u8 - 232) * 10;
                        (value, value, value)
                    }
                };
                rgb(r, g, b)
            })
        })[usize::from(index)],
    }
}

pub fn terminal_view<S: 'static>(
    display: &TerminalDisplay,
    id: u64,
    input: impl Fn(&mut S, Vec<u8>) + Copy + 'static,
    resize: impl Fn(&mut S, u16, u16) + Copy + 'static,
    scroll: impl Fn(&mut S, i32) + Copy + 'static,
) -> El {
    let screen = display.parser.screen();
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let (cursor_row, cursor_col) = screen.cursor_position();
    let cursor_col = cursor_col.min(cols - 1);
    let cursor_row = cursor_row.min(rows - 1);
    let history = screen.scrollback() != 0;
    let caret_visible = !history && !screen.hide_cursor();
    let cell_width = (rune::text::advance("MMMM", FONT) / 4.0).max(1.0);
    let app_cursor = screen.application_cursor();
    let bracketed_paste = screen.bracketed_paste();
    let copy_text = Rc::clone(&display.copy_text);
    let projected = display.rows.iter().map(|row| Rc::clone(&row.row)).collect();
    let mut terminal = grid(cols, cell_width, ROW_HEIGHT, projected)
        .key(terminal_key(id))
        .label("终端")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .focusable(true)
        .no_focus_ring()
        .on_layout(move |s: &mut S, [_, _, w, h]| {
            let next_cols = (w / cell_width).floor().clamp(2.0, 320.0) as u16;
            let next_rows = (h / ROW_HEIGHT).floor().clamp(1.0, 160.0) as u16;
            resize(s, next_cols, next_rows);
        })
        .on_wheel(move |s: &mut S, event, tx| {
            if event.dy == 0.0 {
                return false;
            }
            let lines = (event.dy.abs() / ROW_HEIGHT).ceil().clamp(1.0, 20.0) as i32;
            scroll(s, if event.dy > 0.0 { lines } else { -lines });
            tx.focus(terminal_key(id), false);
            true
        })
        .on_key(move |s: &mut S, event, tx| {
            let ctrl = event.mods.ctrl || event.mods.cmd;
            let shift = event.mods.shift;
            if ctrl && shift && !event.mods.alt && event.is_command('c') {
                tx.copy(copy_text.as_ref());
                return true;
            }
            if (ctrl && !event.mods.alt && event.is_command('v'))
                || (shift && !ctrl && !event.mods.alt && event.key == Key::Insert)
            {
                tx.read_clipboard(move |s: &mut S, content, tx| {
                    if !content.text().is_empty() && tx.focused() == Some(terminal_key(id).as_str())
                    {
                        let bytes = paste_bytes(content.text(), bracketed_paste);
                        if !bytes.is_empty() {
                            scroll(s, 0);
                            input(s, bytes);
                        }
                    }
                });
                return true;
            }
            if shift && !ctrl && !event.mods.alt && matches!(event.key, Key::PageUp | Key::PageDown)
            {
                let lines = i32::from(rows.saturating_sub(1).max(1));
                scroll(
                    s,
                    if event.key == Key::PageUp {
                        lines
                    } else {
                        -lines
                    },
                );
                return true;
            }
            let Some(bytes) = key_bytes(event, app_cursor) else {
                return false;
            };
            if history {
                scroll(s, 0);
            }
            input(s, bytes);
            true
        });

    if caret_visible {
        terminal = terminal.grid_caret(cursor_col, cursor_row);
    }
    if !history {
        let caret = el()
            .key("terminal-caret")
            .absolute(
                f32::from(cursor_col) * cell_width,
                f32::from(cursor_row) * ROW_HEIGHT,
            )
            .size(2.0, ROW_HEIGHT)
            .ime_cursor();
        terminal = terminal.child(if caret_visible {
            caret.fill(FOREGROUND.alpha(0.8))
        } else {
            caret
        });
    }
    rune::col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(VIEW_INSET)
        .fill(BACKGROUND)
        .child(terminal)
}

fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let text: String = text
        .chars()
        .filter_map(|ch| match ch {
            '\r' | '\n' => Some('\r'),
            '\t' => Some(ch),
            _ if ch.is_control() => None,
            _ => Some(ch),
        })
        .collect();
    if bracketed && !text.is_empty() {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

fn key_bytes(event: &KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let mods = event.mods;
    if mods.logo {
        return None;
    }
    let ctrl = mods.ctrl || mods.cmd;
    let single = |byte| {
        Some(if mods.alt {
            vec![b'\x1b', byte]
        } else {
            vec![byte]
        })
    };
    match &event.key {
        Key::Command(ch) => single(control_byte(*ch)?),
        Key::Text(text) if ctrl && !mods.alt => {
            let mut chars = text.chars();
            let first = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            single(control_byte(first)?)
        }
        Key::Text(text) if !text.is_empty() => {
            let mut bytes = Vec::with_capacity(text.len() + 1);
            if mods.alt && !ctrl {
                bytes.push(b'\x1b');
            }
            bytes.extend_from_slice(text.as_bytes());
            Some(bytes)
        }
        Key::Enter => single(b'\r'),
        Key::Backspace => single(if ctrl { 0x08 } else { 0x7f }),
        Key::Escape => single(0x1b),
        Key::Tab if mods.shift => Some(b"\x1b[Z".to_vec()),
        Key::Tab => single(b'\t'),
        Key::Up => Some(cursor_sequence('A', mods, app_cursor)),
        Key::Down => Some(cursor_sequence('B', mods, app_cursor)),
        Key::Right => Some(cursor_sequence('C', mods, app_cursor)),
        Key::Left => Some(cursor_sequence('D', mods, app_cursor)),
        Key::Home => Some(cursor_sequence('H', mods, app_cursor)),
        Key::End => Some(cursor_sequence('F', mods, app_cursor)),
        Key::Insert => Some(tilde_sequence(2, mods)),
        Key::Delete => Some(tilde_sequence(3, mods)),
        Key::PageUp => Some(tilde_sequence(5, mods)),
        Key::PageDown => Some(tilde_sequence(6, mods)),
        Key::Function(n @ 1..=4) => Some(cursor_sequence(char::from(b'P' + *n - 1), mods, true)),
        Key::Function(n @ 5..=12) => Some(tilde_sequence(
            [15, 17, 18, 19, 20, 21, 23, 24][usize::from(*n - 5)],
            mods,
        )),
        _ => None,
    }
}

fn control_byte(ch: char) -> Option<u8> {
    match ch.to_ascii_lowercase() {
        'a'..='z' => Some(ch.to_ascii_lowercase() as u8 - b'a' + 1),
        ' ' | '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

fn modifier_parameter(mods: Mods) -> u8 {
    1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl || mods.cmd)
}

fn cursor_sequence(key: char, mods: Mods, application: bool) -> Vec<u8> {
    let parameter = modifier_parameter(mods);
    if parameter == 1 {
        vec![0x1b, if application { b'O' } else { b'[' }, key as u8]
    } else {
        format!("\x1b[1;{parameter}{key}").into_bytes()
    }
}

fn tilde_sequence(code: u8, mods: Mods) -> Vec<u8> {
    let parameter = modifier_parameter(mods);
    if parameter == 1 {
        format!("\x1b[{code}~").into_bytes()
    } else {
        format!("\x1b[{code};{parameter}~").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_retains_wide_cells_attributes_and_unchanged_rows() {
        let mut terminal = TerminalDisplay::new(12, 3);
        let third = Rc::clone(&terminal.rows[2].row);
        let text = "A\x1b[1;31;44m你\x1b[0mZ".as_bytes();
        terminal.process(&text[..12]);
        terminal.process(&text[12..]);
        assert!(terminal.refresh());
        let row = &terminal.rows[0].cells;
        let wide = row[1].as_ref().unwrap();
        assert_eq!(wide.contents(), "你");
        assert!(wide.is_wide() && wide.bold());
        assert_eq!(wide.fgcolor(), vt100::Color::Idx(1));
        assert_eq!(wide.bgcolor(), vt100::Color::Idx(4));
        assert!(row[2].as_ref().unwrap().is_wide_continuation());
        assert_eq!(row[3].as_ref().unwrap().contents(), "Z");
        assert_eq!(terminal.text(), "A你Z");
        assert!(Rc::ptr_eq(&terminal.rows[2].row, &third));
        terminal.process(b"\x1b[2;1H");
        assert!(!terminal.refresh());
    }

    #[test]
    fn scrollback_and_resize_project_the_visible_cells() {
        let mut display = TerminalDisplay::new(12, 2);
        display.process(b"first\r\nsecond\r\nthird");
        display.refresh();
        assert_eq!(display.text(), "second\nthird");
        display.scroll(1);
        assert_eq!(display.text(), "first\nsecond");
        assert_eq!(&*display.copy_text, "first\nsecond");
        display.scroll(0);
        assert_eq!(display.text(), "second\nthird");
        display.resize(14, 4);
        assert_eq!(display.parser.screen().size(), grid_size(14, 4));
        assert_eq!(display.rows.len(), 4);
    }

    #[test]
    fn overwrites_wide_glyph_truncated_by_resize() {
        let mut display = TerminalDisplay::new(5, 2);
        display.process("abc界".as_bytes());
        display.resize(4, 2);
        display.process(b"\x1b[1;4HX");
        assert_eq!(display.text(), "abcX");
    }

    #[test]
    fn shell_cwd_and_live_detection_ignore_scrollback_position() {
        let mut display = TerminalDisplay::new(20, 2);
        display.process("\x1b]9;9;C:\\中文;目录\x1b\\old\r\nlatest\r\nworking".as_bytes());
        display.scroll(1);
        assert_eq!(display.cwd(), Some(Path::new("C:\\中文;目录")));
        assert_eq!(display.text(), "old\nlatest");
        assert_eq!(display.live_screen(), "latest\nworking\n");
        assert_eq!(display.text(), "old\nlatest");
    }

    #[test]
    fn key_translation_preserves_control_altgr_and_cursor_modes() {
        let control = Mods {
            ctrl: true,
            cmd: true,
            ..Mods::default()
        };
        let interrupted = KeyEvent {
            key: Key::Command('c'),
            mods: control,
        };
        assert_eq!(key_bytes(&interrupted, false).unwrap(), b"\x03");
        assert_eq!(key_bytes(&Key::Up.into(), true).unwrap(), b"\x1bOA");
        assert_eq!(
            key_bytes(&Key::Function(1).into(), false).unwrap(),
            b"\x1bOP"
        );
        let modified = KeyEvent {
            key: Key::Left,
            mods: control,
        };
        assert_eq!(key_bytes(&modified, true).unwrap(), b"\x1b[1;5D");
        let altgr = KeyEvent {
            key: Key::Text("@".to_string()),
            mods: Mods {
                alt: true,
                ..control
            },
        };
        assert_eq!(key_bytes(&altgr, false).unwrap(), b"@");
        assert_eq!(
            key_bytes(&Key::Text("中文".to_string()).into(), false).unwrap(),
            "中文".as_bytes()
        );
    }

    #[test]
    fn paste_normalizes_newlines_and_filters_terminal_commands() {
        assert_eq!(
            paste_bytes("echo 你好\r\nsecond\n\x1b[201~", true),
            "\x1b[200~echo 你好\rsecond\r[201~\x1b[201~".as_bytes()
        );
        assert_eq!(paste_bytes("\r\n\t", false), b"\r\t");
    }
}
