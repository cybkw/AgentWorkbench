//! Native follow-ups require a visible, active editor even as output changes.
//! Keep the idle-only handover and desktop queue predicates independent.
use super::*;

pub fn native_composer_matches(
    agent: Agent,
    screen: &str,
    cursor_row: usize,
    expected: Option<&str>,
) -> bool {
    if handover_composer_status(agent, screen) != Some(Status::Working) {
        return false;
    }
    let mut tail = [""; LIVE_LINE_LIMIT];
    let lines = live_lines(screen, &mut tail);
    let Some(range) = native_range(agent, lines) else {
        return false;
    };
    // live_lines drops blank rows. Map the terminal caret into that same tail.
    let mut rows = screen.lines().skip(cursor_row);
    if rows.next().is_none_or(|line| line.trim().is_empty()) {
        return false;
    }
    let below = rows.filter(|line| !line.trim().is_empty()).count();
    let Some(cursor) = lines.len().checked_sub(below + 1) else {
        return false;
    };
    if !range.contains(&cursor) || blocked(agent, &lines[range.start.saturating_sub(5)..]) {
        return false;
    }
    let Some((first, rest)) = lines[range].split_first() else {
        return false;
    };
    // Only remove actual frame characters. A literal trailing vertical bar
    // in a Codex/Claude draft is user text, not an empty composer.
    let Some(input) = (match agent {
        Agent::Codex => first.strip_prefix('›'),
        Agent::Claude => first.strip_prefix('❯'),
        Agent::Antigravity => first.strip_prefix('>'),
        Agent::OpenCode => first.strip_prefix('┃'),
        Agent::Kimi => unframe_kimi(first).strip_prefix(['>', '✨', '💫', '📋']),
    })
    .map(str::trim) else {
        return false;
    };
    let mut remaining = match expected {
        None if composer_placeholder(agent, input) => "",
        Some(text) if !composer_placeholder(agent, input) => {
            let Some(remaining) = text.strip_prefix(input) else {
                return false;
            };
            remaining
        }
        _ => return false,
    };
    for line in rest {
        let line = match agent {
            Agent::Kimi => unframe_kimi(line),
            Agent::OpenCode => line.strip_prefix('┃').unwrap_or(line).trim(),
            _ => line,
        };
        if agent == Agent::OpenCode && line.is_empty() {
            continue;
        }
        let Some(next) = remaining.strip_prefix(line) else {
            return false;
        };
        remaining = next;
    }
    remaining.is_empty()
}

fn unframe_kimi(line: &str) -> &str {
    line.strip_prefix('│')
        .and_then(|s| s.strip_suffix('│'))
        .map_or(line, str::trim)
}

fn native_range(agent: Agent, lines: &[&str]) -> Option<Range<usize>> {
    match agent {
        Agent::Codex | Agent::Claude => {
            let marker = if agent == Agent::Codex { '›' } else { '❯' };
            let start = lines.iter().rposition(|line| prompt_marker(line, marker))?;
            let after = &lines[start + 1..];
            let end = after.iter().position(|line| match agent {
                Agent::Codex => composer_footer(agent, line) || starts_with(line, "tab to queue"),
                _ => {
                    composer_footer(agent, line)
                        || (line.chars().count() >= 3 && composer_divider(line))
                }
            })?;
            if agent == Agent::Claude
                && !after[end..]
                    .iter()
                    .any(|line| composer_footer(agent, line) || contains(line, "esc to interrupt"))
            {
                return None;
            }
            if !working(agent, &lines[start.saturating_sub(4)..start])
                && !working(agent, &after[end..])
                && !(agent == Agent::Codex && codex_queued_work(lines, Some(start)))
            {
                return None;
            }
            Some(start..start + 1 + end)
        }
        Agent::Antigravity => {
            let (&footer, body) = lines.split_last()?;
            let (&bottom, composer) = body.split_last()?;
            if !starts_with(footer, "esc to cancel") || !antigravity_divider(bottom) {
                return None;
            }
            let top = composer
                .iter()
                .rposition(|line| antigravity_divider(line))?;
            if composer[..top]
                .iter()
                .rev()
                .take(6)
                .any(|l| antigravity_review_badge(l))
            {
                return None;
            }
            Some(top + 1..composer.len())
        }
        Agent::OpenCode => {
            let mut range = handover_composer_range(agent, lines)?;
            let label = lines[range.clone()].iter().rposition(|line| {
                let row = strip_edges(line);
                starts_with(row, "Build ·") || starts_with(row, "Plan ·")
            })?;
            if label + 1 != range.len() {
                return None;
            }
            range.end = range.start + label;
            if !working(agent, &lines[range.start.saturating_sub(4)..range.start])
                && !working(agent, &lines[range.end..])
            {
                return None;
            }
            Some(range)
        }
        Agent::Kimi => {
            let range = handover_composer_range(agent, lines)?;
            let framed = kimi_box_composer(lines).is_some();
            if !framed && !lines[range.end..].iter().any(|l| composer_footer(agent, l)) {
                return None;
            }
            working(agent, &lines[range.start.saturating_sub(4)..range.start]).then_some(range)
        }
    }
}
