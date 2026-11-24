use crate::conpty::ProcessEvidence;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Agent {
    Codex,
    Claude,
    Antigravity,
    OpenCode,
    Kimi,
}

impl Agent {
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Kimi => "Kimi Code",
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

pub fn status(agent: Agent, previous: Status, live_screen: &str) -> Status {
    const LINE_LIMIT: usize = 20;
    const BYTE_LIMIT: usize = 32_768;
    let start = live_screen.ceil_char_boundary(live_screen.len().saturating_sub(BYTE_LIMIT));
    let mut tail = [""; LINE_LIMIT];
    let mut count = 0;
    for line in live_screen[start..]
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        tail[count] = line;
        count += 1;
        if count == LINE_LIMIT {
            break;
        }
    }
    let lines = &mut tail[..count];
    lines.reverse();

    let prompt = current_prompt(agent, lines);
    let dialog = &lines[prompt.unwrap_or_else(|| count.saturating_sub(14))..];
    if blocked(agent, dialog) {
        return Status::Blocked;
    }

    // A live spinner can be immediately above a still-visible composer. Bound this
    // region so a prior turn's status in the transcript does not reach the next one.
    let activity = &lines[prompt.map_or(count.saturating_sub(8), |row| row.saturating_sub(4))..];
    if working(agent, activity) {
        return Status::Working;
    }

    match (prompt, previous) {
        (Some(_), Status::Working | Status::Blocked) => Status::Done,
        _ => previous,
    }
}

fn current_prompt(agent: Agent, lines: &[&str]) -> Option<usize> {
    let start = lines.len().saturating_sub(7);
    let composer = &lines[start..];
    let current_footer = match agent {
        Agent::Codex => has_any(composer, &["? for shortcuts", "context left"]),
        Agent::Claude => has_any(
            composer,
            &[
                "? for shortcuts",
                "shift+tab to cycle",
                "shift+tab to cycle modes",
            ],
        ),
        Agent::Antigravity => has_any(composer, &["shift+tab to cycle", "mode: idle", "/help for"]),
        Agent::OpenCode => has(composer, "tab agents") && has(composer, "ctrl+p commands"),
        Agent::Kimi => true,
    };
    if !current_footer {
        return None;
    }

    composer.iter().enumerate().rev().find_map(|(i, line)| {
        let at = start + i;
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
                }) || line.split_once('·').is_some_and(|(_, suffix)| {
                    let mut parts = suffix.split_whitespace();
                    matches!(parts.next().and_then(|n| n.parse::<u32>().ok()), Some(1..))
                        && parts.next().is_some_and(|part| part.starts_with("task"))
                })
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
}
