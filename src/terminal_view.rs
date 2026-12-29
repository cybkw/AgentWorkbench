use std::collections::{BTreeMap, HashSet, VecDeque};
use std::num::NonZeroU16;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::time::Duration;

use awok::prompt_trail::Submission;
use rune::{
    Color, Cursor, Drag, El, GridRow, GrowthSpec, Key, KeyEvent, Mods, Phase, PopupItem, PopupMenu,
    ScrollSpec, Span, TextStyle, Tx, WheelEvent, col, el, grid, row, text,
};

use crate::terminal_links::{self, LinkTarget, TerminalLink};

mod antigravity;

pub fn terminal_key(id: u64) -> String {
    format!("terminal-{id}")
}

const ROW_HEIGHT: f32 = 19.0;
const VIEW_INSET: f32 = 12.0;
const SCROLLBAR_WIDTH: f32 = 12.0;
const SCROLLBAR_THUMB_MIN: f32 = 28.0;
const SCROLLBAR_THUMB_MAX: f32 = 72.0;
const SCROLL_BADGE_WIDTH: f32 = 52.0;
const SCROLL_BADGE_HEIGHT: f32 = 24.0;
const SCROLL_BADGE_GAP: f32 = 6.0;
const COMMAND_LIST_WIDTH: f32 = 216.0;
const COMMAND_CARD_HEIGHT: f32 = 76.0;
const COMMAND_CARD_GAP: f32 = 6.0;
const COMMAND_CARD_SLOT_HEIGHT: f32 = COMMAND_CARD_HEIGHT + COMMAND_CARD_GAP;
const BOTTOM_TRAIL_HEIGHT: f32 = 54.0;
const BOTTOM_TRAIL_CARD_WIDTH: f32 = 268.0;
const PROMPT_PREVIEW_CHARS: usize = 88;
const WATCH_SNIPPET_LINES: usize = 3;
const WATCH_SNIPPET_LINE_CHARS: usize = 72;
const COMMAND_LIMIT: usize = 2_000;
const COMMAND_CONTEXT_LIMIT: usize = 8 * 1024 * 1024;
const COMMAND_FRAME_LIMIT: usize = 128;
const FONT: TextStyle = TextStyle::new(14.0, 400.0)
    .mono()
    .lh(ROW_HEIGHT)
    .features("'liga' 0, 'clig' 0, 'calt' 0");
// Obsidian Craft V2 deep canvas & soft high-contrast foreground, in linear sRGB.
const BACKGROUND: Color = Color {
    r: 0.002125,
    g: 0.002428,
    b: 0.003035,
    a: 1.0,
};
const FOREGROUND: Color = Color {
    r: 0.686685,
    g: 0.730461,
    b: 0.814847,
    a: 1.0,
};
const SURFACE_MUTED: Color = Color {
    r: 0.005605,
    g: 0.006512,
    b: 0.008568,
    a: 1.0,
};
const HAIRLINE: Color = Color {
    r: 0.016807,
    g: 0.019382,
    b: 0.026241,
    a: 1.0,
};
const ACCENT: Color = Color {
    r: 0.104616,
    g: 0.527115,
    b: 0.514918,
    a: 1.0,
};
const MUTED: Color = Color {
    r: 0.258183,
    g: 0.287441,
    b: 0.346704,
    a: 1.0,
};
const SELECTION: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 0.22,
};

fn hex_color(hex: u32, alpha: f32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((hex >> shift) & 0xff) as f32 / 255.0);
    Color {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: alpha,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrailLayout {
    Side,
    Bottom,
}

const SELECTION_AUTOSCROLL_MIN_LPS: f32 = 8.0;
const SELECTION_AUTOSCROLL_MAX_LPS: f32 = 90.0;
const SELECTION_AUTOSCROLL_ACCEL: f32 = 0.55;
const SELECTION_AUTOSCROLL_INTERVAL_MS: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    // Endpoints are cell boundaries in (absolute_line, column) order.
    anchor: (usize, u16),
    end: (usize, u16),
}

impl Selection {
    fn bounds(self) -> ((usize, u16), (usize, u16)) {
        (self.anchor.min(self.end), self.anchor.max(self.end))
    }

    fn columns_in(self, line: usize, cols: u16) -> Option<Range<u16>> {
        let ((first, start), (last, end)) = self.bounds();
        if !(first..=last).contains(&line) {
            return None;
        }
        let start = if line == first { start } else { 0 };
        let end = if line == last { end } else { cols };
        (start < end).then_some(start..end)
    }
}

#[derive(Clone, Copy, Debug)]
struct SelectionDrag {
    x: f32,
    y: f32,
    height: f32,
    cell_width: f32,
    last_tick: Option<f64>,
    last_direction: i32,
    accumulator: f32,
}

#[derive(Clone, Copy)]
struct ScrollThumb {
    top: f32,
    height: f32,
    travel: f32,
}

impl ScrollThumb {
    fn new(track_height: f32, visible_rows: usize, history: usize, offset: usize) -> Self {
        let track_height = track_height.max(0.0);
        let total = (visible_rows + history).max(1) as f32;
        let ratio = (visible_rows as f32 / total).clamp(0.0, 1.0);
        let max_height = (track_height * 0.45)
            .clamp(SCROLLBAR_THUMB_MIN, SCROLLBAR_THUMB_MAX)
            .min(track_height);
        let height = (track_height * ratio).clamp(SCROLLBAR_THUMB_MIN.min(max_height), max_height);
        let travel = (track_height - height).max(0.0);
        let progress = if history == 0 {
            1.0
        } else {
            (history - offset.min(history)) as f32 / history as f32
        };
        Self {
            top: travel * progress,
            height,
            travel,
        }
    }

    fn offset(&self, thumb_top: f32, history: usize) -> usize {
        if self.travel <= 0.0 || history == 0 {
            return 0;
        }
        let progress = (thumb_top / self.travel).clamp(0.0, 1.0);
        ((1.0 - progress) * history as f32).round() as usize
    }

    fn badge_top(&self, track_height: f32) -> f32 {
        let max_top = (track_height - SCROLL_BADGE_HEIGHT).max(0.0);
        (self.top + (self.height - SCROLL_BADGE_HEIGHT) * 0.5).clamp(0.0, max_top)
    }
}

#[derive(Clone, Copy, Default)]
struct AltScroll {
    offset: f32,
    extent: f32,
    pending_history_load: bool,
}

impl AltScroll {
    const MIN_EXTENT: f32 = 24.0;
    const MAX_EXTENT: f32 = 2_000.0;
    const LOAD_HEADROOM: f32 = 12.0;

    fn reset(&mut self) {
        self.offset = 0.0;
        self.extent = 0.0;
        self.pending_history_load = false;
    }

    fn effective_extent(self) -> f32 {
        self.extent.max(Self::MIN_EXTENT)
    }

    fn record_wheel(&mut self, lines: i32) {
        self.offset = (self.offset + lines as f32).clamp(0.0, Self::MAX_EXTENT);
        if lines > 0 {
            self.pending_history_load = true;
            if self.offset > self.extent {
                self.extent = self.offset;
            }
        } else if lines < 0 {
            self.pending_history_load = false;
        }
    }

    fn note_history_loaded(&mut self) {
        if !self.pending_history_load || self.offset <= 0.0 {
            return;
        }
        self.pending_history_load = false;
        let current_extent = self.effective_extent();
        if self.offset >= current_extent * 0.72
            || self.offset + Self::LOAD_HEADROOM > current_extent
        {
            let expanded = (self.offset * 1.35)
                .max(self.offset + Self::LOAD_HEADROOM)
                .min(Self::MAX_EXTENT);
            self.extent = self.extent.max(expanded);
        }
    }

    fn jump_to_bottom(&mut self) {
        self.offset = 0.0;
        self.pending_history_load = false;
    }
}

pub struct TerminalDisplay {
    parser: vt100::Parser<ShellMetadata>,
    rows: Vec<CachedRow>,
    links: Vec<TerminalLink>,
    link_viewport: Option<LinkViewport>,
    pressed_link: Option<LinkTarget>,
    last_clicked_link: Option<LinkTarget>,
    selection: Option<Selection>,
    selection_drag: Option<SelectionDrag>,
    last_live_top: usize,
    dirty: bool,
    turns: TurnIndex,
    context: Option<CommandContext>,
    alt_scroll: AltScroll,
    watch_preview: Rc<str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LinkViewport {
    oldest: usize,
    top: usize,
    scrollback: usize,
    alternate: bool,
    command_context: bool,
}

#[derive(Default)]
struct ShellMetadata {
    cwd: Option<PathBuf>,
    prompt_epoch: u64,
    discarded_rows: usize,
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

    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate_screen: bool) {
        if !alternate_screen {
            self.discarded_rows += 1;
        }
    }
}

#[derive(Default)]
struct TurnIndex {
    lines: BTreeMap<usize, InlineTurn>,
    indexed_history_end: usize,
    codex: bool,
    selected: Option<usize>,
    commands: Rc<VecDeque<Command>>,
    next_number: usize,
    inline_reflow: BTreeMap<usize, Rc<str>>,
    inline_submitted: bool,
    alternate_initialized: bool,
    alternate_draft: Option<String>,
    frames: VecDeque<Rc<CommandFrame>>,
    frame_bytes: usize,
    selected_command: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InlineTurn {
    number: usize,
    preview: String,
}

#[derive(Clone)]
struct Command {
    number: usize,
    preview: Rc<str>,
    recorded_at: Rc<str>,
    context: Option<(Weak<CommandFrame>, u16)>,
    antigravity: Option<Rc<antigravity::Prompt>>,
}

struct CommandFrame {
    size: (NonZeroU16, NonZeroU16),
    contents: String,
}

impl CommandFrame {
    fn capture(screen: &vt100::Screen) -> Self {
        Self {
            size: screen.size(),
            contents: screen.contents_formatted(),
        }
    }
}

struct CommandContext {
    frame: Rc<CommandFrame>,
    parser: vt100::Parser,
    prompt_row: usize,
    summary_only: bool,
}

impl CommandContext {
    fn new(
        frame: Rc<CommandFrame>,
        prompt_row: u16,
        summary_only: bool,
        size: (NonZeroU16, NonZeroU16),
    ) -> Self {
        let mut context = Self {
            parser: Self::viewport(&frame, size, summary_only),
            frame,
            prompt_row: usize::from(prompt_row),
            summary_only,
        };
        let top = context.prompt_row.saturating_sub(2);
        context.set_top(top);
        context
    }

    fn viewport(
        frame: &CommandFrame,
        (rows, cols): (NonZeroU16, NonZeroU16),
        summary_only: bool,
    ) -> vt100::Parser {
        if summary_only {
            let mut parser = vt100::Parser::new(rows, cols, 0);
            parser.process(frame.contents.as_bytes());
            return parser;
        }
        let (source_rows, source_cols) = frame.size;
        let mut parser =
            vt100::Parser::new(source_rows, source_cols, usize::from(source_rows.get()));
        parser.process(frame.contents.as_bytes());
        // Put the captured viewport in a local scrollback buffer, leaving the live application alone.
        parser.process(format!("\x1b[{}S\x1b[H", source_rows).as_bytes());
        parser.set_size(rows, cols);
        parser
    }

    fn top(&self) -> usize {
        let screen = self.parser.screen();
        screen.scrollback_len() - screen.scrollback()
    }

    fn set_top(&mut self, top: usize) {
        let screen = self.parser.screen_mut();
        screen.set_scrollback(screen.scrollback_len().saturating_sub(top));
    }

    fn resize(&mut self, size: (NonZeroU16, NonZeroU16)) {
        let top = self.top();
        self.parser = Self::viewport(&self.frame, size, self.summary_only);
        self.set_top(top);
    }
}

impl TurnIndex {
    fn record(&mut self, preview: &str, context: Option<(Weak<CommandFrame>, u16)>) -> usize {
        self.next_number += 1;
        let commands = Rc::make_mut(&mut self.commands);
        if commands.len() == COMMAND_LIMIT {
            commands.pop_front();
        }
        commands.push_back(Command {
            number: self.next_number,
            preview: Rc::from(preview),
            recorded_at: current_clock_hm(),
            context,
            antigravity: None,
        });
        self.next_number
    }

    fn command(&self, number: usize) -> Option<&Command> {
        let index = number.checked_sub(self.commands.front()?.number)?;
        self.commands.get(index)
    }

    fn antigravity_line(
        &self,
        transcript: &antigravity::Transcript,
        command: &Command,
    ) -> Option<usize> {
        let prompt = command.antigravity.as_deref()?;
        let matching = self.commands.iter().filter(|other| {
            other
                .antigravity
                .as_deref()
                .is_some_and(|other| prompt.same_text(other))
        });
        let ordinal = matching
            .clone()
            .take_while(|other| other.number < command.number)
            .count();
        transcript.find(prompt, ordinal, matching.count())
    }

    fn capture_antigravity_frames(&mut self, screen: &mut vt100::Screen) {
        let now = std::time::Instant::now();
        if !screen.alternate_screen()
            || screen.hide_cursor()
            || !self.commands.iter().rev().take(8).any(|command| {
                command.context.is_none()
                    && command
                        .antigravity
                        .as_deref()
                        .is_some_and(|prompt| prompt.capture_until >= now)
            })
        {
            return;
        }
        let transcript = antigravity::Transcript::read(screen, 0);
        let matches: Vec<_> = self
            .commands
            .iter()
            .enumerate()
            .rev()
            .take(8)
            .filter_map(|(index, command)| {
                let prompt = command.antigravity.as_deref()?;
                if command.context.is_some() || prompt.capture_until < now {
                    return None;
                }
                self.antigravity_line(&transcript, command)
                    .map(|row| (index, row as u16))
            })
            .collect();
        if !matches.is_empty() {
            let frame = self.capture(screen);
            let commands = Rc::make_mut(&mut self.commands);
            for (index, row) in matches {
                commands[index].context = Some((frame.clone(), row));
            }
        }
    }

    fn begin_inline_reflow(&mut self) {
        for turn in self.lines.values() {
            if let Some(command) = self.command(turn.number) {
                self.inline_reflow
                    .insert(turn.number, command.preview.clone());
            }
        }
    }

    fn capture(&mut self, screen: &vt100::Screen) -> Weak<CommandFrame> {
        let frame = Rc::new(CommandFrame::capture(screen));
        let anchor = Rc::downgrade(&frame);
        self.frame_bytes += frame.contents.len();
        self.frames.push_back(frame);
        while self.frame_bytes > COMMAND_CONTEXT_LIMIT || self.frames.len() > COMMAND_FRAME_LIMIT {
            self.frame_bytes -= self.frames.pop_front().unwrap().contents.len();
        }
        anchor
    }

    fn update_alternate(&mut self, screen: &vt100::Screen) {
        if screen.hide_cursor() || (self.alternate_initialized && self.alternate_draft.is_none()) {
            return;
        }
        let mut observed = (0..screen.size().0.get())
            .filter_map(|row| codex_turn_text(screen, row).map(|text| (row, text)));
        if let Some(draft) = self.alternate_draft.as_deref() {
            // Scrolling or redrawing can expose older prompts. Only the latest transcript
            // prompt can confirm this submission, once the composer has released the draft.
            if let Some((row, text)) = observed.next_back()
                && text == draft
                && codex_composer_text(screen).as_deref() != Some(draft)
            {
                let frame = self.capture(screen);
                self.record(&prompt_preview(&text), Some((frame, row)));
                self.alternate_initialized = true;
                self.alternate_draft = None;
            }
            return;
        }
        if let Some((row, text)) = observed.next() {
            let frame = self.capture(screen);
            for (row, text) in std::iter::once((row, text)).chain(observed) {
                self.record(&prompt_preview(&text), Some((frame.clone(), row)));
            }
            self.alternate_initialized = true;
        }
    }

    fn remove(&mut self, line: usize) {
        self.lines.remove(&line);
        if self.selected == Some(line) {
            self.selected = None;
        }
    }

    fn update(&mut self, screen: &mut vt100::Screen, oldest: usize, codex: bool, resized: bool) {
        if screen.alternate_screen() {
            if codex && !resized {
                self.update_alternate(screen);
            }
            if !resized {
                self.capture_antigravity_frames(screen);
            }
            return;
        }
        self.alternate_initialized = false;
        self.alternate_draft = None;
        if !codex {
            self.inline_reflow.clear();
            self.inline_submitted = false;
        }
        let live_top = oldest + screen.scrollback_len();
        let rows = usize::from(screen.size().0.get());
        let selected_turn = self
            .selected
            .and_then(|line| self.lines.get(&line).map(|turn| turn.number));
        if live_top < self.indexed_history_end && !resized {
            // A terminal reset can replace the entire screen without emitting discard callbacks.
            self.lines.clear();
            self.selected = None;
        }
        let start = if (codex && !self.codex) || (resized && !self.lines.is_empty()) {
            oldest
        } else {
            self.indexed_history_end.clamp(oldest, live_top)
        };
        self.codex = codex;
        self.indexed_history_end = live_top;
        while self
            .lines
            .first_key_value()
            .is_some_and(|(&line, _)| line < oldest)
        {
            self.lines.pop_first();
        }
        while self
            .lines
            .last_key_value()
            .is_some_and(|(&line, _)| line >= live_top + rows)
        {
            self.lines.pop_last();
        }
        if !codex && self.lines.is_empty() {
            if self
                .selected_command
                .and_then(|number| self.command(number))
                .is_none_or(|command| command.antigravity.is_none())
            {
                self.selected = None;
            }
            return;
        }

        let offset = screen.scrollback();
        let mut observed = Vec::new();
        let mut line = start;
        while line < live_top {
            screen.set_scrollback(live_top - line);
            let count = rows.min(live_top - line);
            Self::scan(screen, line, count, &mut observed);
            line += count;
        }
        screen.set_scrollback(0);
        Self::scan(screen, live_top, rows, &mut observed);
        screen.set_scrollback(offset);
        self.update_inline_lines(start, observed, resized);
        self.selected =
            selected_turn.and_then(|number| self.inline_line(number).map(|(line, _)| line));
    }

    fn scan(
        screen: &vt100::Screen,
        start: usize,
        count: usize,
        observed: &mut Vec<(usize, String)>,
    ) {
        for row in 0..count {
            if let Some(preview) = codex_turn_preview(screen, row as u16) {
                observed.push((start + row, preview));
            }
        }
    }

    fn update_inline_lines(&mut self, start: usize, observed: Vec<(usize, String)>, resized: bool) {
        let previous = self.lines.split_off(&start);
        let mut matches = vec![None; observed.len()];
        if self.inline_reflow.is_empty() || self.inline_submitted {
            for ((line, preview), number) in observed.iter().zip(&mut matches) {
                *number = previous
                    .get(line)
                    .filter(|turn| turn.preview == *preview)
                    .map(|turn| turn.number);
            }
        }

        if !self.inline_reflow.is_empty() && matches.iter().any(Option::is_none) {
            self.match_reflowed_lines(&observed, &mut matches);
        }

        let previous_number = self.next_number;
        for ((line, preview), number) in observed.into_iter().zip(matches) {
            let number = match number {
                Some(number) => number,
                None if self.codex && !resized => {
                    // ConPTY and the TUI can paint the same transcript at different widths
                    // in successive updates. Wait for a new submission before numbering a
                    // second copy of an already known prompt in those redraws.
                    if !self.inline_submitted
                        && self
                            .inline_reflow
                            .values()
                            .any(|old| same_reflowed_prompt(old, &preview))
                    {
                        continue;
                    }
                    self.record(&preview, None)
                }
                None => continue,
            };
            self.lines.insert(line, InlineTurn { number, preview });
        }
        if self.next_number != previous_number {
            self.inline_reflow.clear();
            self.inline_submitted = false;
        }
    }

    fn match_reflowed_lines(&self, observed: &[(usize, String)], matches: &mut [Option<usize>]) {
        let mut used: HashSet<_> = self
            .lines
            .values()
            .map(|turn| turn.number)
            .chain(matches.iter().flatten().copied())
            .collect();
        // Redraws can show just the latest part of the transcript. Match backwards
        // so repeated messages keep their order and each number is used at most once.
        let mut upper = usize::MAX;
        for ((_, preview), number) in observed.iter().zip(matches).rev() {
            if number.is_none() {
                *number = self
                    .inline_reflow
                    .range(..upper)
                    .rev()
                    .find(|(number, old)| {
                        !used.contains(number) && same_reflowed_prompt(old, preview)
                    })
                    .map(|(&number, _)| number);
            }
            if let Some(number) = *number {
                upper = number;
                used.insert(number);
            }
        }
    }

    fn inline_line(&self, number: usize) -> Option<(usize, &str)> {
        self.lines.iter().find_map(|(&line, turn)| {
            (turn.number == number).then_some((line, turn.preview.as_str()))
        })
    }
}

fn same_reflowed_prompt(left: &str, right: &str) -> bool {
    let left = left
        .strip_suffix('…')
        .filter(|s| !s.is_empty())
        .unwrap_or(left);
    let right = right
        .strip_suffix('…')
        .filter(|s| !s.is_empty())
        .unwrap_or(right);
    left.starts_with(right) || right.starts_with(left)
}

fn codex_turn_preview(screen: &vt100::Screen, row: u16) -> Option<String> {
    codex_turn_text(screen, row).map(|text| prompt_preview(&text))
}

fn codex_turn_text(screen: &vt100::Screen, row: u16) -> Option<String> {
    // Codex inline history dims the user-message chevron. The active composer
    // uses a bold chevron, or dims both chevron and placeholder when disabled.
    let marker = screen.cell(row, 0)?;
    if marker.contents() != "›" || !marker.dim() {
        return None;
    }
    codex_message_text(screen, row)
}

fn codex_composer_text(screen: &vt100::Screen) -> Option<String> {
    let (row, col) = screen.cursor_position();
    if col < 2 {
        return None;
    }
    // Codex indents continuation lines by two columns. On a multiline draft,
    // the cursor may be several rows below the chevron.
    let row = (0..=row).rev().find(|&row| {
        (0..2).any(|col| {
            screen
                .cell(row, col)
                .is_some_and(|cell| !cell.contents().trim().is_empty())
        })
    })?;
    let marker = screen.cell(row, 0)?;
    if marker.contents() != "›" || !marker.bold() || marker.dim() {
        return None;
    }
    codex_message_text(screen, row)
}

fn codex_message_text(screen: &vt100::Screen, row: u16) -> Option<String> {
    let cols = screen.size().1.get();
    if !(2..cols).any(|col| {
        screen
            .cell(row, col)
            .is_some_and(|cell| !cell.dim() && !cell.contents().trim().is_empty())
    }) {
        return None;
    }
    let content = screen
        .rows(2, cols.saturating_sub(2))
        .nth(usize::from(row))?;
    Some(content.trim().to_owned())
}

fn current_clock_hm() -> Rc<str> {
    let ts = crate::platform::local_timestamp();
    if ts.len() >= 16 {
        Rc::from(&ts[11..16])
    } else {
        Rc::from("")
    }
}

fn prompt_preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut preview: String = chars.by_ref().take(PROMPT_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

fn truncate_watch_line(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(WATCH_SNIPPET_LINE_CHARS).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn is_watch_noise_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    if matches!(trimmed, ">" | "❯" | "›" | "$") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "? for shortcuts"
        || lower.starts_with("? for shortcuts")
        || lower.starts_with("shift+tab")
        || lower.starts_with("ctrl+o to expand")
        || lower.starts_with("ctrl+c to exit")
    {
        return true;
    }
    trimmed.chars().all(|ch| {
        ch.is_whitespace()
            || matches!(
                ch,
                '─' | '━'
                    | '┄'
                    | '┈'
                    | '═'
                    | '│'
                    | '┃'
                    | '┌'
                    | '┐'
                    | '└'
                    | '┘'
                    | '├'
                    | '┤'
                    | '┬'
                    | '┴'
                    | '┼'
                    | '╭'
                    | '╮'
                    | '╰'
                    | '╯'
                    | '-'
                    | '='
                    | '_'
                    | '*'
                    | '~'
                    | '·'
                    | '•'
            )
    })
}

fn extract_watch_snippet(screen: &vt100::Screen) -> String {
    let (rows_count, cols) = screen.size();
    let raw_rows: Vec<String> = screen.rows(0, cols.get()).collect();
    let mut logical = Vec::with_capacity(raw_rows.len());
    let mut current = String::new();
    for (idx, raw) in raw_rows.into_iter().enumerate() {
        let wrapped = idx < usize::from(rows_count.get()) && screen.row_wrapped(idx as u16);
        current.push_str(&raw);
        if !wrapped {
            logical.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        logical.push(current);
    }
    let mut kept = Vec::with_capacity(WATCH_SNIPPET_LINES);
    let mut fallback: Option<&str> = None;
    for raw in logical.iter().rev() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(trimmed);
        }
        if is_watch_noise_line(trimmed) {
            continue;
        }
        kept.push(truncate_watch_line(trimmed));
        if kept.len() == WATCH_SNIPPET_LINES {
            break;
        }
    }
    if kept.is_empty() {
        return fallback.map(truncate_watch_line).unwrap_or_default();
    }
    kept.reverse();
    kept.join("\n")
}

struct CachedRow {
    line: usize,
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
            links: Vec::new(),
            link_viewport: None,
            pressed_link: None,
            last_clicked_link: None,
            selection: None,
            selection_drag: None,
            last_live_top: 0,
            dirty: true,
            turns: TurnIndex::default(),
            context: None,
            alt_scroll: AltScroll::default(),
            watch_preview: Rc::from(""),
        };
        display.refresh();
        display
    }

    pub fn process(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let was_alt = self.parser.screen().alternate_screen();
            let before = (was_alt && self.alt_scroll.pending_history_load)
                .then(|| self.parser.screen().contents());
            self.parser.process(bytes);
            if was_alt != self.parser.screen().alternate_screen() {
                self.alt_scroll.reset();
                if self.context.is_none() {
                    self.clear_selection();
                }
            } else if let Some(before) = before
                && self.parser.screen().contents() != before
            {
                self.alt_scroll.note_history_loaded();
            }
            self.dirty |= self.context.is_none();
        }
    }

    pub fn index_turns(&mut self, codex: bool) -> bool {
        let previous = self.turns.next_number;
        self.update_turns(codex, false);
        self.turns.next_number != previous
    }

    pub fn record_antigravity_submission(&mut self, submission: Submission) -> bool {
        if self.turns.commands.iter().any(|command| {
            command.antigravity.as_deref().is_some_and(|prompt| {
                prompt.conversation == submission.conversation && prompt.turn == submission.turn
            })
        }) {
            return false;
        }
        let plain = submission
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let preview = prompt_preview(&plain);
        let preview = preview
            .chars()
            .filter(|ch| !ch.is_control())
            .collect::<String>();
        if preview.is_empty() {
            return false;
        }
        self.turns.record(&preview, None);
        Rc::make_mut(&mut self.turns.commands)
            .back_mut()
            .unwrap()
            .antigravity = Some(Rc::new(antigravity::Prompt::new(submission)));
        self.turns
            .capture_antigravity_frames(self.parser.screen_mut());
        true
    }

    pub fn note_codex_submit(&mut self) {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            self.turns.alternate_draft = codex_composer_text(screen);
            self.alt_scroll.jump_to_bottom();
        } else if !self.turns.inline_reflow.is_empty() {
            self.turns.inline_submitted = true;
        }
    }

    pub fn preserve_final_screen(&mut self) {
        let screen = self.parser.screen_mut();
        screen.set_scrollback(0);
        let (rows, cols) = screen.size();
        let alternate = screen.alternate_screen();
        let discarded = screen.scrollback_len();
        let contents = screen.contents_formatted();
        // Recreate the final viewport without retaining the former scrollback or parser buffers.
        let mut metadata = std::mem::take(self.parser.callbacks_mut());
        let lines = if alternate {
            BTreeMap::new()
        } else {
            metadata.discarded_rows += discarded;
            self.turns.lines.split_off(&metadata.discarded_rows)
        };
        self.turns = TurnIndex {
            lines,
            commands: std::mem::take(&mut self.turns.commands),
            next_number: self.turns.next_number,
            ..TurnIndex::default()
        };
        self.parser = vt100::Parser::new_with_callbacks(rows, cols, 0, metadata);
        self.parser.process(contents.as_bytes());
        self.parser.process(b"\x1b[?25l");
        self.context = None;
        self.link_viewport = None;
        self.alt_scroll.reset();
        self.clear_selection();
        self.dirty = true;
    }

    fn update_turns(&mut self, codex: bool, resized: bool) {
        let oldest = self.parser.callbacks().discarded_rows;
        self.turns
            .update(self.parser.screen_mut(), oldest, codex, resized);
    }

    fn jump_to_turn(&mut self, line: usize, preview: &str) -> bool {
        if self.parser.screen().alternate_screen()
            || self
                .turns
                .lines
                .get(&line)
                .map(|turn| turn.preview.as_str())
                != Some(preview)
        {
            return false;
        }
        let jumped = self.jump_inline_line(line, |screen, row| {
            codex_turn_preview(screen, row).as_deref() == Some(preview)
        });
        if !jumped {
            self.turns.remove(line);
        }
        jumped
    }

    fn jump_inline_line(
        &mut self,
        line: usize,
        verify: impl FnOnce(&vt100::Screen, u16) -> bool,
    ) -> bool {
        let oldest = self.parser.callbacks().discarded_rows;
        let screen = self.parser.screen_mut();
        let live_top = oldest + screen.scrollback_len();
        let previous = screen.scrollback();
        let rows = usize::from(screen.size().0.get());
        if line < oldest || line >= live_top + rows {
            return false;
        }
        let context = 2.min(rows - 1);
        let offset = live_top.saturating_sub(line.saturating_sub(context));
        screen.set_scrollback(offset);
        let row = line - (live_top - screen.scrollback());
        let valid = verify(screen, row as u16);
        screen.set_scrollback(previous);
        if !valid {
            return false;
        }
        self.turns.selected = Some(line);
        self.scroll_to(offset);
        true
    }

    fn jump_to_command(&mut self, number: usize) {
        let Some(command) = self.turns.command(number).cloned() else {
            return;
        };
        self.leave_command_context();
        self.turns.selected_command = Some(number);
        let alternate = self.parser.screen().alternate_screen();
        let agy_line = command.antigravity.as_ref().and_then(|_| {
            let oldest = if alternate {
                0
            } else {
                self.parser.callbacks().discarded_rows
            };
            let transcript = antigravity::Transcript::read(self.parser.screen_mut(), oldest);
            self.turns.antigravity_line(&transcript, &command)
        });
        if !alternate
            && let Some(line) = agy_line
            && self.jump_inline_line(line, |_, _| true)
        {
            return;
        }
        if let Some((line, preview)) = self
            .turns
            .inline_line(number)
            .map(|(line, preview)| (line, preview.to_owned()))
            && self.jump_to_turn(line, &preview)
        {
            return;
        }
        self.turns.selected = None;

        let screen = self.parser.screen();
        let size = screen.size();
        let mut captured = command
            .context
            .as_ref()
            .and_then(|(frame, row)| Some((frame.upgrade()?, *row)));
        if alternate && let Some(row) = agy_line {
            captured = Some((Rc::new(CommandFrame::capture(screen)), row as u16));
        }
        // Prefer newer output for a unique message still visible on the live alternate screen.
        if command.antigravity.is_none()
            && screen.alternate_screen()
            && command.context.is_some()
            && self
                .turns
                .commands
                .iter()
                .filter(|other| other.preview == command.preview)
                .count()
                == 1
        {
            let mut hits = (0..size.0.get()).filter(|&row| {
                codex_turn_preview(screen, row).as_deref() == Some(command.preview.as_ref())
            });
            if let Some(row) = hits.next()
                && hits.next().is_none()
            {
                captured = Some((Rc::new(CommandFrame::capture(screen)), row));
            }
        }
        let summary_only = captured.is_none();
        let (frame, row) = captured.unwrap_or_else(|| {
            let frame = CommandFrame {
                size: (NonZeroU16::MIN, size.1),
                contents: format!("› {}", command.preview),
            };
            (Rc::new(frame), 0)
        });
        self.context = Some(CommandContext::new(frame, row, summary_only, size));
        self.link_viewport = None;
        self.clear_selection();
        self.dirty = true;
        self.refresh();
    }

    pub fn showing_command_context(&self) -> bool {
        self.context.is_some()
    }

    fn leave_command_context(&mut self) {
        if self.context.take().is_some() {
            self.turns.selected_command = None;
            self.clear_selection();
            self.dirty = true;
            self.refresh();
        }
    }

    pub fn prompt_count(&self) -> usize {
        self.turns.commands.len()
    }

    pub fn is_viewing_context(&self) -> bool {
        self.context.is_some()
    }

    pub fn is_replaying(&self) -> bool {
        self.context.is_some() || self.turns.selected.is_some()
    }

    pub fn watch_preview(&self) -> &str {
        &self.watch_preview
    }

    pub fn refresh_watch_preview(&mut self) -> bool {
        let saved = self.parser.screen().scrollback();
        if saved != 0 {
            self.parser.screen_mut().set_scrollback(0);
        }
        let next = extract_watch_snippet(self.parser.screen());
        if saved != 0 {
            self.parser.screen_mut().set_scrollback(saved);
        }
        if self.watch_preview.as_ref() == next {
            return false;
        }
        self.watch_preview = Rc::from(next);
        true
    }

    fn view_screen(&self) -> &vt100::Screen {
        self.context
            .as_ref()
            .map_or_else(|| self.parser.screen(), |context| context.parser.screen())
    }

    /// Returns `(oldest, view_top, live_top)` in logical line coordinates for the active screen.
    fn line_bounds(&self) -> (usize, usize, usize) {
        let screen = self.view_screen();
        let oldest = if self.context.is_some() || screen.alternate_screen() {
            0
        } else {
            self.parser.callbacks().discarded_rows
        };
        let live_top = oldest + screen.scrollback_len();
        let view_top = live_top - screen.scrollback();
        (oldest, view_top, live_top)
    }

    fn clamp_selection(&mut self, oldest: usize, live_top: usize, rows: u16, cols: u16) {
        let total_end = live_top + usize::from(rows);
        if self.context.is_none() && !self.parser.screen().alternate_screen() {
            if live_top < self.last_live_top {
                self.clear_selection();
            }
            self.last_live_top = live_top;
        }
        let Some(selection) = self.selection else {
            return;
        };
        let ((first, _), (last, _)) = selection.bounds();
        if total_end == 0 || last < oldest || first >= total_end {
            self.clear_selection();
            return;
        }
        let max_line = total_end - 1;
        let clamp_point = |(line, col): (usize, u16)| {
            if line < oldest {
                (oldest, 0)
            } else if line > max_line {
                (max_line, cols)
            } else {
                (line, col.min(cols))
            }
        };
        let clamped = Selection {
            anchor: clamp_point(selection.anchor),
            end: clamp_point(selection.end),
        };
        if clamped.anchor == clamped.end && self.selection_drag.is_none() {
            self.clear_selection();
        } else {
            self.selection = Some(clamped);
        }
    }

    /// Publish the current visible rows. Hidden terminals can keep parsing output without a grid rebuild.
    pub fn refresh(&mut self) -> bool {
        if !std::mem::take(&mut self.dirty) {
            return false;
        }
        let (oldest, view_top, live_top) = self.line_bounds();
        let (rows, cols) = {
            let (rows, cols) = self.view_screen().size();
            (rows.get(), cols.get())
        };
        self.clamp_selection(oldest, live_top, rows, cols);
        let screen = self
            .context
            .as_ref()
            .map_or_else(|| self.parser.screen(), |context| context.parser.screen());
        let viewport = LinkViewport {
            oldest,
            top: view_top,
            scrollback: screen.scrollback(),
            alternate: screen.alternate_screen(),
            command_context: self.context.is_some(),
        };
        // A wrapped line can continue into mutable live rows below a scrolled viewport.
        let wraps_below = viewport.scrollback > 0 && screen.row_wrapped(rows - 1);
        let mut changed = self.rows.len() != usize::from(rows);
        let mut selection_changed = false;
        self.rows.truncate(usize::from(rows));
        for row in 0..rows {
            let index = usize::from(row);
            let line = view_top + index;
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
                self.rows[index].line = line;
                continue;
            }

            let cells: Vec<_> = (0..cols)
                .map(|col| screen.cell(row, col).cloned())
                .collect();
            if let Some(selection) = self.selection
                && let Some(columns) = selection.columns_in(line, cols)
                && let Some(prior) = self.rows.get(index)
                && prior.line == line
            {
                // Keep the highlight when unrelated output, cursor movement, or a repaint arrives.
                selection_changed |= prior.wrapped != wrapped
                    || columns.into_iter().any(|col| {
                        let col = usize::from(col);
                        prior
                            .cells
                            .get(col)
                            .and_then(Option::as_ref)
                            .map(vt100::Cell::contents)
                            != cells[col].as_ref().map(vt100::Cell::contents)
                    });
            }
            let rendered = Rc::new(render_row(&cells, wrapped));
            let current = CachedRow {
                line,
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
        if selection_changed {
            self.clear_selection();
        }
        if changed || self.link_viewport != Some(viewport) || wraps_below {
            let screen = if let Some(context) = &mut self.context {
                context.parser.screen_mut()
            } else {
                self.parser.screen_mut()
            };
            let links = terminal_links::visible_links(screen);
            changed |= self.links != links;
            self.links = links;
            self.link_viewport = Some(viewport);
        }
        changed
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let (rows, cols) = grid_size(cols, rows);
        if self.parser.screen().size() != (rows, cols) {
            if self
                .turns
                .selected_command
                .and_then(|number| self.turns.command(number))
                .is_some_and(|command| command.antigravity.is_some())
            {
                self.turns.selected = None;
            }
            if !self.parser.screen().alternate_screen() {
                self.turns.begin_inline_reflow();
            }
            self.parser.set_size(rows, cols);
            self.update_turns(self.turns.codex, true);
            if let Some(context) = &mut self.context {
                context.resize((rows, cols));
            }
            self.clear_selection();
            self.dirty = true;
            self.refresh();
        }
    }

    /// Positive lines move back in history. Zero returns to live output when typing resumes.
    pub fn scroll(&mut self, lines: i32) {
        if lines == 0 {
            let had_selection = self.turns.selected.take().is_some()
                || self.turns.selected_command.take().is_some();
            if self.showing_command_context() {
                self.leave_command_context();
                return;
            }
            if !self.scroll_to(0) && had_selection {
                self.dirty = true;
                self.refresh();
            }
            return;
        }
        let target = self
            .view_screen()
            .scrollback()
            .saturating_add_signed(lines as isize);
        self.scroll_to(target);
        if lines < 0 && target == 0 && self.context.is_none() {
            self.turns.selected = None;
            self.turns.selected_command = None;
        }
    }

    fn scroll_to(&mut self, offset: usize) -> bool {
        let (screen, offset) = if let Some(context) = &mut self.context {
            (context.parser.screen_mut(), offset.max(1))
        } else {
            (self.parser.screen_mut(), offset)
        };
        let current = screen.scrollback();
        screen.set_scrollback(offset);
        if screen.scrollback() != current {
            self.dirty = true;
            self.refresh();
            if let Some(drag) = self.selection_drag {
                let end = self.selection_point(drag.x, drag.y, drag.cell_width);
                if let Some(selection) = &mut self.selection {
                    selection.end = end;
                }
            }
            return true;
        }
        false
    }

    fn drag_scrollbar_track(&mut self, drag: &mut Drag) {
        let screen = self.view_screen();
        let history = screen.scrollback_len();
        let visible_rows = usize::from(screen.size().0.get());
        if drag.cancelled() || history == 0 || drag.h <= 0.0 {
            return;
        }
        let thumb = ScrollThumb::new(drag.h, visible_rows, history, screen.scrollback());
        if thumb.travel <= 0.0 {
            return;
        }
        if drag.phase == Phase::Down {
            drag.data = if (thumb.top..=thumb.top + thumb.height).contains(&drag.y) {
                drag.y - thumb.top
            } else {
                thumb.height * 0.5
            };
        }
        let next = thumb.offset(drag.y - drag.data, history);
        self.scroll_to(next);
        if next == 0 && self.context.is_none() {
            self.turns.selected = None;
            self.turns.selected_command = None;
        }
    }

    fn drag_scroll_badge(&mut self, drag: &mut Drag, track_height: f32) {
        let screen = self.view_screen();
        let history = screen.scrollback_len();
        let visible_rows = usize::from(screen.size().0.get());
        if drag.cancelled() || history == 0 || track_height <= 0.0 {
            return;
        }
        let thumb = ScrollThumb::new(track_height, visible_rows, history, screen.scrollback());
        if thumb.travel <= 0.0 {
            return;
        }
        if drag.phase == Phase::Down {
            drag.data = thumb.top;
        }
        let next = thumb.offset(drag.data + drag.dy, history);
        self.scroll_to(next);
        if next == 0 && self.context.is_none() {
            self.turns.selected = None;
            self.turns.selected_command = None;
        }
    }

    fn alt_wheel_enabled(&self) -> bool {
        !self.showing_command_context()
            && self.parser.screen().alternate_screen()
            && self.parser.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None
    }

    fn drag_alt_scroll(&mut self, drag: &mut Drag, track_height: f32, from_badge: bool) -> Vec<u8> {
        if drag.cancelled() || !self.alt_wheel_enabled() || track_height <= 0.0 {
            return Vec::new();
        }
        let screen = self.parser.screen();
        let visible_rows = usize::from(screen.size().0.get());
        let extent = self.alt_scroll.effective_extent().round() as usize;
        let current_offset = self.alt_scroll.offset.round() as usize;
        let thumb = ScrollThumb::new(track_height, visible_rows, extent, current_offset);
        if thumb.travel <= 0.0 {
            return Vec::new();
        }
        let target_top = if from_badge {
            if drag.phase == Phase::Down {
                drag.data = thumb.top;
            }
            drag.data + drag.dy
        } else {
            if drag.phase == Phase::Down {
                drag.data = if (thumb.top..=thumb.top + thumb.height).contains(&drag.y) {
                    drag.y - thumb.top
                } else {
                    thumb.height * 0.5
                };
            }
            drag.y - drag.data
        };
        let target_offset = thumb.offset(target_top, extent) as i32;
        let cur = self.alt_scroll.offset.round() as i32;
        let mut delta = target_offset - cur;
        // Allow pulling slightly past the top edge to request older history chunks.
        if delta == 0 && target_top < -8.0 {
            delta = 3;
            if from_badge {
                drag.data = (drag.data + 8.0).min(thumb.travel);
            }
        }
        if delta == 0 {
            return Vec::new();
        }
        self.alt_scroll.record_wheel(delta);
        encode_alt_wheel_steps(self.parser.screen(), delta)
    }

    pub fn text(&self) -> String {
        self.view_screen().contents()
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some_and(|s| s.anchor != s.end)
    }

    pub fn selected_text(&mut self) -> Option<String> {
        let ((first, start_col), (last, end_col)) =
            self.selection.filter(|s| s.anchor != s.end)?.bounds();
        let (oldest, _, live_top) = self.line_bounds();
        let screen = if let Some(context) = &mut self.context {
            context.parser.screen_mut()
        } else {
            self.parser.screen_mut()
        };
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let total_end = live_top + usize::from(rows);
        if total_end == 0 || last < oldest || first >= total_end {
            return None;
        }
        let max_line = total_end - 1;
        let (first, start_col) = if first < oldest {
            (oldest, 0)
        } else {
            (first, start_col.min(cols))
        };
        let (last, end_col) = if last > max_line {
            (max_line, cols)
        } else {
            (last, end_col.min(cols))
        };
        if (first, start_col) >= (last, end_col) {
            return None;
        }

        let saved_offset = screen.scrollback();
        let mut out = String::new();
        let mut line = first;
        while line <= last {
            let offset = live_top.saturating_sub(line);
            screen.set_scrollback(offset);
            let actual_view_top = live_top - screen.scrollback();
            let chunk_start_row = (line - actual_view_top) as u16;
            let chunk_end_line = last.min(actual_view_top + usize::from(rows) - 1);
            let chunk_end_row = (chunk_end_line - actual_view_top) as u16;
            let chunk_start_col = if line == first { start_col } else { 0 };
            let chunk_end_col = if chunk_end_line == last {
                end_col
            } else {
                cols
            };
            out.push_str(&screen.contents_between(
                chunk_start_row,
                chunk_start_col,
                chunk_end_row,
                chunk_end_col,
            ));
            if chunk_end_line < last && !screen.row_wrapped(chunk_end_row) {
                out.push('\n');
            }
            line = chunk_end_line + 1;
        }
        if screen.scrollback() != saved_offset {
            screen.set_scrollback(saved_offset);
        }
        Some(out)
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.selection_drag = None;
    }

    pub fn stop_selection_drag(&mut self) {
        self.selection_drag = None;
    }

    fn can_scroll_direction(&self, direction: i32) -> bool {
        let screen = self.view_screen();
        let min_offset = usize::from(self.context.is_some());
        if direction > 0 {
            screen.scrollback() < screen.scrollback_len()
        } else if direction < 0 {
            screen.scrollback() > min_offset
        } else {
            false
        }
    }

    fn drag_scroll_rate(&self, y: f32, height: f32) -> Option<(i32, f32)> {
        let rows = self.view_screen().size().0.get();
        let grid_bottom = f32::from(rows) * ROW_HEIGHT;
        let bottom_edge = if height > 0.0 {
            grid_bottom.min(height.max(ROW_HEIGHT))
        } else {
            grid_bottom
        };
        let (direction, overshoot) = if y < 0.0 {
            (1, -y)
        } else if y >= bottom_edge {
            (-1, y - bottom_edge)
        } else {
            return None;
        };
        let rate = (SELECTION_AUTOSCROLL_MIN_LPS + overshoot * SELECTION_AUTOSCROLL_ACCEL)
            .min(SELECTION_AUTOSCROLL_MAX_LPS);
        Some((direction, rate))
    }

    fn selection_point(&self, x: f32, y: f32, cell_width: f32) -> (usize, u16) {
        let (_, view_top, _) = self.line_bounds();
        let screen = self.view_screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        if y < 0.0 {
            return (view_top, 0);
        }
        if y >= f32::from(rows) * ROW_HEIGHT {
            return (view_top + usize::from(rows - 1), cols);
        }
        let row = (y / ROW_HEIGHT).floor() as u16;
        let x = (x / cell_width).clamp(0.0, f32::from(cols));
        let mut col = x.round() as u16;
        // A wide glyph can be selected as a unit from either half of its display cells.
        if screen
            .cell(row, col)
            .is_some_and(vt100::Cell::is_wide_continuation)
        {
            col = if x < f32::from(col) { col - 1 } else { col + 1 };
        }
        (view_top + usize::from(row), col)
    }

    fn drag_selection(&mut self, drag: &Drag, cell_width: f32) -> bool {
        if drag.cancelled() {
            self.clear_selection();
            return false;
        }
        let end = self.selection_point(drag.x, drag.y, cell_width);
        match drag.phase {
            Phase::Down => {
                self.selection = Some(Selection { anchor: end, end });
                self.selection_drag = Some(SelectionDrag {
                    x: drag.x,
                    y: drag.y,
                    height: drag.h,
                    cell_width,
                    last_tick: None,
                    last_direction: 0,
                    accumulator: 0.0,
                });
                false
            }
            Phase::Move => {
                if let Some(selection) = &mut self.selection {
                    selection.end = end;
                }
                let rate = self.drag_scroll_rate(drag.y, drag.h);
                let can_scroll =
                    rate.is_some_and(|(direction, _)| self.can_scroll_direction(direction));
                let active = self.selection_drag.get_or_insert(SelectionDrag {
                    x: drag.x,
                    y: drag.y,
                    height: drag.h,
                    cell_width,
                    last_tick: None,
                    last_direction: 0,
                    accumulator: 0.0,
                });
                active.x = drag.x;
                active.y = drag.y;
                active.height = drag.h;
                active.cell_width = cell_width;
                if let Some((direction, _)) = rate
                    && can_scroll
                {
                    if active.last_direction != direction {
                        active.last_direction = direction;
                        active.last_tick = None;
                        active.accumulator = 0.85;
                    }
                    true
                } else {
                    active.last_direction = 0;
                    active.last_tick = None;
                    active.accumulator = 0.0;
                    false
                }
            }
            Phase::Up => {
                if let Some(selection) = &mut self.selection {
                    selection.end = end;
                }
                self.selection_drag = None;
                false
            }
        }
    }

    fn link_at(&self, x: f32, y: f32, cell_width: f32) -> Option<&LinkTarget> {
        let (rows, cols) = self.view_screen().size();
        if !(0.0..f32::from(cols.get()) * cell_width).contains(&x)
            || !(0.0..f32::from(rows.get()) * ROW_HEIGHT).contains(&y)
        {
            return None;
        }
        let cell = (y / ROW_HEIGHT) as usize * usize::from(cols.get()) + (x / cell_width) as usize;
        self.links
            .iter()
            .find(|link| link.cells.iter().any(|range| range.contains(&cell)))
            .map(|link| &link.target)
    }

    fn click_link(&mut self, drag: &Drag, cell_width: f32) -> Option<LinkTarget> {
        match drag.phase {
            Phase::Down => {
                self.pressed_link = self.link_at(drag.x, drag.y, cell_width).cloned();
                None
            }
            Phase::Move => {
                if drag.dx.hypot(drag.dy) > 4.0 {
                    self.pressed_link = None;
                }
                None
            }
            Phase::Up => {
                let pressed = self.pressed_link.take().filter(|target| {
                    !drag.cancelled()
                        && drag.dx.hypot(drag.dy) <= 4.0
                        && (0.0..drag.w).contains(&drag.x)
                        && (0.0..drag.h).contains(&drag.y)
                        && self.link_at(drag.x, drag.y, cell_width) == Some(target)
                });
                let previous = self.last_clicked_link.take();
                if drag.clicks == 2 && pressed == previous {
                    return pressed;
                }
                self.last_clicked_link = pressed;
                None
            }
        }
    }

    /// Advance auto-scroll when the pointer is held outside the terminal's top or bottom edge
    /// during a selection drag. Returns `(changed, keep_polling)`.
    pub fn poll_selection_scroll(&mut self, now: f64) -> (bool, bool) {
        let Some(mut drag) = self.selection_drag else {
            return (false, false);
        };
        if self.selection.is_none() {
            self.selection_drag = None;
            return (false, false);
        }
        let Some((direction, rate)) = self.drag_scroll_rate(drag.y, drag.height) else {
            drag.last_direction = 0;
            drag.last_tick = None;
            drag.accumulator = 0.0;
            self.selection_drag = Some(drag);
            return (false, false);
        };
        if !self.can_scroll_direction(direction) {
            drag.last_direction = 0;
            drag.last_tick = None;
            drag.accumulator = 0.0;
            self.selection_drag = Some(drag);
            return (false, false);
        }
        if drag.last_direction != direction {
            drag.last_direction = direction;
            drag.last_tick = None;
            drag.accumulator = 0.85;
        }
        let dt = match drag.last_tick {
            Some(previous) => (now - previous).clamp(0.0, 0.2) as f32,
            None => SELECTION_AUTOSCROLL_INTERVAL_MS as f32 / 1_000.0,
        };
        drag.last_tick = Some(now);
        drag.accumulator += rate * dt;
        let steps = (drag.accumulator.floor() as i32).min(12);
        if steps > 0 {
            drag.accumulator -= steps as f32;
            self.selection_drag = Some(drag);
            let target = self
                .view_screen()
                .scrollback()
                .saturating_add_signed((direction * steps) as isize);
            let scrolled = self.scroll_to(target);
            (scrolled, self.can_scroll_direction(direction))
        } else {
            self.selection_drag = Some(drag);
            (false, true)
        }
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.parser.callbacks().cwd.as_deref()
    }

    pub fn prompt_epoch(&self) -> u64 {
        self.parser.callbacks().prompt_epoch
    }

    pub fn live_screen(&mut self) -> String {
        self.read_live_screen(false)
    }

    /// Match the live cursor to the input box, even when viewing scrollback.
    /// Dim Codex chevrons belong to history or to a disabled composer.
    pub fn live_input_row(&mut self, codex: bool) -> Option<usize> {
        let screen = self.parser.screen_mut();
        let (row, col) = screen.cursor_position();
        if !codex {
            return Some(usize::from(row));
        }
        let offset = screen.scrollback();
        screen.set_scrollback(0);
        let editable = col >= 2
            && (0..=row).rev().find_map(|r| {
                let marker = screen.cell(r, 0)?;
                (!marker.contents().trim().is_empty())
                    .then(|| marker.contents() == "›" && marker.bold() && !marker.dim())
            }) == Some(true);
        screen.set_scrollback(offset);
        editable.then_some(usize::from(row))
    }

    /// A style-only change can move the selection in a terminal approval dialog.
    pub fn live_formatted_screen(&mut self) -> String {
        self.read_live_screen(true)
    }

    fn read_live_screen(&mut self, formatted: bool) -> String {
        let screen = self.parser.screen_mut();
        let offset = screen.scrollback();
        if offset != 0 {
            screen.set_scrollback(0);
        }
        // Some CLIs place the composer near the top with blank rows below it.
        let text = if formatted {
            screen.contents_formatted()
        } else {
            let cols = screen.size().1;
            let mut text = String::new();
            for line in screen.rows(0, cols.get()) {
                text.push_str(&line);
                text.push('\n');
            }
            text
        };
        if offset != 0 {
            screen.set_scrollback(offset);
        }
        text
    }

    /// Reassemble recent terminal text without changing the viewed scroll position.
    pub fn logical_lines(&mut self, max_history_lines: usize) -> Vec<String> {
        let screen = self.parser.screen_mut();
        let offset = screen.scrollback();
        let (rows, cols) = screen.size();
        let rows = usize::from(rows.get());
        let history = if screen.alternate_screen() {
            0
        } else {
            screen.scrollback_len().min(max_history_lines)
        };
        let mut partial = false;
        if history < screen.scrollback_len() {
            screen.set_scrollback(history + 1);
            partial = screen.row_wrapped(0);
        }

        let mut lines = Vec::new();
        let mut line = String::new();
        let mut remaining = history;
        loop {
            screen.set_scrollback(remaining);
            let count = if remaining == 0 {
                rows
            } else {
                remaining.min(rows)
            };
            for (index, row) in screen.rows(0, cols.get()).take(count).enumerate() {
                if !partial {
                    line.push_str(&row);
                }
                if !screen.row_wrapped(index as u16) {
                    if !partial {
                        lines.push(std::mem::take(&mut line));
                    }
                    partial = false;
                }
            }
            if remaining == 0 {
                break;
            }
            remaining -= count;
        }
        screen.set_scrollback(offset);
        lines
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
            // Standard Windows Terminal (Campbell) 16-color ANSI palette.
            let base = [
                (12, 12, 12),
                (197, 15, 31),
                (19, 161, 14),
                (193, 156, 0),
                (0, 55, 218),
                (136, 23, 152),
                (58, 150, 221),
                (204, 204, 204),
                (118, 118, 118),
                (231, 72, 86),
                (22, 198, 12),
                (249, 241, 165),
                (59, 120, 255),
                (180, 0, 158),
                (97, 214, 214),
                (242, 242, 242),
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

#[cfg(test)]
pub fn terminal_view<S: 'static>(
    display: &TerminalDisplay,
    id: u64,
    input: impl Fn(&mut S, Vec<u8>) + Copy + 'static,
    resize: impl Fn(&mut S, u16, u16) + Copy + 'static,
    scroll: impl Fn(&mut S, i32) + Copy + 'static,
    display_mut: impl Fn(&mut S) -> Option<&mut TerminalDisplay> + Copy + 'static,
) -> El {
    let has_outline = !display.turns.commands.is_empty() || display.showing_command_context();
    terminal_view_with_outline(
        display,
        (id, has_outline),
        input,
        resize,
        scroll,
        display_mut,
        |_, _, _| {},
    )
}

#[cfg(test)]
pub fn terminal_view_with_outline<S: 'static>(
    display: &TerminalDisplay,
    (id, show_outline): (u64, bool),
    input: impl Fn(&mut S, Vec<u8>) + Copy + 'static,
    resize: impl Fn(&mut S, u16, u16) + Copy + 'static,
    scroll: impl Fn(&mut S, i32) + Copy + 'static,
    display_mut: impl Fn(&mut S) -> Option<&mut TerminalDisplay> + Copy + 'static,
    open_link: impl Fn(&mut S, LinkTarget, &mut Tx) + 'static,
) -> El {
    terminal_view_with_trail_layout(
        display,
        (id, show_outline, TrailLayout::Side),
        input,
        resize,
        scroll,
        display_mut,
        open_link,
    )
}

pub fn terminal_view_with_trail_layout<S: 'static>(
    display: &TerminalDisplay,
    (id, show_outline, trail_layout): (u64, bool, TrailLayout),
    input: impl Fn(&mut S, Vec<u8>) + Copy + 'static,
    resize: impl Fn(&mut S, u16, u16) + Copy + 'static,
    scroll: impl Fn(&mut S, i32) + Copy + 'static,
    display_mut: impl Fn(&mut S) -> Option<&mut TerminalDisplay> + Copy + 'static,
    open_link: impl Fn(&mut S, LinkTarget, &mut Tx) + 'static,
) -> El {
    let screen = display.view_screen();
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let (cursor_row, cursor_col) = screen.cursor_position();
    let cursor_col = cursor_col.min(cols - 1);
    let cursor_row = cursor_row.min(rows - 1);
    let viewing_context = display.showing_command_context();
    let replaying = display.is_replaying();
    let history = screen.scrollback() != 0 || viewing_context;
    let alternate_screen = screen.alternate_screen();
    let caret_visible = !history && !screen.hide_cursor();
    let cell_width = (rune::text::advance("MMMM", FONT) / 4.0).max(1.0);
    let app_cursor = screen.application_cursor();
    let bracketed_paste = screen.bracketed_paste();
    let projected = display.rows.iter().map(|row| Rc::clone(&row.row)).collect();
    let mut terminal = grid(cols, cell_width, ROW_HEIGHT, projected)
        .key(terminal_key(id))
        .label(if viewing_context {
            "对话上下文"
        } else {
            "终端"
        })
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .focusable(true)
        .cursor(Cursor::Text)
        .no_focus_ring()
        .drag_threshold(0.0)
        .on_drag(move |s: &mut S, drag, tx| {
            if let Some(display) = display_mut(s) {
                let auto_scroll = display.drag_selection(drag, cell_width);
                if drag.phase == Phase::Down {
                    tx.focus(terminal_key(id), false);
                }
                if auto_scroll {
                    tx.wake_after(Duration::from_millis(SELECTION_AUTOSCROLL_INTERVAL_MS));
                }
                if let Some(link) = display.click_link(drag, cell_width) {
                    display.clear_selection();
                    open_link(s, link, tx);
                }
                tx.instant();
            }
        })
        .on_secondary_press(move |s: &mut S, press, tx| {
            let selected = display_mut(s)
                .and_then(|display| display.selected_text())
                .filter(|text| !text.is_empty());
            let menu = PopupMenu::new().item(
                PopupItem::new("copy-terminal-selection", "复制选中文本")
                    .enabled(selected.is_some()),
            );
            tx.popup_menu(menu, press, move |_: &mut S, picked, tx| {
                if picked == Some("copy-terminal-selection")
                    && let Some(text) = selected
                {
                    tx.copy(text);
                }
            });
        })
        .on_layout(move |s: &mut S, [_, _, w, h]| {
            let next_cols = (w / cell_width).floor().clamp(2.0, 320.0) as u16;
            let next_rows = (h / ROW_HEIGHT).floor().clamp(1.0, 160.0) as u16;
            resize(s, next_cols, next_rows);
        })
        .on_key(move |s: &mut S, event, tx| {
            let ctrl = event.mods.ctrl || event.mods.cmd;
            let shift = event.mods.shift;
            // Leave plain Ctrl+K to the interactive shell. The shifted chord bubbles to AWok.
            if event.mods.ctrl && shift && !event.mods.alt && event.is_command('k') {
                return false;
            }
            if ctrl && !event.mods.alt && event.is_command('c') {
                if let Some(display) = display_mut(s) {
                    match display.selected_text() {
                        Some(selected) if !selected.is_empty() => {
                            tx.copy(selected);
                            return true;
                        }
                        None if shift => tx.copy(display.text()),
                        _ => {}
                    }
                }
                if shift {
                    return true;
                }
            }
            if viewing_context {
                let page = i32::from(rows.saturating_sub(1).max(1));
                let lines = match event.key {
                    Key::Escape | Key::End => 0,
                    Key::PageUp => page,
                    Key::PageDown => -page,
                    Key::Up => 1,
                    Key::Down => -1,
                    Key::Home => i32::MAX,
                    _ => return false,
                };
                scroll(s, lines);
                tx.instant();
                return true;
            }
            if replaying && !ctrl && !shift && !event.mods.alt && event.key == Key::Escape {
                scroll(s, 0);
                tx.instant();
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
            if !alternate_screen
                && shift
                && !ctrl
                && !event.mods.alt
                && matches!(event.key, Key::PageUp | Key::PageDown)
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
                tx.instant();
                return true;
            }
            let Some(bytes) = key_bytes(event, app_cursor) else {
                return false;
            };
            if history || replaying {
                scroll(s, 0);
            }
            input(s, bytes);
            true
        });

    let columns = usize::from(cols);
    terminal = terminal.children(display.links.iter().flat_map(|link| {
        link.cells.iter().map(|cells| {
            el().key(format!("terminal-link-{}", cells.start))
                .absolute(
                    (cells.start % columns) as f32 * cell_width,
                    (cells.start / columns) as f32 * ROW_HEIGHT + ROW_HEIGHT - 2.0,
                )
                .size((cells.end - cells.start) as f32 * cell_width, 1.0)
                .fill(ACCENT.alpha(0.78))
                .inert()
                .a11y_hidden()
        })
    }));

    if let Some(selection) = display.selection.filter(|_| display.has_selection()) {
        let (_, view_top, _) = display.line_bounds();
        let view_end = view_top + usize::from(rows);
        let ((first, _), (last, _)) = selection.bounds();
        if view_end > 0 && last >= view_top && first < view_end {
            let visible_start = first.max(view_top);
            let visible_end = last.min(view_end - 1);
            terminal = terminal.children((visible_start..=visible_end).filter_map(|line| {
                let row = (line - view_top) as u16;
                let columns = selection.columns_in(line, cols)?;
                Some(
                    el().key(format!("terminal-selection-{row}"))
                        .absolute(
                            f32::from(columns.start) * cell_width,
                            f32::from(row) * ROW_HEIGHT,
                        )
                        .size(
                            f32::from(columns.end - columns.start) * cell_width,
                            ROW_HEIGHT,
                        )
                        .fill(SELECTION)
                        .inert()
                        .a11y_hidden(),
                )
            }));
        }
    }

    let highlight = if let Some(context) = &display.context {
        context.prompt_row.checked_sub(context.top())
    } else if !alternate_screen {
        let view_start = display.parser.callbacks().discarded_rows + screen.scrollback_len()
            - screen.scrollback();
        display
            .turns
            .selected
            .and_then(|line| line.checked_sub(view_start))
    } else {
        None
    };
    if let Some(row) = highlight.filter(|&row| row < usize::from(rows)) {
        terminal = terminal.child(
            el().key("terminal-turn-highlight")
                .pin(Some(0.0), Some(row as f32 * ROW_HEIGHT), Some(0.0), None)
                .h(ROW_HEIGHT)
                .fill(ACCENT.alpha(0.14))
                .border_sides([0.0, 0.0, 0.0, 3.0], hex_color(0x6ed6d3, 0.95))
                .inert()
                .a11y_hidden(),
        );
    }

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
    let (scrollbar_track, scroll_badge) =
        terminal_edge_scrollbar(display, id, input, scroll, display_mut);
    let return_live_float = replaying.then(|| {
        let label_text = if display
            .context
            .as_ref()
            .is_some_and(|context| context.summary_only)
        {
            "↓ 摘要 · 返回实时  Esc"
        } else {
            "↓ 返回实时  Esc"
        };
        row()
            .key(format!("terminal-return-live-float-{id}"))
            .role("button")
            .label("返回实时输出")
            .help("退出回看模式并回到最新终端输出（Esc）")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .paint_order(3)
            .pin(
                None,
                None,
                Some(SCROLLBAR_WIDTH + SCROLL_BADGE_GAP + SCROLL_BADGE_WIDTH + 12.0),
                Some(14.0),
            )
            .h(28.0)
            .px(12.0)
            .center()
            .radius(8.0)
            .continuous_corners()
            .fill(hex_color(0x6ed6d3, 0.92))
            .hover(hex_color(0x8eeae6, 0.98))
            .border(1.0, hex_color(0xdffffb, 0.38))
            .shadow(4.0, 16.0, hex_color(0x000000, 0.55))
            .child(
                text(label_text)
                    .font(TextStyle::new(11.5, 650.0))
                    .color(hex_color(0x072625, 1.0))
                    .a11y_hidden(),
            )
            .on_press_tx(move |s: &mut S, tx| {
                scroll(s, 0);
                tx.focus(terminal_key(id), false);
                tx.instant();
            })
    });
    let terminal_pane = row()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .gap(4.0)
        .child(terminal)
        .child(scrollbar_track)
        .child(scroll_badge)
        .children(return_live_float)
        .on_wheel(move |s: &mut S, event, tx| {
            let Some(lines) = wheel_lines(event) else {
                return false;
            };
            if let Some(bytes) = display_mut(s).and_then(|display| {
                let bytes = (!display.showing_command_context())
                    .then(|| alternate_screen_wheel(display.parser.screen(), event, cell_width))
                    .flatten();
                if bytes.is_some() {
                    display.alt_scroll.record_wheel(lines);
                }
                bytes
            }) {
                input(s, bytes);
            } else {
                scroll(s, lines);
            }
            tx.focus(terminal_key(id), false);
            tx.instant();
            true
        });
    let has_outline =
        show_outline && (!display.turns.commands.is_empty() || display.showing_command_context());
    if has_outline && trail_layout == TrailLayout::Bottom {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .fill(BACKGROUND)
            .child(
                row()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(VIEW_INSET)
                    .child(terminal_pane),
            )
            .child(bottom_command_strip(display, id, display_mut))
    } else {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(VIEW_INSET)
            .gap(8.0)
            .fill(BACKGROUND)
            .child(terminal_pane)
            .children(has_outline.then(|| command_list(display, id, display_mut)))
    }
}

fn terminal_edge_scrollbar<S: 'static>(
    display: &TerminalDisplay,
    id: u64,
    input: impl Fn(&mut S, Vec<u8>) + Copy + 'static,
    scroll: impl Fn(&mut S, i32) + Copy + 'static,
    display_mut: impl Fn(&mut S) -> Option<&mut TerminalDisplay> + Copy + 'static,
) -> (El, El) {
    let screen = display.view_screen();
    let alt_wheel = display.alt_wheel_enabled();
    let (history, offset) = if alt_wheel {
        (
            display.alt_scroll.effective_extent().round() as usize,
            display.alt_scroll.offset.round() as usize,
        )
    } else {
        (screen.scrollback_len(), screen.scrollback())
    };
    let rows = screen.size().0.get();
    let track_key = format!("terminal-scrollbar-{id}");
    let track_height = rune::memo::layout_size(&track_key)
        .map(|[_, height]| height)
        .unwrap_or((f32::from(rows) * ROW_HEIGHT).max(0.0));
    let thumb = ScrollThumb::new(track_height, usize::from(rows), history, offset);
    let scrollable = (history > 0 || alt_wheel) && thumb.travel > 0.0;
    let active = offset > 0;
    let mut track = el()
        .key(track_key.clone())
        .w(SCROLLBAR_WIDTH)
        .h_full()
        .min_h(0.0)
        .child(
            el().pin(Some(4.0), Some(0.0), Some(4.0), Some(0.0))
                .radius(2.0)
                .fill(SURFACE_MUTED)
                .inert()
                .a11y_hidden(),
        )
        .child(
            el().key(format!("terminal-scroll-thumb-{id}"))
                .pin(Some(3.0), Some(thumb.top), Some(3.0), None)
                .h(thumb.height)
                .instant_changes()
                .radius(3.0)
                .fill(if active {
                    ACCENT.alpha(0.88)
                } else {
                    ACCENT.alpha(0.30)
                })
                .inert()
                .a11y_hidden(),
        );
    if scrollable {
        track = track
            .role("scrollbar")
            .label("终端滚动条")
            .help("拖动或点击轨道查看终端上下文")
            .range_value((history.saturating_sub(offset)) as f64, 0.0, history as f64)
            .focusable(true)
            .focus_ring(1.0, 0.0, ACCENT)
            .cursor(Cursor::Grab)
            .drag_threshold(0.0)
            .on_drag(move |s: &mut S, drag, tx| {
                let bytes = if let Some(display) = display_mut(s) {
                    if display.alt_wheel_enabled() {
                        let h = drag.h.max(1.0);
                        display.drag_alt_scroll(drag, h, false)
                    } else {
                        display.drag_scrollbar_track(drag);
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                if !bytes.is_empty() {
                    input(s, bytes);
                }
                if drag.phase == Phase::Down {
                    tx.focus(track_key.clone(), false);
                }
                tx.instant();
            })
            .on_key(move |s: &mut S, event, tx| {
                let page = i32::from(rows.saturating_sub(1).max(1));
                let lines = match event.key {
                    Key::Up => 1,
                    Key::Down => -1,
                    Key::PageUp => page,
                    Key::PageDown => -page,
                    Key::Home => i32::MAX,
                    Key::End => 0,
                    _ => return false,
                };
                if let Some(display) = display_mut(s)
                    && display.alt_wheel_enabled()
                {
                    let delta = if lines == 0 {
                        -(display.alt_scroll.offset.round() as i32)
                    } else {
                        lines.clamp(-page, page)
                    };
                    if delta != 0 {
                        display.alt_scroll.record_wheel(delta);
                        let bytes = encode_alt_wheel_steps(display.parser.screen(), delta);
                        if !bytes.is_empty() {
                            input(s, bytes);
                        }
                    }
                } else {
                    scroll(s, lines);
                }
                tx.instant();
                true
            });
    }
    let percent = (history.saturating_sub(offset) * 100)
        .checked_div(history)
        .unwrap_or(100);
    let badge_text =
        if screen.alternate_screen() && !alt_wheel && !display.showing_command_context() {
            "—".to_owned()
        } else {
            format!("{percent}%")
        };
    let badge_top = thumb.badge_top(track_height);
    let badge_key = format!("terminal-scroll-badge-{id}");
    let badge_track_key = format!("terminal-scrollbar-{id}");
    let badge_bg = if active {
        Color {
            r: 0.011,
            g: 0.013,
            b: 0.018,
            a: 0.94,
        }
    } else {
        Color {
            r: 0.006,
            g: 0.008,
            b: 0.011,
            a: 0.38,
        }
    };
    let badge_hover = Color {
        r: 0.020,
        g: 0.025,
        b: 0.034,
        a: 0.96,
    };
    let mut badge = row()
        .key(badge_key)
        .paint_order(2)
        .pin(
            None,
            Some(badge_top),
            Some(SCROLLBAR_WIDTH + SCROLL_BADGE_GAP),
            None,
        )
        .size(SCROLL_BADGE_WIDTH, SCROLL_BADGE_HEIGHT)
        .instant_changes()
        .hover_group()
        .center()
        .radius(7.0)
        .continuous_corners()
        .fill(badge_bg)
        .border(
            1.0,
            if active {
                ACCENT.alpha(0.75)
            } else if scrollable {
                HAIRLINE.alpha(0.55)
            } else {
                HAIRLINE.alpha(0.28)
            },
        )
        .child({
            let label_el = text(badge_text)
                .font(TextStyle::new(11.0, 600.0).mono())
                .color(if active { FOREGROUND } else { MUTED })
                .a11y_hidden();
            if active {
                label_el
            } else if scrollable {
                label_el.group_opacity(0.48, 1.0)
            } else {
                label_el.opacity(0.40)
            }
        });
    if scrollable {
        badge = badge
            .role("slider")
            .label(format!("滚动位置 {percent}%"))
            .help("按住上下拉动可滚动查看终端上下文")
            .range_value((history.saturating_sub(offset)) as f64, 0.0, history as f64)
            .focusable(true)
            .cursor(Cursor::Grab)
            .hover(badge_hover)
            .drag_threshold(0.0)
            .on_drag(move |s: &mut S, drag, tx| {
                let h = rune::memo::layout_size(&badge_track_key)
                    .map(|[_, height]| height)
                    .unwrap_or((f32::from(rows) * ROW_HEIGHT).max(0.0));
                let bytes = if let Some(display) = display_mut(s) {
                    if display.alt_wheel_enabled() {
                        display.drag_alt_scroll(drag, h, true)
                    } else {
                        display.drag_scroll_badge(drag, h);
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                if !bytes.is_empty() {
                    input(s, bytes);
                }
                tx.instant();
            });
    } else {
        badge = badge
            .label(if screen.alternate_screen() {
                "全屏应用管理滚动位置"
            } else {
                "已位于最新输出 100%"
            })
            .inert();
    }
    (track, badge)
}

fn command_list<S: 'static>(
    display: &TerminalDisplay,
    id: u64,
    display_mut: impl Fn(&mut S) -> Option<&mut TerminalDisplay> + Copy + 'static,
) -> El {
    let commands = Rc::clone(&display.turns.commands);
    let keys = Rc::clone(&commands);
    let total = commands.len();
    let selected = display.turns.selected_command;
    let replaying = display.is_replaying();
    let latest_number = commands.back().map(|command| command.number);
    let active_number = selected.or(latest_number);
    let version = (id, display.turns.next_number, selected, replaying);
    let list = col()
        .key(format!("terminal-command-rows-{id}"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            total,
            COMMAND_CARD_SLOT_HEIGHT,
            move |_: &S, i| format!("terminal-command-{id}-{}", keys[i].number).into(),
            move |_: &S, i| {
                let Command {
                    number,
                    preview,
                    recorded_at,
                    ..
                } = &commands[i];
                let number = *number;
                let is_hot = active_number == Some(number);
                let has_next = i + 1 < total;
                let card = col()
                    .w_full()
                    .h(COMMAND_CARD_HEIGHT)
                    .pl(24.0)
                    .pr(9.0)
                    .py(6.0)
                    .gap(3.0)
                    .radius(8.0)
                    .continuous_corners()
                    .role("button")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .fill(if is_hot {
                        hex_color(0x102022, 1.0)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(if is_hot {
                        hex_color(0x152b2e, 1.0)
                    } else {
                        hex_color(0x1b2028, 1.0)
                    })
                    .border(
                        1.0,
                        if is_hot {
                            hex_color(0x2d595b, 1.0)
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .label(format!("{number}. {preview}"))
                    .help(preview.as_ref())
                    .child(
                        row()
                            .w_full()
                            .h(15.0)
                            .center_y()
                            .justify_between()
                            .a11y_hidden()
                            .child(
                                text(format!("{number:02}"))
                                    .font(TextStyle::new(11.0, 620.0).mono())
                                    .color(if is_hot {
                                        hex_color(0x6ed6d3, 1.0)
                                    } else {
                                        hex_color(0x93a7bc, 1.0)
                                    }),
                            )
                            .child(
                                row()
                                    .gap(5.0)
                                    .center_y()
                                    .children((!recorded_at.is_empty()).then(|| {
                                        text(recorded_at.as_ref())
                                            .font(TextStyle::new(10.5, 450.0).mono())
                                            .color(hex_color(0x8a95a8, 1.0))
                                    }))
                                    .child(text("↗").font(TextStyle::new(10.5, 500.0)).color(
                                        if is_hot {
                                            hex_color(0x6ed6d3, 0.85)
                                        } else {
                                            hex_color(0x6d7787, 0.72)
                                        },
                                    )),
                            ),
                    )
                    .child(
                        el().w_full().h(46.0).clip_rounded(2.0).a11y_hidden().child(
                            text(preview.as_ref())
                                .font(
                                    TextStyle::new(11.5, if is_hot { 480.0 } else { 420.0 })
                                        .lh(15.5),
                                )
                                .color(if is_hot {
                                    hex_color(0xdaf3f2, 1.0)
                                } else {
                                    hex_color(0xb8c2d0, 1.0)
                                })
                                .w_full()
                                .wrap_anywhere(),
                        ),
                    )
                    .on_press_tx(move |s: &mut S, tx| {
                        if let Some(display) = display_mut(s) {
                            display.jump_to_command(number);
                            tx.focus(terminal_key(id), false);
                            tx.instant();
                        }
                    });
                let center = 14.0;
                let start = if i == 0 { center } else { 0.0 };
                let end = if has_next {
                    COMMAND_CARD_SLOT_HEIGHT
                } else {
                    center
                };
                el().w_full()
                    .h(COMMAND_CARD_SLOT_HEIGHT)
                    .child(card)
                    .children((end > start).then(|| {
                        el().absolute(11.0, start)
                            .size(1.0, end - start)
                            .fill(hex_color(0x354149, 0.9))
                            .inert()
                            .a11y_hidden()
                    }))
                    .child(
                        el().absolute(8.0, center - 3.5)
                            .size(7.0, 7.0)
                            .radius(3.5)
                            .fill(hex_color(if is_hot { 0x6ed6d3 } else { 0x667689 }, 1.0))
                            .inert()
                            .a11y_hidden(),
                    )
            },
        )
        .virtual_rows_version(version);
    let header = row()
        .w_full()
        .h(28.0)
        .px(4.0)
        .center_y()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], HAIRLINE)
        .child(
            text("提示词足迹")
                .font(TextStyle::new(12.0, 580.0))
                .color(hex_color(0xd6dee7, 1.0)),
        )
        .child(
            el().h(17.0)
                .px(5.0)
                .center()
                .radius(4.0)
                .fill(hex_color(0xffffff, 0.06))
                .child(
                    text(display.prompt_count().to_string())
                        .font(TextStyle::new(10.5, 520.0).mono())
                        .color(hex_color(0xb6c1cf, 1.0)),
                ),
        );
    let live_label = if display
        .context
        .as_ref()
        .is_some_and(|context| context.summary_only)
    {
        "摘要 · 返回实时"
    } else if replaying {
        "↓ 返回实时输出"
    } else {
        "已在最新输出"
    };
    let live_tip = if replaying {
        "退出回看并返回最新终端输出（Esc）"
    } else {
        "当前正在查看最新终端输出"
    };
    let footer = el()
        .key(format!("terminal-live-{id}"))
        .role("button")
        .label(if replaying {
            "回到最新输出"
        } else {
            "已在最新输出"
        })
        .help(live_tip)
        .focusable(true)
        .cursor(if replaying {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .w_full()
        .h(28.0)
        .center()
        .radius(6.0)
        .continuous_corners()
        .fill(if replaying {
            ACCENT.alpha(0.14)
        } else {
            Color::TRANSPARENT
        })
        .hover(if replaying {
            ACCENT.alpha(0.24)
        } else {
            hex_color(0xffffff, 0.03)
        })
        .border(
            1.0,
            if replaying {
                ACCENT.alpha(0.38)
            } else {
                HAIRLINE.alpha(0.75)
            },
        )
        .child(
            text(live_label)
                .font(TextStyle::new(11.0, if replaying { 560.0 } else { 450.0 }))
                .color(if replaying {
                    hex_color(0x6ed6d3, 1.0)
                } else {
                    MUTED
                })
                .a11y_hidden(),
        )
        .on_press_tx(move |s: &mut S, tx| {
            if let Some(display) = display_mut(s) {
                display.scroll(0);
            }
            tx.focus(terminal_key(id), false);
            tx.instant();
        });
    col()
        .key(format!("terminal-commands-{id}"))
        .w(COMMAND_LIST_WIDTH)
        .h_full()
        .min_h(0.0)
        .pl(10.0)
        .gap(8.0)
        .border_sides([0.0, 0.0, 0.0, 1.0], HAIRLINE)
        .child(header)
        .child(
            col()
                .key(format!("terminal-command-scroll-{id}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .child(list),
        )
        .child(footer)
}

fn bottom_command_strip<S: 'static>(
    display: &TerminalDisplay,
    id: u64,
    display_mut: impl Fn(&mut S) -> Option<&mut TerminalDisplay> + Copy + 'static,
) -> El {
    let replaying = display.is_replaying();
    let latest_number = display.turns.commands.back().map(|command| command.number);
    let active_number = display.turns.selected_command.or(latest_number);
    let cards = display.turns.commands.iter().rev().take(24).map(|command| {
        let number = command.number;
        let preview = Rc::clone(&command.preview);
        let is_hot = active_number == Some(number);
        row()
            .key(format!("terminal-command-{id}-{number}"))
            .role("button")
            .label(format!("{number}. {preview}"))
            .help(preview.as_ref())
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w(BOTTOM_TRAIL_CARD_WIDTH)
            .h(34.0)
            .px(9.0)
            .gap(7.0)
            .center_y()
            .radius(7.0)
            .continuous_corners()
            .fill(if is_hot {
                hex_color(0x142c2e, 1.0)
            } else {
                hex_color(0x161b22, 1.0)
            })
            .hover(if is_hot {
                hex_color(0x1a383a, 1.0)
            } else {
                hex_color(0x1d232c, 1.0)
            })
            .border(
                1.0,
                if is_hot {
                    hex_color(0x2f6466, 1.0)
                } else {
                    hex_color(0x252b34, 1.0)
                },
            )
            .child(
                text(format!("{number:02}"))
                    .font(TextStyle::new(11.0, 620.0).mono())
                    .color(if is_hot {
                        hex_color(0x6ed6d3, 1.0)
                    } else {
                        hex_color(0x93a7bc, 1.0)
                    })
                    .a11y_hidden(),
            )
            .child(
                text(preview.as_ref())
                    .font(TextStyle::new(11.5, if is_hot { 500.0 } else { 420.0 }))
                    .color(if is_hot {
                        hex_color(0xdaf3f2, 1.0)
                    } else {
                        hex_color(0xbec8d6, 1.0)
                    })
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .a11y_hidden(),
            )
            .on_press_tx(move |s: &mut S, tx| {
                if let Some(display) = display_mut(s) {
                    display.jump_to_command(number);
                    tx.focus(terminal_key(id), false);
                    tx.instant();
                }
            })
    });
    row()
        .key(format!("terminal-commands-{id}"))
        .w_full()
        .h(BOTTOM_TRAIL_HEIGHT)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .fill(hex_color(0x0f1217, 1.0))
        .border_sides([1.0, 0.0, 0.0, 0.0], HAIRLINE)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text("提示词足迹")
                        .font(TextStyle::new(11.5, 580.0))
                        .color(hex_color(0xc8d2de, 1.0)),
                )
                .child(
                    el().h(17.0)
                        .px(5.0)
                        .center()
                        .radius(4.0)
                        .fill(hex_color(0xffffff, 0.06))
                        .child(
                            text(display.prompt_count().to_string())
                                .font(TextStyle::new(10.5, 520.0).mono())
                                .color(hex_color(0xb6c1cf, 1.0)),
                        ),
                ),
        )
        .child(
            row()
                .key(format!("terminal-command-scroll-{id}"))
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .gap(8.0)
                .center_y()
                .scroll_x()
                .children(cards),
        )
        .children(replaying.then(|| {
            el().key(format!("terminal-live-{id}"))
                .role("button")
                .label("回到最新输出")
                .help("退出回看并返回实时输出（Esc）")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.0)
                .px(10.0)
                .center()
                .radius(6.0)
                .continuous_corners()
                .fill(ACCENT.alpha(0.14))
                .hover(ACCENT.alpha(0.24))
                .border(1.0, ACCENT.alpha(0.38))
                .child(
                    text("返回实时")
                        .font(TextStyle::new(11.0, 560.0))
                        .color(hex_color(0x6ed6d3, 1.0))
                        .a11y_hidden(),
                )
                .on_press_tx(move |s: &mut S, tx| {
                    if let Some(display) = display_mut(s) {
                        display.scroll(0);
                    }
                    tx.focus(terminal_key(id), false);
                    tx.instant();
                })
        }))
}

fn wheel_lines(event: WheelEvent) -> Option<i32> {
    if event.dy == 0.0 {
        return None;
    }
    // Rune reports content motion, so a positive delta exposes earlier lines.
    let lines = (event.dy.abs() / ROW_HEIGHT).ceil().clamp(1.0, 20.0) as i32;
    Some(if event.dy > 0.0 { lines } else { -lines })
}

fn encode_mouse_button(
    encoding: vt100::MouseProtocolEncoding,
    button: u8,
    column: u16,
    row: u16,
) -> Vec<u8> {
    match encoding {
        vt100::MouseProtocolEncoding::Sgr => format!("\x1b[<{button};{column};{row}M").into_bytes(),
        vt100::MouseProtocolEncoding::Utf8 => {
            let encoded = |coord| char::from_u32(u32::from(coord) + 32).unwrap_or('\u{fffd}');
            format!(
                "\x1b[M{}{}{}",
                char::from(button + 32),
                encoded(column),
                encoded(row)
            )
            .into_bytes()
        }
        vt100::MouseProtocolEncoding::Default => vec![
            b'\x1b',
            b'[',
            b'M',
            button + 32,
            column.min(223) as u8 + 32,
            row.min(223) as u8 + 32,
        ],
    }
}

fn encode_alt_wheel_steps(screen: &vt100::Screen, delta: i32) -> Vec<u8> {
    let steps = delta.unsigned_abs().min(24);
    if steps == 0
        || !screen.alternate_screen()
        || screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
    {
        return Vec::new();
    }
    let (rows, cols) = screen.size();
    let column = (cols.get() / 2).max(1);
    let row = (rows.get() / 2).max(1);
    let button = if delta > 0 { 64u8 } else { 65u8 };
    let seq = encode_mouse_button(screen.mouse_protocol_encoding(), button, column, row);
    let mut out = Vec::with_capacity(seq.len() * steps as usize);
    for _ in 0..steps {
        out.extend_from_slice(&seq);
    }
    out
}

fn alternate_screen_wheel(
    screen: &vt100::Screen,
    event: WheelEvent,
    cell_width: f32,
) -> Option<Vec<u8>> {
    // Full-screen TUI applications own their scroll position when they request mouse reporting.
    if !screen.alternate_screen() || screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
    {
        return None;
    }
    let (rows, cols) = screen.size();
    let column = (event.x / cell_width).floor() as u16;
    let row = (event.y / ROW_HEIGHT).floor() as u16;
    let column = column.min(cols.get() - 1) + 1;
    let row = row.min(rows.get() - 1) + 1;
    let button = 64
        + u8::from(event.dy < 0.0)
        + 4 * u8::from(event.mods.shift)
        + 8 * u8::from(event.mods.alt)
        + 16 * u8::from(event.mods.ctrl);
    Some(encode_mouse_button(
        screen.mouse_protocol_encoding(),
        button,
        column,
        row,
    ))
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
    fn scrollbar_thumb_fits_a_short_track() {
        for height in [0.0, 1.0, ROW_HEIGHT, 27.0, 28.0, 100.0] {
            for offset in [0, 4, 8] {
                let thumb = ScrollThumb::new(height, 1, 8, offset);
                assert!(thumb.height >= 0.0 && thumb.top >= 0.0);
                assert!(thumb.top + thumb.height <= height);
                assert!(thumb.badge_top(height) >= 0.0);
            }
        }

        let mut display = TerminalDisplay::new(40, 1);
        display.process(b"first\r\nsecond");
        display.refresh();
        let mut runtime = rune::Runtime::new(
            display,
            |display, _| terminal_view(display, 1, |_, _| {}, |_, _, _| {}, |_, _| {}, |d| Some(d)),
            (400.0, ROW_HEIGHT + 6.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..4 {
            runtime.frame(1.0 / 60.0);
        }
        let ([_, _, _, track_height], _) = runtime.presented("terminal-scrollbar-1").unwrap();
        let ([_, _, _, thumb_height], _) = runtime.presented("terminal-scroll-thumb-1").unwrap();
        assert!(track_height < SCROLLBAR_THUMB_MIN);
        assert!(thumb_height <= track_height);
    }

    #[test]
    fn cursor_only_output_reuses_visible_links() {
        let mut display = TerminalDisplay::new(40, 3);
        display.process(b"https://example.com");
        assert!(display.refresh());
        let cached = display.links.as_ptr();
        assert_eq!(display.links.len(), 1);
        display.process(b"\x1b[2;1H");
        assert!(!display.refresh());
        assert_eq!(display.links.as_ptr(), cached);
        display.process(b"\x1b[1;1H\x1b[2K");
        assert!(display.refresh());
        assert!(display.links.is_empty());
    }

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
        display.scroll(0);
        assert_eq!(display.text(), "second\nthird");
        display.resize(14, 4);
        assert_eq!(display.parser.screen().size(), grid_size(14, 4));
        assert_eq!(display.rows.len(), 4);
    }

    #[test]
    fn handover_logical_lines_join_soft_wraps_across_history_and_restore_scroll_position() {
        let mut display = TerminalDisplay::new(13, 3);
        let begin = "<<<AWB_HANDOVER_BEGIN:1234abcd>>>>";
        let end = "<<<AWB_HANDOVER_END:1234abcd>>>>";
        let echo = format!("prompt echo: {begin} and {end} between other text");
        display.process(format!("{echo}\r\n{begin}\r\n你好 next action\r\n{end}").as_bytes());
        display.scroll(2);
        let offset = display.parser.screen().scrollback();
        assert_eq!(offset, 2);
        let logical = display.logical_lines(200);
        assert_eq!(logical, [echo.as_str(), begin, "你好 next action", end]);
        assert_eq!(display.parser.screen().scrollback(), offset);
        assert_eq!(display.logical_lines(0), [end]);
        assert_eq!(display.parser.screen().scrollback(), offset);

        display.process(b"\x1b[?1049h\x1b[Honly alt");
        assert_eq!(display.logical_lines(200), ["only alt", "", ""]);
        assert_eq!(display.parser.screen().scrollback(), 0);
        display.process(b"\x1b[?1049l");
        assert_eq!(display.logical_lines(200), logical);
    }

    fn user_turn(display: &mut TerminalDisplay, prompt: &str) {
        display.process(format!("\x1b[2m›\x1b[22m {prompt}\r\n").as_bytes());
    }

    fn codex_draft(display: &mut TerminalDisplay, draft: &str) {
        display.process(format!("\x1b[1m›\x1b[22m {draft}").as_bytes());
    }

    fn agy_submission(turn: &str, text: &str) -> Submission {
        Submission {
            conversation: "agy-conversation".into(),
            turn: turn.into(),
            text: text.into(),
            truncated: false,
        }
    }

    #[test]
    fn antigravity_uses_confirmed_submissions_and_jumps_to_each_repeated_echo() {
        let mut display = TerminalDisplay::new(40, 16);
        let text = "核对第一行\n再核对第二行";
        let draft = "────────────────\r\n> 核对第一行\r\n  再核对第二行\r\n────────────────\r\n? for shortcuts";
        display.process(draft.as_bytes());
        display.index_turns(false);
        assert_eq!(display.prompt_count(), 0);
        assert!(display.record_antigravity_submission(agy_submission("first", text)));
        assert!(!display.record_antigravity_submission(agy_submission("first", text)));
        display.jump_to_command(1);
        assert!(display.context.as_ref().unwrap().summary_only);

        display.process(b"\x1b[2J\x1b[H");
        let echo = "> /plan 核对第一行\r\n  再核对第二行\r\nQA_OK\r\n";
        for _ in 0..2 {
            display.process(echo.as_bytes());
        }
        display.process(draft.as_bytes());
        assert!(display.record_antigravity_submission(agy_submission("second", text)));
        assert_eq!(display.prompt_count(), 2);
        display.resize(32, 16);
        for (number, line) in [(1, 0), (2, 3)] {
            display.jump_to_command(number);
            assert!(!display.showing_command_context());
            assert_eq!(display.turns.selected, Some(line));
        }

        display.process(b"\x1b[2J\x1b[3J\x1b[H");
        display.process(echo.as_bytes());
        display.jump_to_command(1);
        assert!(display.context.as_ref().unwrap().summary_only);
    }

    #[test]
    fn antigravity_captures_an_alternate_screen_after_the_echo_arrives() {
        let mut display = TerminalDisplay::new(40, 10);
        display.process(b"\x1b[?1049h");
        display.process(
            "────────────────\r\n> test prompt\r\n────────────────\r\n? for shortcuts".as_bytes(),
        );
        display.record_antigravity_submission(agy_submission("1", "test prompt"));
        assert!(display.turns.command(1).unwrap().context.is_none());
        display.process("\x1b[2J\x1b[H> test prompt\r\nQA_OK\r\n────────────────\r\n> \r\n────────────────\r\n? for shortcuts".as_bytes());
        display.index_turns(false);
        display.process(b"\x1b[2J\x1b[Hdifferent frame");
        display.jump_to_command(1);
        assert!(!display.context.as_ref().unwrap().summary_only);
        assert!(display.text().contains("> test prompt\nQA_OK"));
    }

    #[test]
    fn inline_codex_turns_follow_scrollback_and_ignore_unsubmitted_text() {
        let mut display = TerminalDisplay::new(40, 8);
        user_turn(&mut display, "相同问题");
        display.process(b"answer\r\nmore\r\n");
        user_turn(&mut display, "相同问题");
        display.process(
            "plain › quote\r\n\x1b[1m›\x1b[22m draft\r\n\x1b[2m› Input disabled\x1b[22m\r\n"
                .as_bytes(),
        );
        display.index_turns(false);
        assert!(display.turns.lines.is_empty());
        display.index_turns(true);
        let turns = display.turns.lines.clone();
        assert_eq!(turns.keys().copied().collect::<Vec<_>>(), [0, 3]);
        for n in 1..=20 {
            display.process(format!("answer line {n}\r\n").as_bytes());
        }
        display.index_turns(true);
        assert_eq!(display.turns.lines, turns);
        display.jump_to_turn(3, "相同问题");
        let offset = display.parser.screen().scrollback();
        assert!(offset > 0);
        assert!(display.text().starts_with("answer\nmore\n› 相同问题"));
        display.process(b"new output\r\n");
        display.index_turns(true);
        assert!(display.parser.screen().scrollback() > offset);
        assert_eq!(display.turns.selected, Some(3));

        display.process(b"\x1b[?1049h");
        user_turn(&mut display, "alternate input");
        display.index_turns(true);
        assert_eq!(display.turns.lines, turns);
        display.process(b"\x1b[?1049l");
        display.resize(26, 15);
        display.index_turns(true);
        assert_eq!(display.turns.lines, turns);
        display.jump_to_turn(0, "相同问题");
        assert!(display.text().starts_with("› 相同问题"));

        for _ in 0..2_020 {
            display.process(b"another line\r\n");
        }
        display.index_turns(true);
        assert!(display.turns.lines.is_empty());
        assert_eq!(display.turns.selected, None);
        user_turn(&mut display, "cleared next");
        for _ in 0..15 {
            display.process(b"line\r\n");
        }
        display.index_turns(true);
        assert_eq!(display.turns.lines.len(), 1);
        display.process(b"\x1b[3J");
        display.index_turns(true);
        assert!(display.turns.lines.is_empty());
    }

    #[test]
    fn inline_codex_keeps_prompt_numbers_and_jump_targets_when_redrawn_after_resize() {
        let mut display = TerminalDisplay::new(92, 12);
        let prompt =
            "Check the selected terminal and the prompt trail after the sidebar changes width";
        display.process(b"heading\r\n");
        user_turn(&mut display, prompt);
        display.process(b"answer\r\n");
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 1);

        display.resize(44, 12);
        display.process(b"\x1b[H\x1b[J");
        display.process(b"heading\r\n\r\n\r\n");
        user_turn(&mut display, &prompt[..41]);
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 1);

        display.process(b"\x1b[H\x1b[2J\x1b[3J");
        display.index_turns(true);
        display.process(b"heading\r\n\r\n");
        let (first, second) = prompt.split_at(38);
        user_turn(&mut display, first);
        display.process(format!("  {second}\r\nanswer\r\n").as_bytes());
        display.index_turns(true);

        assert_eq!(display.prompt_count(), 1);
        display.jump_to_command(1);
        assert!(!display.showing_command_context());
        assert_eq!(display.turns.selected, Some(2));

        display.scroll(0);
        codex_draft(&mut display, first);
        display.note_codex_submit();
        display.process(b"\r\x1b[K");
        user_turn(&mut display, first);
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 2);
        display.jump_to_command(2);
        assert!(!display.showing_command_context());
        assert_eq!(display.turns.selected, Some(5));

        display.resize(92, 12);
        display.process(b"\x1b[H\x1b[2J\x1b[3Jheading\r\n");
        user_turn(&mut display, prompt);
        display.process(b"answer\r\n");
        user_turn(&mut display, prompt);
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 2);
        for (number, line) in [(1, 1), (2, 3)] {
            display.jump_to_command(number);
            assert!(!display.showing_command_context());
            assert_eq!(display.turns.selected, Some(line));
        }
    }

    #[test]
    fn alternate_empty_enter_does_not_index_prompts_from_scrolled_history() {
        let mut display = TerminalDisplay::new(60, 12);
        display.process(b"\x1b[?1049h");
        user_turn(&mut display, "latest prompt");
        codex_draft(&mut display, "");
        display.index_turns(true);

        display.note_codex_submit();
        display.process(b"\x1b[2J\x1b[H");
        user_turn(&mut display, "older prompt from scrollback");
        display.index_turns(true);

        assert_eq!(display.prompt_count(), 1);
    }

    #[test]
    fn alternate_codex_lists_observed_submissions_once_and_keeps_their_numbers() {
        let mut display = TerminalDisplay::new(60, 12);
        display.process(b"\x1b[?1049h");
        user_turn(&mut display, "first instruction");
        codex_draft(&mut display, "first instruction");
        display.index_turns(true);
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 1);

        display.note_codex_submit();
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 1);
        display.process(b"\x1b[2J\x1b[H");
        user_turn(&mut display, "first instruction");
        display.index_turns(true);
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 2);

        codex_draft(&mut display, "second instruction\r\n  with a second line");
        display.note_codex_submit();
        display.process(b"\x1b[2J\x1b[H");
        user_turn(&mut display, "older prompt uncovered by the redraw");
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 2);
        user_turn(&mut display, "second instruction");
        display.process(b"  with a second line\r\n");
        display.index_turns(true);
        codex_draft(&mut display, "second instruction");
        display.note_codex_submit();
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 3);
        display.process(b"\x1b[2J\x1b[H");
        user_turn(&mut display, "second instruction");
        display.index_turns(true);
        display.process(b"\x1b[?1049l");
        display.index_turns(false);
        assert_eq!(
            display
                .turns
                .commands
                .iter()
                .map(|command| (command.number, command.preview.as_ref()))
                .collect::<Vec<_>>(),
            [
                (1, "first instruction"),
                (2, "first instruction"),
                (3, "second instruction"),
                (4, "second instruction"),
            ],
        );
    }

    #[test]
    fn turn_jump_checks_preview_and_supports_a_one_row_terminal() {
        let mut display = TerminalDisplay::new(40, 1);
        user_turn(&mut display, "current prompt");
        display.index_turns(true);
        display.jump_to_turn(0, "stale popup prompt");
        assert_eq!(display.parser.screen().scrollback(), 0);
        assert_eq!(display.turns.selected, None);
        display.jump_to_turn(0, "current prompt");
        assert_eq!(display.turns.selected, Some(0));
        assert_eq!(display.text(), "› current prompt");
    }

    #[test]
    fn numbered_commands_jump_to_their_own_prompts() {
        fn view(display: &TerminalDisplay, _: &mut rune::Cx<TerminalDisplay>) -> El {
            terminal_view(
                display,
                1,
                |_, _| {},
                TerminalDisplay::resize,
                TerminalDisplay::scroll,
                |display| Some(display),
            )
        }
        let mut display = TerminalDisplay::new(40, 8);
        user_turn(&mut display, "first question");
        user_turn(&mut display, "adjacent question");
        for _ in 0..20 {
            display.process(b"answer\r\n");
        }
        user_turn(&mut display, "second question");
        for _ in 0..20 {
            display.process(b"latest\r\n");
        }
        display.index_turns(true);
        display.refresh();
        let mut runtime = rune::Runtime::new(display, view, (650.0, 380.0), rune::Env::default());
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        let ([x, y, w, h], _) = runtime.presented("terminal-command-1-3").unwrap();
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);
        assert_eq!(runtime.state.turns.selected, Some(22));
        assert!(runtime.state.text().contains("› second question"));

        let ([x, y, w, h], _) = runtime.presented("terminal-command-1-1").unwrap();
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);
        assert_eq!(runtime.state.turns.selected, Some(0));
        assert!(runtime.state.text().starts_with("› first question"));
        assert!(runtime.presented("terminal-turn-highlight").is_some());
    }

    #[test]
    fn alternate_command_click_reveals_saved_context_without_input_to_codex() {
        fn view(display: &TerminalDisplay, _: &mut rune::Cx<TerminalDisplay>) -> El {
            terminal_view(
                display,
                1,
                |_, _| panic!("context navigation must stay local"),
                TerminalDisplay::resize,
                TerminalDisplay::scroll,
                |display| Some(display),
            )
        }

        let mut display = TerminalDisplay::new(60, 10);
        display.process(b"\x1b[?1049hheading\r\nprior output\r\n\r\n");
        user_turn(&mut display, "first command");
        display.process(b"first answer\r\n");
        display.index_turns(true);
        codex_draft(&mut display, "second command");
        display.note_codex_submit();
        display.process(b"\x1b[2J\x1b[H");
        user_turn(&mut display, "second command");
        display.process(b"new live output\r\n");
        display.index_turns(true);
        display.refresh();
        let mut runtime = rune::Runtime::new(display, view, (650.0, 380.0), rune::Env::default());
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        let ([x, y, w, h], _) = runtime.presented("terminal-command-1-1").unwrap();
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);

        assert_eq!(runtime.state.turns.selected_command, Some(1));
        assert!(
            runtime
                .state
                .text()
                .contains("› first command\nfirst answer")
        );
        assert!(runtime.presented("terminal-turn-highlight").is_some());
        assert!(runtime.state.live_screen().contains("new live output"));
        runtime.state.process(b"later live output\r\n");
        runtime.state.refresh();
        assert!(runtime.state.text().contains("first answer"));
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.showing_command_context());
        assert!(runtime.state.text().contains("later live output"));

        runtime.state.turns.frames.clear();
        runtime.state.jump_to_command(1);
        assert!(runtime.state.context.as_ref().unwrap().summary_only);
        assert!(runtime.state.text().contains("first command"));
        assert!(!runtime.state.text().contains("first answer"));
    }

    #[test]
    fn scrolling_works_through_wheel_and_draggable_position_badge() {
        fn view(display: &TerminalDisplay, _: &mut rune::Cx<TerminalDisplay>) -> El {
            col().w_full().h_full().child(terminal_view(
                display,
                1,
                |_, _| {},
                TerminalDisplay::resize,
                TerminalDisplay::scroll,
                |display| Some(display),
            ))
        }

        let mut display = TerminalDisplay::new(40, 8);
        for line in 1..=45 {
            display.process(format!("line {line:02}\r\n").as_bytes());
        }
        display.refresh();
        let mut runtime = rune::Runtime::new(display, view, (650.0, 220.0), rune::Env::default());
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }

        let ([x, y, w, h], _) = runtime.presented("terminal-1").unwrap();
        assert!(w > 300.0 && h > 150.0);
        let live = runtime.state.text();
        assert!(live.contains("line 45"));

        // Wheel up scrolls into history and moves the position badge upward.
        let ([_, badge_bottom_y, _, _], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        runtime.wheel_event(WheelEvent::new(0.0, 60.0).at(x + 15.0, y + 15.0));
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.text().contains("line 45"));
        let ([_, badge_mid_y, _, _], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        assert!(badge_mid_y < badge_bottom_y);

        let history = runtime.state.text();
        runtime.state.process(b"line 46\r\n");
        runtime.state.refresh();
        assert_eq!(runtime.state.text(), history);

        // Dragging the floating position badge all the way to the top reveals line 01.
        let ([bx, by, bw, bh], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        let ([_, track_y, _, track_h], _) = runtime.presented("terminal-scrollbar-1").unwrap();
        let (cx, cy) = (bx + bw * 0.5, by + bh * 0.5);
        runtime.pointer_down(cx, cy);
        runtime.pointer_move(cx, track_y);
        runtime.pointer_up(cx, track_y);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.text().starts_with("line 01"));

        // Dragging the position badge back down returns to the latest output.
        let ([bx, by, bw, bh], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        let (cx, cy) = (bx + bw * 0.5, by + bh * 0.5);
        runtime.pointer_down(cx, cy);
        runtime.pointer_move(cx, track_y + track_h);
        runtime.pointer_up(cx, track_y + track_h);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.text().contains("line 46"));

        runtime.update(|display, tx| {
            display.process(b"\x1b[?1049h");
            user_turn(display, "alternate instruction");
            display.index_turns(true);
            display.refresh();
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
        assert_eq!(runtime.state.parser.screen().scrollback_len(), 0);
        assert!(runtime.presented("terminal-scroll-badge-1").is_some());
        assert!(runtime.presented("terminal-command-1-1").is_some());
    }

    #[test]
    fn alt_screen_badge_follows_wheel_and_drags_to_send_wheel_events() {
        struct AltState {
            display: TerminalDisplay,
            sent: Vec<Vec<u8>>,
        }
        fn view(state: &AltState, _: &mut rune::Cx<AltState>) -> El {
            col().w_full().h_full().child(terminal_view(
                &state.display,
                1,
                |s: &mut AltState, bytes| s.sent.push(bytes),
                |s: &mut AltState, cols, rows| s.display.resize(cols, rows),
                |s: &mut AltState, lines| s.display.scroll(lines),
                |s: &mut AltState| Some(&mut s.display),
            ))
        }
        let mut display = TerminalDisplay::new(40, 8);
        display.process(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
        display.refresh();
        let state = AltState {
            display,
            sent: Vec::new(),
        };
        let mut runtime = rune::Runtime::new(state, view, (650.0, 220.0), rune::Env::default());
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }

        let ([tx, ty, _, _], _) = runtime.presented("terminal-1").unwrap();
        let ([_, bottom_y, _, _], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        runtime.wheel_event(WheelEvent::new(0.0, 120.0).at(tx + 20.0, ty + 20.0));
        runtime.frame(1.0 / 60.0);
        let ([_, after_wheel_y, _, _], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        assert!(after_wheel_y < bottom_y);
        assert!(!runtime.state.sent.is_empty());

        runtime.state.sent.clear();
        let ([bx, by, bw, bh], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        let ([_, track_y, _, _], _) = runtime.presented("terminal-scrollbar-1").unwrap();
        let (cx, cy) = (bx + bw * 0.5, by + bh * 0.5);
        runtime.pointer_down(cx, cy);
        runtime.pointer_move(cx, track_y);
        runtime.pointer_up(cx, track_y);
        runtime.frame(1.0 / 60.0);
        assert!(
            runtime
                .state
                .sent
                .iter()
                .any(|b| b.windows(5).any(|w| w == b"\x1b[<64"))
        );

        // When older history content arrives after scrolling near the top, the estimated
        // history depth expands and the badge repositions downward to leave room to load more.
        let ([_, top_badge_y, _, _], _) = runtime.presented("terminal-scroll-badge-1").unwrap();
        let previous_extent = runtime.state.display.alt_scroll.effective_extent();
        runtime.update(|state, tx| {
            state.display.process(b"\x1b[2J\x1b[Holder history line");
            state.display.refresh();
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
        let ([_, adjusted_badge_y, _, _], _) =
            runtime.presented("terminal-scroll-badge-1").unwrap();
        assert!(runtime.state.display.alt_scroll.effective_extent() > previous_extent);
        assert!(adjusted_badge_y > top_badge_y);
    }

    #[test]
    fn exited_terminal_releases_scrollback_and_frames_but_keeps_output_and_summaries() {
        let mut display = TerminalDisplay::new(40, 8);
        user_turn(&mut display, "older");
        for _ in 0..2_100 {
            display.process(b"output\r\n");
        }
        user_turn(&mut display, "newer");
        display.process("最终输出 🦀".as_bytes());
        display.index_turns(true);
        // Add an alternate-style snapshot to exercise reclamation of both types of history.
        display.turns.capture(display.parser.screen());
        display.refresh();
        let final_output = display.text();
        display.scroll(50);
        assert_eq!(display.parser.screen().scrollback_len(), 2_000);
        assert!(!display.turns.frames.is_empty());

        display.preserve_final_screen();
        display.refresh();
        assert_eq!(display.text(), final_output);
        assert_eq!(display.parser.screen().scrollback_capacity(), 0);
        assert!(display.turns.frames.is_empty());
        assert_eq!(display.turns.commands[0].preview.as_ref(), "newer");
        display.jump_to_command(1);
        assert!(!display.showing_command_context());

        let mut alternate = TerminalDisplay::new(40, 8);
        alternate.process(b"\x1b[?1049h");
        user_turn(&mut alternate, "fullscreen");
        alternate.index_turns(true);
        let output = alternate.text();
        assert_eq!(alternate.turns.frames.len(), 1);
        alternate.preserve_final_screen();
        alternate.refresh();
        assert_eq!(alternate.text(), output);
        assert!(alternate.turns.frames.is_empty());
        alternate.jump_to_command(1);
        assert!(alternate.showing_command_context());
        assert!(alternate.context.as_ref().unwrap().summary_only);
    }

    #[test]
    fn alternate_screen_wheel_uses_requested_mouse_protocol() {
        let mut display = TerminalDisplay::new(40, 8);
        let event = WheelEvent::new(0.0, 60.0).at(21.0, 31.0);
        assert!(alternate_screen_wheel(display.parser.screen(), event, 8.0).is_none());
        display.process(b"\x1b[?1049h");
        assert!(alternate_screen_wheel(display.parser.screen(), event, 8.0).is_none());
        display.process(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(
            alternate_screen_wheel(display.parser.screen(), event, 8.0).unwrap(),
            b"\x1b[<64;3;2M"
        );
        display.process(b"\x1b[?1006l");
        assert_eq!(
            alternate_screen_wheel(
                display.parser.screen(),
                WheelEvent::new(0.0, -60.0).at(21.0, 31.0),
                8.0,
            )
            .unwrap(),
            b"\x1b[Ma#\x22"
        );
    }

    #[test]
    fn terminal_link_double_click_opens_targets_without_taking_over_drag_selection() {
        let mut display = TerminalDisplay::new(40, 4);
        display.process("产物 workflow/02-选题.md:34\r\n网址 https://google.com".as_bytes());
        display.refresh();
        let mut runtime = rune::Runtime::new(
            (display, Vec::new()),
            |state: &(TerminalDisplay, Vec<LinkTarget>), _| {
                terminal_view_with_outline(
                    &state.0,
                    (1, false),
                    |_, _| {},
                    |_, _, _| {},
                    |_, _| {},
                    |state: &mut (TerminalDisplay, Vec<LinkTarget>)| Some(&mut state.0),
                    |state, target, _| state.1.push(target),
                )
            },
            (480.0, 120.0),
            rune::Env::new(true, 1.0),
        );
        runtime.frame(0.0);
        let ([x, y, _, _], _) = runtime.presented("terminal-link-5").unwrap();
        let path = (x + 5.0, y - 8.0);
        let click = |runtime: &mut rune::Runtime<(TerminalDisplay, Vec<LinkTarget>)>, (x, y)| {
            runtime.pointer_move(x, y);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.08);
        };
        click(&mut runtime, path);
        assert!(runtime.state.1.is_empty());
        click(&mut runtime, path);
        assert_eq!(
            runtime.state.1,
            [LinkTarget::Local("workflow/02-选题.md".into())]
        );

        let ([x, y, _, _], _) = runtime.presented("terminal-link-45").unwrap();
        let website = (x + 6.0, y - 8.0);
        click(&mut runtime, website);
        click(&mut runtime, website);
        assert_eq!(
            runtime.state.1[1],
            LinkTarget::Web("https://google.com".into())
        );

        runtime.pointer_move(path.0, path.1);
        runtime.pointer_down(path.0, path.1);
        runtime.pointer_move(path.0 + 70.0, path.1);
        runtime.pointer_up(path.0 + 70.0, path.1);
        runtime.frame(0.08);
        assert!(runtime.state.0.has_selection());
        assert_eq!(runtime.state.1.len(), 2);
    }

    #[test]
    fn selection_copies_wide_characters_and_joins_soft_wrapped_rows() {
        let mut display = TerminalDisplay::new(5, 3);
        display.process("ab你Cxy\r\ndone".as_bytes());
        display.refresh();

        assert_eq!(display.selection_point(27.0, 2.0, 10.0), (0, 2));
        assert_eq!(display.selection_point(31.0, 2.0, 10.0), (0, 4));
        display.selection = Some(Selection {
            anchor: (2, 2),
            end: (0, 2),
        });
        assert_eq!(display.selected_text().as_deref(), Some("你Cxy\ndo"));
        assert!(display.has_selection());

        display.selection = Some(Selection {
            anchor: (1, 4),
            end: (1, 4),
        });
        assert_eq!(display.selected_text(), None);
        assert!(!display.has_selection());
    }

    #[test]
    fn selection_survives_output_elsewhere_and_clears_when_text_is_replaced() {
        let mut display = TerminalDisplay::new(12, 3);
        display.process(b"first\r\nsecond");
        display.refresh();
        display.selection = Some(Selection {
            anchor: (0, 1),
            end: (0, 4),
        });

        display.process(b"\x1b[2;1HX");
        display.refresh();
        assert_eq!(display.selected_text().as_deref(), Some("irs"));

        display.process(b"\x1b[1;2HB");
        display.refresh();
        assert_eq!(display.selected_text(), None);
    }

    #[test]
    fn ctrl_shift_c_copies_the_current_viewport_or_selection_without_sending_input() {
        let mut display = TerminalDisplay::new(20, 2);
        display.process("first\r\n第二行\r\nthird".as_bytes());
        display.refresh();
        let clipboard = rune::clipboard::memory();
        let mut runtime = rune::Runtime::new(
            display,
            |display: &TerminalDisplay, _| {
                terminal_view(
                    display,
                    1,
                    |_, _| panic!("copy must not send terminal input"),
                    |_, _, _| {},
                    |_, _| {},
                    |d| Some(d),
                )
            },
            (400.0, 160.0),
            rune::Env::new(true, 1.0),
        );
        runtime.use_clipboard(&clipboard);
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.focus(terminal_key(1), false));
        let copy = || KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
        };
        runtime.frame(0.1);
        runtime.key(copy());
        runtime.frame(0.2);
        assert_eq!(clipboard.text().unwrap().as_str(), "第二行\nthird");

        runtime.update(|d, _| d.scroll(1));
        runtime.frame(0.3);
        runtime.key(copy());
        runtime.frame(0.4);
        assert_eq!(clipboard.text().unwrap().as_str(), "first\n第二行");

        runtime.update(|d, _| {
            d.selection = Some(Selection {
                anchor: (0, 1),
                end: (0, 4),
            });
        });
        runtime.key(copy());
        runtime.frame(0.5);
        assert_eq!(clipboard.text().unwrap().as_str(), "irs");
    }

    #[test]
    fn dragging_copies_the_selection_and_ctrl_c_interrupts_without_one() {
        let mut display = TerminalDisplay::new(12, 2);
        display.process("A你BCDE".as_bytes());
        display.refresh();
        let clipboard = rune::clipboard::memory();
        let mut runtime = rune::Runtime::new(
            (display, Vec::new()),
            |state: &(TerminalDisplay, Vec<u8>), _| {
                terminal_view(
                    &state.0,
                    1,
                    |state: &mut (TerminalDisplay, Vec<u8>), bytes| state.1.extend(bytes),
                    |_, _, _| {},
                    |_, _| {},
                    |state| Some(&mut state.0),
                )
            },
            (400.0, 160.0),
            rune::Env::new(true, 1.0),
        );
        runtime.use_clipboard(&clipboard);
        runtime.frame(0.0);
        let [x, y, _, _] = runtime.presented("terminal-1").unwrap().0;
        let cell_width = (rune::text::advance("MMMM", FONT) / 4.0).max(1.0);
        let (start, end, y) = (x + cell_width, x + 4.0 * cell_width, y + 5.0);
        let ctrl_c = || KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                ctrl: true,
                cmd: true,
                ..Mods::default()
            },
        };

        runtime.pointer_down(start, y);
        runtime.pointer_move(end, y);
        runtime.pointer_up(end, y);
        runtime.frame(0.1);
        runtime.key(ctrl_c());
        runtime.frame(0.2);
        assert_eq!(clipboard.text().unwrap().as_str(), "你B");
        runtime.update(|state, _| assert!(state.1.is_empty()));

        runtime.pointer_down(start, y);
        runtime.pointer_up(start, y);
        runtime.frame(0.3);
        runtime.key(ctrl_c());
        runtime.frame(0.4);
        runtime.update(|state, _| assert_eq!(state.1, b"\x03"));
        assert_eq!(clipboard.text().unwrap().as_str(), "你B");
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

    #[test]
    fn drag_selection_auto_scrolls_up_and_down_across_screens_and_copies_full_range() {
        fn view(display: &TerminalDisplay, _: &mut rune::Cx<TerminalDisplay>) -> El {
            col().w_full().h_full().child(terminal_view(
                display,
                1,
                |_, _| {},
                TerminalDisplay::resize,
                TerminalDisplay::scroll,
                |display| Some(display),
            ))
        }

        let mut display = TerminalDisplay::new(40, 8);
        for line in 1..=60 {
            display.process(format!("line {line:02}\r\n").as_bytes());
        }
        display.refresh();

        let clipboard = rune::clipboard::memory();
        let mut runtime =
            rune::Runtime::new(display, view, (650.0, 220.0), rune::Env::new(true, 1.0));
        runtime.use_clipboard(&clipboard);
        runtime.poll = Some(|display: &mut TerminalDisplay, now, tx| {
            let (scrolled, keep) = display.poll_selection_scroll(now);
            if keep {
                tx.wake_after(Duration::from_millis(SELECTION_AUTOSCROLL_INTERVAL_MS));
            }
            scrolled
        });
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }

        let ([x, y, _, h], _) = runtime.presented("terminal-1").unwrap();
        let cell_width = (rune::text::advance("MMMM", FONT) / 4.0).max(1.0);
        assert_eq!(runtime.state.parser.screen().scrollback(), 0);

        // Start selecting near the bottom and drag past the top edge, then hold pointer steady.
        let start_x = x + 7.0 * cell_width;
        let start_y = y + h - ROW_HEIGHT * 1.5;
        runtime.pointer_down(start_x, start_y);
        runtime.pointer_move(x + 2.0 * cell_width, y - 40.0);
        for _ in 0..45 {
            runtime.frame(1.0 / 60.0);
        }
        let scrolled_up = runtime.state.parser.screen().scrollback();
        assert!(
            scrolled_up >= 15,
            "expected upward auto-scroll, got {scrolled_up}"
        );

        // Returning the pointer inside the viewport stops auto-scroll on subsequent frames.
        let inside_y = y + ROW_HEIGHT * 1.5;
        runtime.pointer_move(x + 2.0 * cell_width, inside_y);
        runtime.frame(1.0 / 60.0);
        let settled_up = runtime.state.parser.screen().scrollback();
        for _ in 0..15 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.parser.screen().scrollback(), settled_up);

        runtime.pointer_up(x + 2.0 * cell_width, inside_y);
        runtime.frame(1.0 / 60.0);

        // Copy via Ctrl+C should include lines across multiple screens, not just the visible viewport.
        let ctrl_c = KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                ctrl: true,
                cmd: true,
                ..Mods::default()
            },
        };
        runtime.key(ctrl_c);
        runtime.frame(1.0 / 60.0);
        let copied = clipboard.text().expect("copied cross-screen selection");
        let copied_lines: Vec<&str> = copied.lines().collect();
        let visible_rows = usize::from(runtime.state.parser.screen().size().0.get());
        assert!(
            copied_lines.len() > visible_rows + 5,
            "expected selection spanning more than one screen ({visible_rows} rows), got {} lines",
            copied_lines.len()
        );
        assert!(copied.contains("line 59") || copied.contains("line 60"));
        assert_eq!(runtime.state.parser.screen().scrollback(), settled_up);

        // Dragging from the top of history past the bottom edge auto-scrolls downward.
        runtime.state.scroll(i32::MAX);
        runtime.frame(1.0 / 60.0);
        let at_top = runtime.state.parser.screen().scrollback();
        assert!(at_top > 30);

        runtime.pointer_down(x + cell_width, y + 4.0);
        runtime.pointer_move(x + 6.0 * cell_width, y + h + 45.0);
        for _ in 0..45 {
            runtime.frame(1.0 / 60.0);
        }
        let after_down = runtime.state.parser.screen().scrollback();
        assert!(
            after_down + 15 <= at_top,
            "expected downward auto-scroll from {at_top}, got {after_down}"
        );
        runtime.pointer_up(x + 6.0 * cell_width, y + h + 45.0);
        runtime.frame(1.0 / 60.0);

        let down_selected = runtime
            .state
            .selected_text()
            .expect("downward cross-screen selection");
        assert!(down_selected.contains("ine 01"));
        assert!(down_selected.lines().count() > visible_rows + 5);
        assert_eq!(runtime.state.parser.screen().scrollback(), after_down);
    }

    #[test]
    fn cross_screen_selection_joins_soft_wraps_and_survives_scroll_and_eviction() {
        let mut display = TerminalDisplay::new(8, 3);
        display.process("alpha你beta\r\nsecond\r\nthird\r\nfourth\r\nfifth".as_bytes());
        display.refresh();

        // Lines: 0="alpha你b" (wrapped), 1="eta", 2="second", 3="third", 4="fourth", 5="fifth"
        display.selection = Some(Selection {
            anchor: (0, 5),
            end: (5, 3),
        });
        assert_eq!(
            display.selected_text().as_deref(),
            Some("你beta\nsecond\nthird\nfourth\nfif")
        );

        // Scrolling keeps the selection intact and preserves the scroll offset after reading text.
        display.scroll(2);
        assert_eq!(display.parser.screen().scrollback(), 2);
        assert_eq!(
            display.selected_text().as_deref(),
            Some("你beta\nsecond\nthird\nfourth\nfif")
        );
        assert_eq!(display.parser.screen().scrollback(), 2);

        // Evicting scrollback history past the selection clears it cleanly without panicking.
        for _ in 0..2_020 {
            display.process(b"overflow\r\n");
        }
        display.refresh();
        assert!(!display.has_selection());
        assert_eq!(display.selected_text(), None);

        // Alternate screen has no scrollback and must not auto-scroll on edge drag.
        display.process(b"\x1b[?1049h\x1b[Halt screen");
        display.refresh();
        display.selection = Some(Selection {
            anchor: (0, 0),
            end: (0, 3),
        });
        display.selection_drag = Some(SelectionDrag {
            x: 10.0,
            y: -30.0,
            height: 57.0,
            cell_width: 8.0,
            last_tick: None,
            last_direction: 1,
            accumulator: 0.9,
        });
        assert_eq!(display.poll_selection_scroll(1.0), (false, false));
    }

    #[test]
    fn watch_snippet_skips_noise_and_truncates_utf8_lines() {
        let mut display = TerminalDisplay::new(120, 12);
        assert!(!display.refresh_watch_preview());
        assert_eq!(display.watch_preview(), "");

        let long_cn = "正在核对精细项目树和并行监看卡片在窄窗口与宽窗口下的完整字符截断逻辑以及真实输出渲染效果验证信息尾部内容继续拉长确保超过七十二个中文字符边界并且再补充一段确认超出上限";
        display.process(
            format!(
                "older line\r\nfirst kept\r\nsecond kept\r\n{long_cn}\r\n────────────────────\r\n❯\r\n? for shortcuts\r\n"
            )
            .as_bytes(),
        );
        assert!(display.refresh_watch_preview());
        assert!(!display.refresh_watch_preview());
        let lines: Vec<&str> = display.watch_preview().lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "first kept");
        assert_eq!(lines[1], "second kept");
        assert!(lines[2].ends_with('…'));
        assert_eq!(lines[2].chars().count(), WATCH_SNIPPET_LINE_CHARS + 1);
    }

    #[test]
    fn inline_replay_escape_returns_to_live_without_sending_esc_to_pty() {
        struct LocalState {
            display: TerminalDisplay,
            sent: Vec<Vec<u8>>,
        }
        fn view(state: &LocalState, _: &mut rune::Cx<LocalState>) -> El {
            terminal_view_with_trail_layout(
                &state.display,
                (1, true, TrailLayout::Side),
                |s: &mut LocalState, bytes| s.sent.push(bytes),
                |s: &mut LocalState, cols, rows| s.display.resize(cols, rows),
                |s: &mut LocalState, lines| s.display.scroll(lines),
                |s: &mut LocalState| Some(&mut s.display),
                |_, _, _| {},
            )
        }

        let mut display = TerminalDisplay::new(60, 10);
        user_turn(&mut display, "first inline prompt");
        for _ in 0..16 {
            display.process(b"output line\r\n");
        }
        user_turn(&mut display, "latest inline prompt");
        display.process(b"live bottom\r\n");
        display.index_turns(true);
        display.refresh();

        let mut runtime = rune::Runtime::new(
            LocalState {
                display,
                sent: Vec::new(),
            },
            view,
            (720.0, 380.0),
            rune::Env::default(),
        );
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        let ([x, y, w, h], _) = runtime.presented("terminal-command-1-1").unwrap();
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);

        assert!(runtime.state.display.is_replaying());
        assert!(runtime.presented("terminal-return-live-float-1").is_some());

        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(1.0 / 60.0);

        assert!(runtime.state.sent.is_empty());
        assert!(!runtime.state.display.is_replaying());
        assert_eq!(runtime.state.display.turns.selected, None);
        assert!(runtime.presented("terminal-return-live-float-1").is_none());
    }

    #[test]
    fn bottom_trail_layout_renders_horizontal_cards_and_jumps() {
        fn view(display: &TerminalDisplay, _: &mut rune::Cx<TerminalDisplay>) -> El {
            terminal_view_with_trail_layout(
                display,
                (1, true, TrailLayout::Bottom),
                |_, _| {},
                TerminalDisplay::resize,
                TerminalDisplay::scroll,
                |display| Some(display),
                |_, _, _| {},
            )
        }

        let mut display = TerminalDisplay::new(60, 10);
        user_turn(&mut display, "prompt one in bottom strip");
        for _ in 0..14 {
            display.process(b"log\r\n");
        }
        user_turn(&mut display, "prompt two in bottom strip");
        display.index_turns(true);
        display.refresh();

        let mut runtime = rune::Runtime::new(display, view, (720.0, 360.0), rune::Env::default());
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        let ([_, grid_y, _, grid_h], _) = runtime.presented("terminal-1").unwrap();
        let ([_, strip_y, _, strip_h], _) = runtime.presented("terminal-commands-1").unwrap();
        assert!(strip_y >= grid_y + grid_h - 1.0);
        assert!((strip_h - BOTTOM_TRAIL_HEIGHT).abs() < 1.0);

        let ([x, y, w, h], _) = runtime.presented("terminal-command-1-1").unwrap();
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.is_replaying());
        assert!(runtime.presented("terminal-live-1").is_some());

        let ([lx, ly, lw, lh], _) = runtime.presented("terminal-live-1").unwrap();
        runtime.pointer_down(lx + lw / 2.0, ly + lh / 2.0);
        runtime.pointer_up(lx + lw / 2.0, ly + lh / 2.0);
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.is_replaying());
    }

    #[test]
    fn short_inline_replay_clears_on_typing_and_scroll_to_bottom() {
        struct LocalState {
            display: TerminalDisplay,
            sent: Vec<Vec<u8>>,
        }
        fn view(state: &LocalState, _: &mut rune::Cx<LocalState>) -> El {
            terminal_view_with_trail_layout(
                &state.display,
                (1, true, TrailLayout::Side),
                |s: &mut LocalState, bytes| s.sent.push(bytes),
                |s: &mut LocalState, cols, rows| s.display.resize(cols, rows),
                |s: &mut LocalState, lines| s.display.scroll(lines),
                |s: &mut LocalState| Some(&mut s.display),
                |_, _, _| {},
            )
        }

        // Short session where prompt 1 is already visible at scrollback == 0.
        let mut display = TerminalDisplay::new(60, 12);
        user_turn(&mut display, "short prompt");
        display.process(b"short answer\r\n");
        display.index_turns(true);
        display.refresh();

        let mut runtime = rune::Runtime::new(
            LocalState {
                display,
                sent: Vec::new(),
            },
            view,
            (720.0, 380.0),
            rune::Env::default(),
        );
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        let ([x, y, w, h], _) = runtime.presented("terminal-command-1-1").unwrap();
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.display.is_replaying());

        // Typing a character exits replay even when scrollback == 0.
        runtime.key(KeyEvent {
            key: Key::Text("a".to_string()),
            mods: Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(!runtime.state.display.is_replaying());
        assert_eq!(runtime.state.sent, vec![b"a".to_vec()]);

        // Subsequent Esc passes through to PTY instead of being swallowed.
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert_eq!(runtime.state.sent, vec![b"a".to_vec(), vec![0x1b]]);

        // Scrolling back to bottom clears replay state as well.
        for _ in 0..16 {
            runtime.state.display.process(b"more output\r\n");
        }
        runtime.state.display.refresh();
        runtime.state.display.jump_to_command(1);
        assert!(runtime.state.display.is_replaying());
        runtime.state.display.scroll(-100);
        assert!(!runtime.state.display.is_replaying());
    }

    #[test]
    fn watch_preview_reads_live_bottom_even_when_scrolled_back() {
        let mut display = TerminalDisplay::new(80, 6);
        for i in 1..=12 {
            display.process(format!("line {i}\r\n").as_bytes());
        }
        display.process(b"Allow running cargo test --locked?\r\n");
        display.scroll(6);
        let saved = display.parser.screen().scrollback();
        assert!(saved > 0);

        assert!(display.refresh_watch_preview());
        assert!(
            display
                .watch_preview()
                .contains("Allow running cargo test --locked?")
        );
        assert_eq!(display.parser.screen().scrollback(), saved);
    }
}
