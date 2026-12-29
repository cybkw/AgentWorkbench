use std::ops::Range;

use crate::conpty::ProcessEvidence;

mod followup;
pub use followup::native_composer_matches;

const LIVE_LINE_LIMIT: usize = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Agent {
    Codex,
    Claude,
    Antigravity,
    OpenCode,
    Kimi,
}

impl Agent {
    pub const ALL: [Self; 5] = [
        Self::Antigravity,
        Self::Codex,
        Self::Claude,
        Self::OpenCode,
        Self::Kimi,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Kimi => "Kimi Code",
        }
    }

    pub fn history_key(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "agy",
            Self::OpenCode => "opencode",
            Self::Kimi => "kimi",
        }
    }
}

pub fn identify(processes: &[ProcessEvidence]) -> Option<Agent> {
    processes.iter().find_map(|process| {
        let image = process.image.rsplit(['/', '\\']).next()?;
        match image.to_ascii_lowercase().as_str() {
            "codex.exe" => Some(Agent::Codex),
            "claude.exe" | "claude-code.exe" => Some(Agent::Claude),
            "agy.exe" | "antigravity-cli.exe" => Some(Agent::Antigravity),
            "opencode.exe" => Some(Agent::OpenCode),
            "kimi.exe" | "kimi-code.exe" => Some(Agent::Kimi),
            "node.exe" | "bun.exe" => package_entry(process.command_line.as_deref()?),
            _ => None,
        }
    })
}

pub fn shell_is_at_prompt(live_screen: &str) -> bool {
    let prompt = live_screen
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty());
    prompt
        .and_then(|line| line.strip_prefix("PS "))
        .and_then(|line| line.split_once('>').map(|(path, _)| path))
        .is_some_and(|path| std::path::Path::new(path).is_absolute())
}

pub fn screen_identifies(agent: Agent, screen: &str) -> bool {
    match agent {
        Agent::Codex => contains(screen, "OpenAI Codex"),
        Agent::Claude => contains(screen, "Claude Code"),
        Agent::Antigravity => contains(screen, "Antigravity CLI"),
        Agent::OpenCode => contains(screen, "Tab agents") && contains(screen, "ctrl+p commands"),
        Agent::Kimi => contains(screen, "Kimi Code"),
    }
}

fn package_entry(mut command_line: &str) -> Option<Agent> {
    // npm shims place their script immediately after argv[0]. Looking at later arguments
    // would also match unrelated runtimes given a CLI file to read or inspect.
    next_path_token(&mut command_line)?;
    let script = next_path_token(&mut command_line)?
        .replace('\\', "/")
        .to_ascii_lowercase();
    [
        ("/node_modules/@openai/codex/bin/codex.js", Agent::Codex),
        (
            "/node_modules/@anthropic-ai/claude-code/cli.js",
            Agent::Claude,
        ),
        ("/node_modules/opencode-ai/bin/opencode", Agent::OpenCode),
        (
            "/node_modules/@moonshot-ai/kimi-code/dist/main.mjs",
            Agent::Kimi,
        ),
    ]
    .into_iter()
    .find_map(|(entry, agent)| script.ends_with(entry).then_some(agent))
}

fn next_path_token<'a>(command_line: &mut &'a str) -> Option<&'a str> {
    let rest = command_line.trim_start_matches([' ', '\t']);
    if let Some(quoted) = rest.strip_prefix('"') {
        let (token, rest) = quoted.split_once('"')?;
        if rest.starts_with(|c: char| !c.is_ascii_whitespace()) {
            return None;
        }
        *command_line = rest;
        return Some(token);
    }
    let end = rest.find([' ', '\t']).unwrap_or(rest.len());
    *command_line = &rest[end..];
    (end > 0).then_some(&rest[..end])
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Status {
    #[default]
    Ready,
    Working,
    Done,
    Blocked,
}

pub struct Observation {
    pub status: Option<Status>,
    pub composer_empty: bool,
}

impl Observation {
    pub fn next_status(&self, previous: Status) -> Status {
        match (self.status, previous) {
            (Some(Status::Ready), Status::Working | Status::Blocked) => Status::Done,
            (None | Some(Status::Ready), _) => previous,
            (Some(status), _) => status,
        }
    }
}

/// Read one frame. A shell prompt can rule out handover even when the
/// preceding agent output still establishes a state transition.
pub fn observe(agent: Agent, live_screen: &str) -> Observation {
    let mut tail = [""; LIVE_LINE_LIMIT];
    let lines = live_lines(live_screen, &mut tail);
    let composer = handover_composer_range(agent, lines);
    let status = if login_or_trust_gate(agent, lines, composer.as_ref()) {
        Some(Status::Blocked)
    } else if agent == Agent::Antigravity {
        antigravity_live_status(lines)
    } else {
        None
    }
    .or_else(|| status_from_text(agent, lines));
    let composer_empty = status == Some(Status::Ready)
        && composer.is_some_and(|range| empty_composer(agent, &lines[range]));
    Observation {
        status,
        composer_empty,
    }
}

/// Report a live composer or gate from the current terminal frame.
pub fn handover_composer_status(agent: Agent, live_screen: &str) -> Option<Status> {
    if shell_is_at_prompt(live_screen) {
        return None;
    }
    observe(agent, live_screen).status
}

/// Confirm that the active input still contains the staged draft before a retry.
pub fn handover_composer_has(agent: Agent, live_screen: &str, expected: &str) -> bool {
    if expected.is_empty() || handover_composer_status(agent, live_screen) != Some(Status::Ready) {
        return false;
    }
    let mut tail = [""; LIVE_LINE_LIMIT];
    let lines = live_lines(live_screen, &mut tail);
    let Some(range) = handover_composer_range(agent, lines) else {
        return false;
    };
    lines[range]
        .iter()
        .map(|line| strip_edges(line))
        .collect::<String>()
        .contains(expected)
}

/// Only submit a queued task when its entire single-line echo is visible.
pub fn exact_draft(agent: Agent, screen: &str, expected: &str) -> bool {
    if expected.is_empty() || handover_composer_status(agent, screen) != Some(Status::Ready) {
        return false;
    }
    let mut tail = [""; LIVE_LINE_LIMIT];
    let lines = live_lines(screen, &mut tail);
    let Some(range) = handover_composer_range(agent, lines) else {
        return false;
    };
    let Some((first, rest)) = lines[range].split_first() else {
        return false;
    };
    let Some(prefix) = composer_first_line(agent, first) else {
        return false;
    };
    if composer_placeholder(agent, prefix) {
        return false;
    }
    let Some(mut remaining) = expected.strip_prefix(prefix) else {
        return false;
    };
    for line in rest
        .iter()
        .copied()
        .take_while(|l| !composer_footer(agent, l))
    {
        let line = strip_edges(line);
        if line.is_empty()
            || composer_divider(line)
            || (agent == Agent::OpenCode && has_any(&[line], &["Build ·", "Plan ·"]))
        {
            continue;
        }
        let Some(tail) = remaining.strip_prefix(line) else {
            return false;
        };
        remaining = tail;
    }
    remaining.is_empty()
}

/// Require a fresh empty composer before writing an automated prompt.
pub fn handover_composer_empty(agent: Agent, live_screen: &str) -> bool {
    !shell_is_at_prompt(live_screen) && observe(agent, live_screen).composer_empty
}

fn empty_composer(agent: Agent, composer: &[&str]) -> bool {
    let Some((&first, rest)) = composer.split_first() else {
        return false;
    };
    let Some(draft) = composer_first_line(agent, first) else {
        return false;
    };
    composer_placeholder(agent, draft)
        && rest
            .iter()
            .copied()
            .take_while(|line| !composer_footer(agent, line))
            .all(|line| {
                let line = strip_edges(line);
                line.is_empty()
                    || composer_divider(line)
                    || (agent == Agent::OpenCode && has_any(&[line], &["Build ·", "Plan ·"]))
            })
}

/// Read a draft from the current input box. Transcript lines and approval
/// menus cannot stand in for an active composer.
pub fn composer_title(agent: Agent, live_screen: &str) -> Option<String> {
    if handover_composer_status(agent, live_screen) != Some(Status::Ready) {
        return None;
    }
    let mut tail = [""; LIVE_LINE_LIMIT];
    let lines = live_lines(live_screen, &mut tail);
    let range = handover_composer_range(agent, lines)?;
    let draft = composer_first_line(agent, lines.get(range.start)?)?;
    if composer_placeholder(agent, draft)
        || (agent == Agent::OpenCode && has_any(&[draft], &["Build ·", "Plan ·"]))
    {
        return None;
    }
    crate::projects::prompt_title(draft)
}

fn composer_first_line(agent: Agent, line: &str) -> Option<&str> {
    let line = strip_edges(line);
    match agent {
        Agent::Codex => line.strip_prefix('›'),
        Agent::Claude => line.strip_prefix('❯'),
        Agent::Antigravity => line.strip_prefix('>'),
        Agent::OpenCode => Some(line),
        Agent::Kimi => line.strip_prefix(['>', '✨', '💫', '📋']),
    }
    .map(str::trim)
}

fn composer_placeholder(agent: Agent, draft: &str) -> bool {
    draft.is_empty()
        || match agent {
            Agent::Codex => draft == "Ask Codex to do anything",
            Agent::Claude => draft.starts_with("Try \"") && draft.ends_with('"'),
            Agent::Antigravity => [
                "Plan mode: research & plan only (shift+tab to cycle)",
                "Accept-edits mode: file edits auto-approved (shift+tab to cycle)",
                "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
                "Best-of-N mode: parallel arms, /model to pick models (shift+tab to cycle)",
            ]
            .iter()
            .any(|placeholder| displayed_placeholder(draft, placeholder)),
            Agent::OpenCode => {
                let example = draft.strip_prefix("Ask anything...").map(str::trim);
                example.is_some_and(|suffix| {
                    suffix.is_empty() || (suffix.starts_with('"') && suffix.ends_with('"'))
                })
            }
            Agent::Kimi => false,
        }
}

fn composer_divider(line: &str) -> bool {
    line.chars().all(|ch| matches!(ch, '─' | '━' | '┄' | '┈'))
}

fn displayed_placeholder(rendered: &str, full: &str) -> bool {
    rendered == full
        || rendered
            .strip_suffix('…')
            .or_else(|| rendered.strip_suffix("..."))
            .is_some_and(|prefix| prefix.len() >= 10 && full.starts_with(prefix))
}

fn composer_footer(agent: Agent, line: &str) -> bool {
    match agent {
        Agent::Codex => {
            has_any(&[line], &["? for shortcuts", "context left"])
                || line.split_once(" · ").is_some_and(|(model, directory)| {
                    let named_model = starts_with(model, "gpt-")
                        || model
                            .as_bytes()
                            .get(..2)
                            .is_some_and(|prefix| prefix[0] == b'o' && prefix[1].is_ascii_digit());
                    named_model
                        && (directory.starts_with(['~', '/'])
                            || std::path::Path::new(directory).is_absolute())
                })
        }
        Agent::Claude => has_any(&[line], &["? for shortcuts", "shift+tab to cycle"]),
        Agent::Antigravity => antigravity_ready_footer(line),
        Agent::OpenCode => contains(line, "ctrl+p commands"),
        Agent::Kimi => has_any(&[line], &["ctrl+x", "ctrl+c", "shift+tab"]),
    }
}

fn live_lines<'a, 'b>(
    live_screen: &'a str,
    tail: &'b mut [&'a str; LIVE_LINE_LIMIT],
) -> &'b [&'a str] {
    const BYTE_LIMIT: usize = 32_768;
    let start = live_screen.ceil_char_boundary(live_screen.len().saturating_sub(BYTE_LIMIT));
    let mut count = 0;
    for line in live_screen[start..]
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        tail[count] = line;
        count += 1;
        if count == LIVE_LINE_LIMIT {
            break;
        }
    }
    let lines = &mut tail[..count];
    lines.reverse();
    lines
}

fn handover_composer_range(agent: Agent, lines: &[&str]) -> Option<Range<usize>> {
    if agent == Agent::Kimi
        && let Some(range) = kimi_box_composer(lines)
    {
        return Some(range);
    }
    match agent {
        Agent::Antigravity => {
            let (&footer, body) = lines.split_last()?;
            let (&bottom, composer) = body.split_last()?;
            if !antigravity_ready_footer(footer) || !antigravity_divider(bottom) {
                return None;
            }
            let top = composer
                .iter()
                .rposition(|line| antigravity_divider(line))?;
            Some(top + 1..composer.len())
        }
        Agent::OpenCode => {
            let footer = current_prompt(agent, lines)?;
            let last_input = lines[..footer]
                .iter()
                .rposition(|line| line.starts_with('┃'))?;
            let start = lines[..last_input]
                .iter()
                .rposition(|line| !line.starts_with('┃'))
                .map_or(0, |line| line + 1);
            Some(start..last_input + 1)
        }
        Agent::Claude => {
            let prompt = current_prompt(agent, lines)?;
            // Claude's statusLine command may print arbitrary text after the input box.
            let end = lines[prompt + 1..]
                .iter()
                .position(|line| line.chars().count() >= 3 && composer_divider(line))
                .map_or(lines.len(), |offset| prompt + 1 + offset);
            Some(prompt..end)
        }
        _ => {
            let prompt = current_prompt(agent, lines)?;
            let footer = lines[prompt + 1..]
                .iter()
                .position(|line| composer_footer(agent, line))
                .map_or(lines.len(), |line| prompt + 1 + line);
            Some(prompt..footer)
        }
    }
}

fn login_or_trust_gate(agent: Agent, lines: &[&str], composer: Option<&Range<usize>>) -> bool {
    let start = lines.len().saturating_sub(9);
    let tail = &lines[composer.map_or(start, |range| start.max(range.start))..];
    let trust = (has_any(
        tail,
        &[
            "trust this folder?",
            "trust the files in this folder",
            "trust the contents of this project",
        ],
    ) && has_any(
        tail,
        &[
            "trust and continue",
            "yes, i trust this folder",
            "enter to confirm",
            "no, exit",
        ],
    )) || (has(tail, "quick safety check") && has(tail, "trust this folder"));
    if trust {
        return true;
    }
    match agent {
        Agent::Codex => {
            (has(tail, "update available") && has(tail, "update now") && has(tail, "esc skip"))
                || (has(tail, "hooks need review")
                    && has(tail, "review hooks")
                    && has(tail, "esc skip"))
                || (has(tail, "approaching rate limits")
                    && has(tail, "keep current model")
                    && has(tail, "enter select")
                    && has(tail, "esc back"))
                || (has(tail, "sign in with chatgpt")
                    && has_any(
                        tail,
                        &[
                            "sign in with device code",
                            "provide your own api key",
                            "use an api key",
                        ],
                    ))
        }
        Agent::Claude => {
            has(tail, "select login method")
                && has_any(
                    tail,
                    &["claude account", "anthropic console", "3rd-party platform"],
                )
        }
        Agent::Antigravity => {
            has(tail, "select login method")
                && has_any(tail, &["google oauth", "sign in with google"])
        }
        Agent::OpenCode => {
            has_any(
                tail,
                &[
                    "select provider",
                    "select auth method",
                    "authentication method",
                ],
            ) && has_any(tail, &["esc dismiss", "enter select", "enter confirm"])
        }
        Agent::Kimi => {
            (has(lines, "trust this folder?")
                && has(lines, "enter select")
                && has(lines, "don't trust"))
                || (has(lines, "welcome to kimi code")
                    && has(lines, "not set, run /login or /provider"))
                || has_any(
                    &lines[start..],
                    &[
                        "please run /login",
                        "not logged in. run /login",
                        "no api key is configured",
                    ],
                )
                || (has(tail, "select login method") && has_any(tail, &["↵ confirm", "↵ choose"]))
        }
    }
}

fn status_from_text(agent: Agent, lines: &[&str]) -> Option<Status> {
    let count = lines.len();
    let prompt = current_prompt(agent, lines);
    let dialog = &lines[prompt.unwrap_or_else(|| count.saturating_sub(14))..];
    if blocked(agent, dialog) {
        return Some(Status::Blocked);
    }

    // A live spinner can be immediately above a still-visible composer. Bound this
    // region so a prior turn's status in the transcript does not reach the next one.
    let activity = &lines[prompt.map_or(count.saturating_sub(8), |row| row.saturating_sub(4))..];
    if working(agent, activity) || agent == Agent::Codex && codex_queued_work(lines, prompt) {
        return Some(Status::Working);
    }

    prompt.map(|_| Status::Ready)
}

fn codex_queued_work(lines: &[&str], prompt: Option<usize>) -> bool {
    let Some(prompt) = prompt else {
        return false;
    };
    let before = &lines[prompt.saturating_sub(14)..prompt];
    let Some(queue) = before.iter().rposition(|line| {
        starts_with(
            strip_edges(line)
                .trim_start_matches(['•', '◦'])
                .trim_start(),
            "messages to be submitted after next tool call",
        )
    }) else {
        return false;
    };
    working(Agent::Codex, &before[queue.saturating_sub(3)..queue])
}

fn antigravity_live_status(lines: &[&str]) -> Option<Status> {
    let (&footer, body) = lines.split_last()?;
    let can_cancel = starts_with(footer, "esc to cancel");
    if antigravity_live_dialog(lines) {
        return Some(Status::Blocked);
    }

    // The composer placeholder can be absent or truncated. The footer belongs
    // to the live composer when it follows its horizontal divider.
    let (&bottom, composer) = body.split_last()?;
    let top = composer.iter().rposition(|line| antigravity_divider(line));
    let input = &composer[top.map_or(0, |row| row + 1)..];
    if !antigravity_divider(bottom)
        || !input.iter().any(|line| {
            let line = strip_edges(line);
            line == ">" || line.starts_with("> ")
        })
    {
        return None;
    }

    if can_cancel {
        return Some(Status::Working);
    }
    antigravity_ready_footer(footer).then(|| {
        if top.is_some_and(|row| {
            composer[..row]
                .iter()
                .rev()
                .take(6)
                .any(|line| antigravity_review_badge(line))
        }) {
            Status::Blocked
        } else if antigravity_background_work(footer) {
            Status::Working
        } else {
            Status::Ready
        }
    })
}

pub(crate) fn antigravity_ready_footer(footer: &str) -> bool {
    if starts_with(footer, "? for shortcuts") {
        return true;
    }
    // While typing, the shortcuts hint disappears but the mode, model and
    // effort remain below the closing composer divider.
    let Some((mode, detail)) = footer.split_once(" · ") else {
        return false;
    };
    let Some((model, effort)) = detail.rsplit_once(" · ") else {
        return false;
    };
    matches!(mode, "auto" | "plan" | "accept-edits" | "best-of-n")
        && !model.trim().is_empty()
        && matches!(effort.trim(), "low" | "medium" | "high" | "xhigh" | "max")
}

pub(crate) fn antigravity_divider(line: &str) -> bool {
    strip_edges(line).starts_with("──")
}

fn antigravity_live_dialog(lines: &[&str]) -> bool {
    let controls = &lines[lines.len().saturating_sub(3)..];
    let question_menu = controls.iter().any(|help| {
        starts_with(help, "↑/↓ Navigate")
            && contains(help, "enter Select")
            && contains(help, "esc Skip")
    }) && lines
        .iter()
        .any(|line| line.eq_ignore_ascii_case("Question"));
    let workspace_trust = has(controls, "↑/↓ Navigate · enter Confirm")
        && has(lines, "do you trust the contents of this project?")
        && has(lines, "yes, i trust this folder");
    let artifact_review = has(controls, "esc Done")
        && has(controls, "y/n Approve/reject")
        && lines
            .iter()
            .any(|line| starts_with(line, "Action required ("));
    question_menu || workspace_trust || artifact_review
}

fn antigravity_review_badge(line: &str) -> bool {
    let Some((label, action)) = line.rsplit_once('·') else {
        return false;
    };
    let mut words = label.split_whitespace().rev();
    action.trim().eq_ignore_ascii_case("/artifact to review")
        && matches!(words.next(), Some("artifact" | "artifacts"))
        && matches!(words.next().and_then(|n| n.parse::<u32>().ok()), Some(1..))
}

fn current_prompt(agent: Agent, lines: &[&str]) -> Option<usize> {
    if agent == Agent::Kimi
        && let Some(range) = kimi_box_composer(lines)
    {
        return Some(range.start);
    }
    let footer = &lines[lines.len().saturating_sub(7)..];
    let current_footer = match agent {
        Agent::Codex => footer.iter().any(|line| composer_footer(agent, line)),
        Agent::Claude => has_any(
            footer,
            &[
                "? for shortcuts",
                "shift+tab to cycle",
                "shift+tab to cycle modes",
            ],
        ),
        Agent::Antigravity => has_any(footer, &["shift+tab to cycle", "mode: idle", "/help for"]),
        Agent::OpenCode => has(footer, "tab agents") && has(footer, "ctrl+p commands"),
        Agent::Kimi => true,
    };
    if !current_footer {
        return None;
    }

    lines.iter().enumerate().rev().find_map(|(at, line)| {
        let line = strip_edges(line);
        let prompt = match agent {
            Agent::Codex => prompt_marker(line, '›'),
            Agent::Claude => prompt_marker(line, '❯'),
            Agent::Antigravity => prompt_marker(line, '>'),
            Agent::OpenCode => {
                contains(line, "ask anything")
                    || (contains(line, "tab agents") && contains(line, "ctrl+p commands"))
            }
            Agent::Kimi => ["✨", "💫", "📋"].iter().any(|symbol| {
                line.strip_prefix(symbol)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
                    || line.ends_with(symbol)
            }),
        };
        prompt.then_some(at)
    })
}

fn kimi_box_composer(lines: &[&str]) -> Option<Range<usize>> {
    // Kimi Code 0.39 encloses the input in a box above the cwd/context footer.
    let end = lines
        .iter()
        .rposition(|line| line.starts_with('╰') && line.ends_with('╯'))?;
    if lines.len() - end > 4 || !has(&lines[end + 1..], "context:") {
        return None;
    }
    let top = lines[..end]
        .iter()
        .rposition(|line| line.starts_with('╭') && line.ends_with('╮'))?;
    let start = top + 1;
    (start < end && prompt_marker(strip_edges(lines[start]), '>')).then_some(start..end)
}

fn prompt_marker(line: &str, marker: char) -> bool {
    let Some(rest) = line.strip_prefix(marker) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(text) = rest.strip_prefix(' ') else {
        return false;
    };
    // Menus also use the selected-row chevron. Numbered choices are not text composers.
    !text.split_once(". ").is_some_and(|(number, _)| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn blocked(agent: Agent, dialog: &[&str]) -> bool {
    match agent {
        Agent::Codex => {
            has_any(
                dialog,
                &[
                    "press enter to confirm or esc to cancel",
                    "enter to submit answer",
                    "enter to submit all",
                ],
            ) || (has(dialog, "allow command?") && has_any(dialog, &["1. yes", "esc to cancel"]))
                || (has(dialog, "trust this folder?") && has(dialog, "trust and continue"))
        }
        Agent::Claude => {
            has(dialog, "esc to cancel")
                && (has(dialog, "enter to confirm")
                    || (has(dialog, "enter to select")
                        && has_any(
                            dialog,
                            &["keys to navigate", "↑/↓ to navigate", "↑↓ to navigate"],
                        ))
                    || (has(dialog, "do you want to proceed?")
                        && has_any(dialog, &["1. yes", "2. no", "3. no"]))
                    || has(dialog, "run a dynamic workflow?"))
        }
        Agent::Antigravity => {
            (has(dialog, "requesting permission for:")
                && (has(dialog, "do you want to proceed?")
                    || (has(dialog, "tab amend") && has(dialog, "edit command"))))
                || (has(dialog, "select login method") && has(dialog, "google oauth"))
        }
        Agent::OpenCode => {
            has(dialog, "△ permission required")
                || (has(dialog, "esc dismiss")
                    && has_any(dialog, &["enter confirm", "enter submit", "enter toggle"])
                    && has_any(dialog, &["↑↓ select", "⇆ tab"]))
        }
        Agent::Kimi => {
            let approval = has_any(
                dialog,
                &[
                    "run this command?",
                    "write this file?",
                    "apply these edits?",
                    "stop this task?",
                    "ready to build with this plan?",
                    "requesting approval",
                ],
            ) || dialog.iter().any(|line| {
                let line = strip_edges(line).trim_start_matches('▶').trim_start();
                starts_with(line, "approve ") && line.ends_with('?')
            });
            (approval
                && has(dialog, "↵ confirm")
                && has_any(dialog, &[" choose", "approve once"])
                && has_any(dialog, &["approve", "reject", "revise"]))
                || (has(dialog, "↑↓ select")
                    && has(dialog, "esc cancel")
                    && has_any(dialog, &["↵ choose", "↵ toggle", "↵ save"])
                    && dialog.iter().any(|line| {
                        line.eq_ignore_ascii_case("question") || line.starts_with("? ")
                    }))
        }
    }
}

fn working(agent: Agent, activity: &[&str]) -> bool {
    activity
        .iter()
        .copied()
        .map(strip_edges)
        .any(|line| match agent {
            Agent::Codex => codex_working(line),
            Agent::Claude => {
                let Some((marker, label)) = first_symbol(line) else {
                    return false;
                };
                match marker {
                    '⏸' | '⏵' => contains(label, "esc to interrupt"),
                    '*' | '·' | '✢' | '✳' | '✶' | '✻' | '✽' => {
                        label.ends_with('…')
                            || contains(label, "… (")
                            || starts_with(label, "waiting for ")
                                && contains(label, "background agent")
                            || contains(label, "mcp task") && label.ends_with("still running")
                    }
                    _ => false,
                }
            }
            Agent::Antigravity => {
                braille_label(line).is_some_and(|label| {
                    let word = label
                        .split(|c: char| !c.is_alphabetic())
                        .next()
                        .unwrap_or_default();
                    !word.eq_ignore_ascii_case("signing")
                        && word.len() > 3
                        && word
                            .get(word.len() - 3..)
                            .is_some_and(|end| end.eq_ignore_ascii_case("ing"))
                }) || antigravity_background_work(line)
            }
            Agent::OpenCode => {
                has_any(
                    &[line],
                    &[
                        "esc to interrupt",
                        "ctrl+c to interrupt",
                        "esc again to interrupt",
                    ],
                ) || line.starts_with("■■■■")
                    || line.starts_with("⬝⬝⬝⬝")
            }
            Agent::Kimi => {
                matches!(line, "🌕" | "🌖" | "🌗" | "🌘" | "🌑" | "🌒" | "🌓" | "🌔")
                    || braille_label(line).is_some_and(|label| {
                        [
                            "thinking...",
                            "working...",
                            "thinking…",
                            "working…",
                            "using ",
                        ]
                        .iter()
                        .any(|prefix| starts_with(label, prefix))
                    })
                    || (starts_with(line, "kimi")
                        && contains(line, " thinking")
                        && has_any(&[line], &[" agents running]", " agent running]"]))
            }
        })
}

fn antigravity_background_work(line: &str) -> bool {
    line.split('·').skip(1).any(|suffix| {
        let mut parts = suffix.split_whitespace();
        matches!(parts.next().and_then(|n| n.parse::<u32>().ok()), Some(1..))
            && parts.next().is_some_and(|part| part.starts_with("task"))
    })
}

fn codex_working(line: &str) -> bool {
    if line
        .strip_prefix('›')
        .is_some_and(|rest| rest.starts_with(['⠁', '⠂', '⠄', '⠈', '⠐', '⠠', '⡀', '⢀']))
    {
        return true;
    }
    let line = line.trim_start_matches(['•', '◦']).trim_start();
    if starts_with(line, "reconnect failed") {
        return false;
    }
    let Some((label, suffix)) = line.rsplit_once(" (") else {
        return false;
    };
    let Some((timer_and_hint, end)) = suffix.split_once(')') else {
        return false;
    };
    if !end.is_empty() && !end.starts_with(" · ") {
        return false;
    }
    let (timer, hint) = timer_and_hint
        .split_once(" • ")
        .unwrap_or((timer_and_hint, ""));
    let elapsed = !timer.is_empty()
        && timer.ends_with('s')
        && timer.split(' ').all(|part| {
            let Some((unit, digits)) = part.as_bytes().split_last() else {
                return false;
            };
            matches!(unit, b'h' | b'm' | b's')
                && !digits.is_empty()
                && digits.iter().all(u8::is_ascii_digit)
        });
    elapsed
        && (hint.ends_with(" to interrupt")
            || [
                "working",
                "thinking",
                "planning",
                "exploring",
                "reconnecting",
                "compacting",
            ]
            .iter()
            .any(|value| label.eq_ignore_ascii_case(value)))
}

fn strip_edges(line: &str) -> &str {
    line.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '│' | '┃' | '║'))
}

fn first_symbol(line: &str) -> Option<(char, &str)> {
    let symbol = line.chars().next()?;
    let label = line[symbol.len_utf8()..].trim_start();
    (!label.is_empty()).then_some((symbol, label))
}

fn braille_label(line: &str) -> Option<&str> {
    let (symbol, label) = first_symbol(line)?;
    matches!(symbol, '\u{2800}'..='\u{28ff}').then_some(label)
}

fn starts_with(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn contains(text: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    text.as_bytes()
        .windows(needle.len())
        .any(|part| part.eq_ignore_ascii_case(needle.as_bytes()))
}

fn has(lines: &[&str], needle: &str) -> bool {
    lines.iter().any(|line| contains(line, needle))
}

fn has_any(lines: &[&str], needles: &[&str]) -> bool {
    needles.iter().any(|needle| has(lines, needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(agent: Agent, previous: Status, live_screen: &str) -> Status {
        observe(agent, live_screen).next_status(previous)
    }

    fn process(image: &str, command_line: Option<&str>) -> ProcessEvidence {
        ProcessEvidence {
            image: image.into(),
            command_line: command_line.map(str::to_owned),
        }
    }

    #[test]
    fn identifies_native_and_exact_npm_entry_points() {
        for (image, agent) in [
            (r"C:\Program Files\Coding\codex.exe", Agent::Codex),
            (r"C:\Tools\CLAUDE.EXE", Agent::Claude),
            ("agy.exe", Agent::Antigravity),
            ("opencode.exe", Agent::OpenCode),
            ("kimi.exe", Agent::Kimi),
        ] {
            assert_eq!(identify(&[process(image, None)]), Some(agent));
        }
        for (script, agent) in [
            ("@openai/codex/bin/codex.js", Agent::Codex),
            ("@anthropic-ai/claude-code/cli.js", Agent::Claude),
            ("opencode-ai/bin/opencode", Agent::OpenCode),
            ("@moonshot-ai/kimi-code/dist/main.mjs", Agent::Kimi),
        ] {
            let command = format!(
                r#""C:\Program Files\nodejs\node.exe" "C:/Node Tools/node_modules/{script}" --help"#
            );
            assert_eq!(
                identify(&[process("node.exe", Some(&command))]),
                Some(agent)
            );
        }
    }

    #[test]
    fn ignores_plain_shells_stale_banners_and_paths_in_later_arguments() {
        let old_screen = ">_ OpenAI Codex (v0.172.0)\n› Ask Codex to do anything\n? for shortcuts";
        assert!(!shell_is_at_prompt(old_screen));
        assert!(shell_is_at_prompt(&format!(
            "{old_screen}\nPS F:\\example> "
        )));
        assert!(shell_is_at_prompt("PS F:\\example> codex"));
        assert_eq!(identify(&[]), None);
        assert_eq!(
            identify(&[process("powershell.exe", Some("powershell.exe"))],),
            None
        );
        assert_eq!(identify(&[process("agy-helper.exe", None)]), None);
        let command = r#"node.exe monitor.js "C:/npm/node_modules/@openai/codex/bin/codex.js""#;
        assert_eq!(identify(&[process("node.exe", Some(command))]), None);
    }

    #[test]
    fn ready_working_blocked_done_and_next_turn_follow_live_terminal_evidence() {
        let ready = "› Ask Codex to do anything\n? for shortcuts";
        let working = "• Thinking (12s • esc to interrupt)\n›\n? for shortcuts";
        let approval = "• Thinking (12s • esc to interrupt)\nAllow command?\n› 1. Yes\n2. No\nPress enter to confirm or esc to cancel";
        let done = "• Finished the test\n›\n? for shortcuts";
        assert_eq!(status(Agent::Codex, Status::Ready, ready), Status::Ready);
        assert_eq!(
            status(Agent::Codex, Status::Ready, working),
            Status::Working
        );
        assert_eq!(
            status(Agent::Codex, Status::Working, approval),
            Status::Blocked
        );
        assert_eq!(status(Agent::Codex, Status::Blocked, done), Status::Done);
        assert_eq!(status(Agent::Codex, Status::Done, done), Status::Done);
        assert_eq!(status(Agent::Codex, Status::Done, working), Status::Working);
        assert_eq!(
            status(Agent::Codex, Status::Working, "incomplete redraw"),
            Status::Working
        );
    }

    #[test]
    fn handover_requires_fresh_composer_evidence_and_pauses_at_login_or_trust() {
        let prompts = [
            "────────────────\n> buffered prompt\n────────────────\n? for shortcuts",
            "› buffered prompt\n? for shortcuts",
            "❯ buffered prompt\n? for shortcuts",
            "buffered prompt\nshift+tab agents ctrl+p commands",
            "✨ buffered prompt\nctrl+x to switch mode",
        ];
        let gates = [
            "Select login method\nGoogle OAuth",
            "Sign in with ChatGPT\nProvide your own API key",
            "Quick safety check\nDo you trust the files in this folder?\n❯ 1. Yes, I trust this folder\n2. No, exit",
            "Select provider\nesc dismiss · enter select",
            "Please run /login to get started",
        ];
        for ((agent, prompt), gate) in Agent::ALL.into_iter().zip(prompts).zip(gates) {
            assert_eq!(handover_composer_status(agent, prompt), Some(Status::Ready));
            assert_eq!(
                handover_composer_status(agent, &format!("{prompt}\n{gate}")),
                Some(Status::Blocked)
            );
            assert_eq!(handover_composer_status(agent, "partial repaint"), None);
            assert_eq!(
                handover_composer_status(agent, &format!("{prompt}\nPS F:\\workspace>")),
                None
            );
        }
    }

    #[test]
    fn handover_draft_checks_exclude_prior_prompt_echo_and_gate_controls() {
        let draft = "请先不要修改任何代码或执行命令";
        for (agent, ready, old_draft) in [
            (
                Agent::Antigravity,
                format!("────────\n> {draft}\n────────\n? for shortcuts"),
                format!("{draft}\n────────\n>\n────────\n? for shortcuts"),
            ),
            (
                Agent::Codex,
                format!("› {draft}\n? for shortcuts"),
                format!("› {draft}\n• Done.\n›\n? for shortcuts"),
            ),
            (
                Agent::Claude,
                format!("❯ {draft}\n? for shortcuts"),
                format!("❯ {draft}\n• Done.\n❯\n? for shortcuts"),
            ),
            (
                Agent::OpenCode,
                format!("┃ {draft}\n┃ Build\n╹▀▀\ntab agents ctrl+p commands"),
                format!(
                    "┃ {draft}\n• Done.\n┃ Ask anything\n┃ Build\n╹▀▀\ntab agents ctrl+p commands"
                ),
            ),
            (
                Agent::Kimi,
                format!("✨ {draft}\nctrl+x to switch mode"),
                format!("✨ {draft}\n• Done.\n✨\nctrl+x to switch mode"),
            ),
        ] {
            assert!(handover_composer_has(agent, &ready, draft), "{agent:?}");
            assert_eq!(composer_title(agent, &ready).as_deref(), Some(draft));
            assert_ne!(composer_title(agent, &old_draft).as_deref(), Some(draft));
            assert!(
                !handover_composer_has(agent, &old_draft, draft),
                "{agent:?}"
            );
        }
        let gated = format!(
            "› {draft}\n? for shortcuts\nAllow command?\n› 1. Yes\nPress enter to confirm or esc to cancel"
        );
        assert!(!handover_composer_has(Agent::Codex, &gated, draft));

        // Codex 0.172 hides its shortcut hint while the composer contains a draft.
        let without_hint = format!(
            "› {draft}\n  <<<AWB_HANDOVER_BEGIN:31f60b01>>>>\n\nGPT-6-Luna high · ~\\AppData\\Local\\Temp\\awb-\nacceptance · 验收\n⚠ 4 warnings · f2 to view"
        );
        assert!(handover_composer_has(
            Agent::Codex,
            &without_hint,
            "31f60b01"
        ));
        assert!(!handover_composer_empty(Agent::Codex, &without_hint));

        let target_draft = "› 请先读取交接文档 \"C:\\Users\\Administrator\\AppData\\Local\\Temp\\awb-\n  acceptance\\Workbench-Handover-QA\\.agents-\n  go\\handovers\\handover-1796193501-1.md\" 完整承接上一会话上下文，本阶段目\n  标：仅确认已接棒并说明验收思路，保持 fixture.txt 不变。请先简短确认已接手\n  并说明接下来的执行思路。\n\nGPT-6.2-Astra high · ~\\AppData\\Local\\Temp\\awb-acceptance-20261202-\n 114359\\Workbench-Handover-QA\n ⚠ 1 warning · f2 to view";
        assert_eq!(
            status(Agent::Codex, Status::Blocked, target_draft),
            Status::Done
        );
        assert!(handover_composer_has(
            Agent::Codex,
            target_draft,
            "handover-1796193501-1.md"
        ));

        let agy_without_hint = format!(
            "────────\n> {draft}\n  <<<AWB_HANDOVER_BEGIN:b9f4061e>>>\n────────\n    auto · Gemini 4 Neon · high"
        );
        assert!(handover_composer_has(
            Agent::Antigravity,
            &agy_without_hint,
            "b9f4061e"
        ));
        assert!(!handover_composer_empty(
            Agent::Antigravity,
            &agy_without_hint
        ));
    }

    #[test]
    fn kimi_framed_composer_distinguishes_trust_login_and_a_staged_draft() {
        let input = "╭──────╮\n│ >    │\n╰──────╯\nC:\\qa\ncontext: 0%";
        assert!(handover_composer_empty(Agent::Kimi, input));
        let draft = input.replace("│ >    │", "│ > abcd1234 │");
        assert!(handover_composer_has(Agent::Kimi, &draft, "abcd1234"));
        assert!(!handover_composer_empty(Agent::Kimi, &draft));
        let login = format!(
            "│ Welcome to Kimi Code! │\n│ Model: not set, run /login or /provider │\n{input}"
        );
        assert_eq!(
            handover_composer_status(Agent::Kimi, &login),
            Some(Status::Blocked)
        );

        let trust = "Trust this folder?\n↑↓ navigate · Enter select · Esc exit\nC:\\qa\nProject-level MCP servers are disabled\nTrust starts the listed project MCP targets\nTrust this folder\nEnable project MCP servers\n› Don't trust\nExit Kimi Code.";
        assert_eq!(
            handover_composer_status(Agent::Kimi, trust),
            Some(Status::Blocked)
        );
    }

    #[test]
    fn handover_empty_composer_requires_each_known_placeholder_or_a_blank_input() {
        for (agent, empty, with_draft) in [
            (
                Agent::Antigravity,
                "────────\n> Auto mode: edits & safe commands auto-approved (sh...\n────────\n? for shortcuts",
                "────────\n> Auto mode: I want to discuss approval modes\n────────\n? for shortcuts",
            ),
            (
                Agent::Codex,
                "› Ask Codex to do anything\n? for shortcuts",
                "› Ask Codex to do anything\nMore draft text\n? for shortcuts",
            ),
            (
                Agent::Claude,
                "───────\n❯\n───────\n[Workbench-Handover-QA](master* +1 ?1) | Cost: $0.00\nModel: glm-5.2/high/nofast | Duration: 35s\n⏩ auto mode on (shift+tab to cycle) · ← for agents",
                "───────\n❯ I am typing now\n───────\n? for shortcuts",
            ),
            (
                Agent::OpenCode,
                "┃ Ask anything... \"Implement pagination\"\n┃\n┃ Build · Codex\n╹▀▀\ntab agents ctrl+p commands",
                "┃ Add pagination\n┃\n┃ Build · Codex\n╹▀▀\ntab agents ctrl+p commands",
            ),
            (
                Agent::Kimi,
                "✨\nctrl+x to switch mode",
                "✨ Existing draft\nctrl+x to switch mode",
            ),
        ] {
            assert!(handover_composer_empty(agent, empty), "{agent:?}");
            assert!(!handover_composer_empty(agent, with_draft), "{agent:?}");
        }
    }

    #[test]
    fn codex_update_hook_review_and_rate_limits_are_human_confirmation_gates() {
        for panel in [
            "Update available · 0.172.0 -> 0.173.0\n1. Update now (runs `npm install -g @openai/codex`)\n2. Skip\n3. Skip until next version\nenter continue · esc skip",
            "Hooks need review\n2 hooks are new or changed.\nHooks can run outside the sandbox after you trust them.\n1. Review hooks\n2. Trust all and continue\n3. Continue without trusting (hooks won’t run)\nenter confirm · esc skip",
            "Approaching rate limits\nSwitch to gpt-6-luna for lower credit usage?\n› 1. Switch to gpt-6-luna\nFast and affordable model for easier tasks.\n2. Keep current model\n3. Keep current model (never show again)\nHide future rate limit reminders about switching models\nenter select · esc back",
        ] {
            let screen = format!("› Ask Codex to do anything\n? for shortcuts\n{panel}");
            assert_eq!(
                handover_composer_status(Agent::Codex, &screen),
                Some(Status::Blocked)
            );
            assert_eq!(
                status(Agent::Codex, Status::Ready, &screen),
                Status::Blocked
            );
            assert!(!handover_composer_empty(Agent::Codex, &screen));
        }
    }

    #[test]
    fn handover_draft_finds_a_wrapped_token_in_a_long_composer() {
        for (agent, marker) in [(Agent::Codex, '›'), (Agent::Claude, '❯')] {
            let screen = format!(
                "{marker} 真正的输入草稿\n{}AWB_HANDOVER:0123\nabcd\n─────────\n? for shortcuts",
                "很多后续内容\n".repeat(10)
            );
            assert!(handover_composer_has(agent, &screen, "0123abcd"));
            assert!(!handover_composer_empty(agent, &screen));
        }
    }

    #[test]
    fn codex_wrapped_queue_remains_working_and_status_footer_is_outside_the_composer() {
        let ready = "› Ask Codex to do anything\n\nGPT-6.2-Sol high · ~\\AppData\\Local\\Temp\\demo-\nproject · Previous prompt with token 0123abcd\n← for agents · ? for shortcuts";
        let queue = "• Messages to be submitted after next tool call (press esc to interrupt and\nsend immediately)\n↳ Queued content\n  continued content\n⚠ weekly limit: 6% left · /status";
        let active = format!("• Working (2s • esc to interrupt)\n{queue}\n{ready}");
        assert_eq!(
            handover_composer_status(Agent::Codex, &active),
            Some(Status::Working)
        );
        assert_eq!(
            status(Agent::Codex, Status::Ready, &active),
            Status::Working
        );
        assert!(!handover_composer_empty(Agent::Codex, &active));
        assert!(handover_composer_empty(Agent::Codex, ready));
        assert!(!handover_composer_has(Agent::Codex, ready, "0123abcd"));
    }

    #[test]
    fn approval_above_a_new_prompt_and_older_activity_do_not_override_idle() {
        let old = "Allow command?\nPress enter to confirm or esc to cancel";
        let live = format!("{old}\n• Finished the test\n›\n? for shortcuts");
        assert_eq!(status(Agent::Codex, Status::Blocked, &live), Status::Done);
        let above_tail = format!(
            "• Thinking (1s • esc to interrupt)\n{}›\n? for shortcuts",
            "output\n".repeat(25)
        );
        assert_eq!(
            status(Agent::Codex, Status::Working, &above_tail),
            Status::Done
        );
    }

    #[test]
    fn antigravity_uses_the_live_footer_when_the_mode_hint_is_missing() {
        let narrow = "────────────────\n> Auto mode: edits & safe commands auto-approved (sh...\n────────────────";
        let wide = "────────────────\n>\n────────────────";
        for composer in [narrow, wide] {
            let active =
                format!("⣾ Generating...\n{composer}\nesc to cancel   auto · Gemini 4 Neon · high");
            let finishing = format!(
                "Finished the test\n{composer}\nesc to cancel   auto · Gemini 4 Neon · high"
            );
            let done = format!(
                "Finished the test\n{composer}\n? for shortcuts   auto · Gemini 4 Neon · high"
            );
            assert_eq!(
                status(Agent::Antigravity, Status::Ready, &active),
                Status::Working
            );
            assert_eq!(
                status(Agent::Antigravity, Status::Done, &finishing),
                Status::Working
            );
            assert_eq!(
                status(Agent::Antigravity, Status::Working, &done),
                Status::Done
            );
        }
    }

    #[test]
    fn antigravity_question_menu_waits_for_human_input() {
        let panel = "? Which color would you like to use?\nQuestion\n────────────────\nQuestion 1/1: Which color would you like to use?\n> 1. Red\n2. Blue\n3. Write-in...\n↑/↓ Navigate · enter Select · esc Skip\nesc to cancel   auto · Gemini 4 Neon · high";
        assert_eq!(
            status(Agent::Antigravity, Status::Working, panel),
            Status::Blocked
        );
        let reply = format!(
            "{panel}\nThanks.\n────────────────\n>\n────────────────\n? for shortcuts   auto · Gemini 4 Neon · high"
        );
        assert_eq!(
            status(Agent::Antigravity, Status::Blocked, &reply),
            Status::Done
        );
    }

    #[test]
    fn antigravity_reports_pending_artifacts_until_review_is_submitted() {
        let badge = "1 artifact · /artifact to review";
        let composer = "────────────────\n>\n────────────────";
        let pending = format!("{badge}\n{composer}\n? for shortcuts   plan · Gemini 4 Neon · high");
        let active = format!("{badge}\n{composer}\nesc to cancel   plan · Gemini 4 Neon · high");
        let review = format!(
            "{badge}\n{composer}\nAction required (1 left)\n› □ new implementation_plan.md   open  approve reject\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  ctrl+g open in editor\nesc Done\nplan · Gemini 4 Neon · high"
        );
        let finished =
            format!("Review submitted\n{composer}\n? for shortcuts   plan · Gemini 4 Neon · high");
        assert_eq!(
            status(Agent::Antigravity, Status::Working, &active),
            Status::Working
        );
        assert_eq!(
            status(Agent::Antigravity, Status::Working, &pending),
            Status::Blocked
        );
        assert_eq!(
            status(Agent::Antigravity, Status::Blocked, &review),
            Status::Blocked
        );
        assert_eq!(
            status(Agent::Antigravity, Status::Blocked, &finished),
            Status::Done
        );
    }

    #[test]
    fn antigravity_recognizes_the_workspace_trust_confirmation() {
        let trust = "Do you trust the contents of this project?\nAntigravity CLI requires permission to read, edit, and execute files here.\n> Yes, I trust this folder\nNo, exit\n↑/↓ Navigate · enter Confirm\nGemini 4 Neon · high";
        assert_eq!(
            status(Agent::Antigravity, Status::Ready, trust),
            Status::Blocked
        );
    }

    #[test]
    fn representative_agent_prompts_support_the_same_transitions() {
        for (agent, active, approval, idle) in [
            (
                Agent::Claude,
                "✻ Testing… (10s)",
                "Bash command\nDo you want to proceed?\n❯ 1. Yes\n2. No\nEsc to cancel",
                "❯\n? for shortcuts",
            ),
            (
                Agent::Antigravity,
                "⠋ Thinking...",
                "Requesting permission for:\nDo you want to proceed?",
                ">\nAuto mode (shift+tab to cycle)",
            ),
            (
                Agent::OpenCode,
                "esc to interrupt",
                "△ Permission required",
                "Ask anything...\nshift+tab agents ctrl+p commands",
            ),
            (
                Agent::Kimi,
                "⠋ Thinking...",
                "Run this command?\nApprove once\nReject\n1/2/3/4 choose · ↵ confirm",
                "✨\nctrl+x to switch mode",
            ),
        ] {
            assert_eq!(
                status(agent, Status::Ready, active),
                Status::Working,
                "{agent:?}"
            );
            assert_eq!(
                status(agent, Status::Working, approval),
                Status::Blocked,
                "{agent:?}"
            );
            assert_eq!(
                status(agent, Status::Blocked, idle),
                Status::Done,
                "{agent:?}"
            );
        }
        assert_eq!(
            status(
                Agent::Antigravity,
                Status::Ready,
                "Welcome to the Antigravity CLI.\n⠋ Signing in..."
            ),
            Status::Ready
        );
    }

    #[test]
    fn contains_handles_empty_needle_without_panicking() {
        assert!(contains("abc", ""));
        assert!(contains("", ""));
        assert!(contains("Hello World", "WORLD"));
        assert!(!contains("", "a"));
        assert!(!contains("ab", "abc"));
    }
}
