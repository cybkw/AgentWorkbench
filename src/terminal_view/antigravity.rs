use std::time::{Duration, Instant};

use awok::prompt_trail::Submission;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(text: &str, truncated: bool) -> Prompt {
        Prompt::new(Submission {
            conversation: "conv-1".into(),
            turn: "turn-1".into(),
            text: text.into(),
            truncated,
        })
    }

    #[test]
    fn matches_echo_handles_plan_prefix_wrapping_whitespace_and_boundaries() {
        assert!(matches_echo(
            &compact("fix the parser"),
            "fix the parser",
            &[]
        ));
        assert!(matches_echo(
            &compact("design the architecture"),
            "/plan design the architecture",
            &[]
        ));
        assert!(matches_echo(
            &compact("/plan keep literal prefix"),
            "/plan keep literal prefix",
            &[]
        ));
        assert!(matches_echo(
            &compact("please inspect the failing tests carefully"),
            "please inspect the ",
            &[
                "  failing   tests".into(),
                "\tcarefully  ".into(),
                "Assistant reply".into(),
            ]
        ));
        assert!(matches_echo(
            &compact("a   b\tc\nd"),
            "a b",
            &[" c   d ".into()]
        ));

        // Reject if a new prompt marker or divider interrupts before completion.
        assert!(!matches_echo(
            &compact("hello world"),
            "hello",
            &["> world".into()]
        ));
        assert!(!matches_echo(&compact("> hello"), "> hello", &[]));
        assert!(!matches_echo(
            &compact("hello world"),
            "hello",
            &["────────".into(), "world".into()]
        ));
        assert!(!matches_echo(
            &compact("hello──world"),
            "hello",
            &["──world".into()]
        ));
    }

    #[test]
    fn transcript_read_excludes_live_composer_and_keeps_earlier_lines() {
        for footer in [
            "? for shortcuts   auto · Gemini 4 Neon · high",
            "esc to cancel   auto · Gemini 4 Neon · high",
        ] {
            let mut parser = vt100::Parser::new(10.try_into().unwrap(), 60.try_into().unwrap(), 50);
            let frame = format!(
                "> earlier prompt\r\nAssistant answer\r\n────────────────\r\n> earlier prompt\r\n────────────────\r\n{footer}"
            );
            parser.process(frame.as_bytes());

            let transcript = Transcript::read(parser.screen_mut(), 20);
            assert_eq!(transcript.end, 2);
            assert_eq!(
                transcript.lines[..transcript.end],
                ["> earlier prompt", "Assistant answer"]
            );
            assert_eq!(
                transcript.find(&prompt("earlier prompt", false), 0, 1),
                Some(20)
            );
        }

        // Scrollback rows are preserved ahead of live rows, and the viewer scrollback offset is restored.
        let mut parser = vt100::Parser::new(6.try_into().unwrap(), 60.try_into().unwrap(), 50);
        let frame = concat!(
            "> oldest prompt\r\n",
            "reply one\r\n",
            "> second prompt\r\n",
            "reply two\r\n",
            "────────────────\r\n",
            "> second prompt\r\n",
            "────────────────\r\n",
            "? for shortcuts   auto · Gemini 4 Neon · high",
        );
        parser.process(frame.as_bytes());
        assert_eq!(parser.screen().scrollback_len(), 2);
        parser.screen_mut().set_scrollback(1);

        let transcript = Transcript::read(parser.screen_mut(), 100);
        assert_eq!(parser.screen().scrollback(), 1);
        assert_eq!(
            transcript.find(&prompt("oldest prompt", false), 0, 1),
            Some(100)
        );
        assert_eq!(
            transcript.find(&prompt("second prompt", false), 0, 1),
            Some(102)
        );
    }

    #[test]
    fn transcript_find_checks_truncation_emptiness_and_duplicate_counts() {
        let transcript = Transcript {
            first_line: 10,
            lines: vec![
                "> unique prompt".into(),
                "reply".into(),
                "> repeated".into(),
                "reply 1".into(),
                "> repeated".into(),
                "reply 2".into(),
            ],
            end: 6,
        };

        assert_eq!(
            transcript.find(&prompt("unique prompt", false), 0, 1),
            Some(10)
        );
        assert_eq!(transcript.find(&prompt("unique prompt", true), 0, 1), None);
        assert_eq!(transcript.find(&prompt("   \t\n  ", false), 0, 1), None);

        let repeated = prompt("repeated", false);
        assert_eq!(transcript.find(&repeated, 0, 2), Some(12));
        assert_eq!(transcript.find(&repeated, 1, 2), Some(14));
        // Mismatched recorded count (either too high or too low) returns None.
        assert_eq!(transcript.find(&repeated, 0, 3), None);
        assert_eq!(transcript.find(&repeated, 2, 3), None);
        assert_eq!(transcript.find(&repeated, 0, 1), None);
    }
}
