use std::time::{Duration, Instant};

use agent_workbench::prompt_trail::Submission;

use crate::agent_status::{antigravity_divider, antigravity_ready_footer};

pub(super) struct Prompt {
    pub conversation: String,
    pub turn: String,
    text: String,
    truncated: bool,
    pub capture_until: Instant,
}

impl Prompt {
    pub fn new(submission: Submission) -> Self {
        Self {
            conversation: submission.conversation,
            turn: submission.turn,
            text: compact(&submission.text),
            truncated: submission.truncated,
            capture_until: Instant::now() + Duration::from_secs(3),
        }
    }

    pub fn same_text(&self, other: &Self) -> bool {
        self.text == other.text && self.truncated == other.truncated
    }
}

pub(super) struct Transcript {
    first_line: usize,
    lines: Vec<String>,
    end: usize,
}

impl Transcript {
    pub fn read(screen: &mut vt100::Screen, oldest: usize) -> Self {
        let (rows, cols) = screen.size();
        let rows = usize::from(rows.get());
        let old_offset = screen.scrollback();
        let mut history = screen.scrollback_len();
        let mut lines = Vec::with_capacity(history + rows);
        while history != 0 {
            screen.set_scrollback(history);
            let count = history.min(rows);
            lines.extend(screen.rows(0, cols.get()).take(count));
            history -= count;
        }
        let live_start = lines.len();
        screen.set_scrollback(0);
        lines.extend(screen.rows(0, cols.get()));
        screen.set_scrollback(old_offset);

        // The current composer uses the same '> ' prefix. Its bottom divider
        // sits immediately above the shortcut/mode footer, including while working.
        let live = &lines[live_start..];
        let mut nonblank = live
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, line)| !line.trim().is_empty());
        let composer = nonblank.next().and_then(|(_, footer)| {
            let footer = footer.trim();
            if !antigravity_ready_footer(footer) && !footer.starts_with("esc to cancel") {
                return None;
            }
            let (bottom, line) = nonblank.next()?;
            antigravity_divider(line).then_some(())?;
            live[..bottom]
                .iter()
                .rposition(|line| antigravity_divider(line))
        });
        let end = composer.map_or(lines.len(), |row| live_start + row);
        Self {
            first_line: oldest,
            lines,
            end,
        }
    }

    pub fn find(&self, prompt: &Prompt, ordinal: usize, recorded: usize) -> Option<usize> {
        if prompt.truncated || prompt.text.is_empty() {
            return None;
        }
        let mut matches = self.lines[..self.end]
            .iter()
            .enumerate()
            .filter_map(|(row, line)| {
                let first = line.strip_prefix("> ")?;
                let following = &self.lines[row + 1..self.end];
                matches_echo(&prompt.text, first, following).then_some(self.first_line + row)
            });
        let target = matches.nth(ordinal)?;
        // A missing or extra identical echo makes an ordinal unsafe, for example
        // when the CLI has resumed older history or part of it has scrolled away.
        (matches.count() == recorded - ordinal - 1).then_some(target)
    }
}

fn matches_echo(expected: &str, first: &str, following: &[String]) -> bool {
    let without_plan = first.strip_prefix("/plan ");
    [Some(first), without_plan]
        .into_iter()
        .flatten()
        .any(|first| {
            let mut remaining = expected;
            for line in std::iter::once(first)
                .chain(following.iter().map(String::as_str))
                .take(64)
            {
                if line.starts_with("> ") || antigravity_divider(line) {
                    return false;
                }
                let line = compact(line);
                let Some(rest) = remaining.strip_prefix(&line) else {
                    return false;
                };
                if rest.is_empty() {
                    return true;
                }
                remaining = rest;
            }
            false
        })
}

fn compact(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace() && !ch.is_control())
        .collect()
}
