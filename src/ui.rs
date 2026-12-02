use std::{collections::HashMap, f32::consts::FRAC_PI_2};

use rune::{
    Color, Cursor, Cx, El, FileDialogOptions, Icon, LineCap, LoopSpec, MotionIntent, Path, Phase,
    PopupAnchor, PopupItem, PopupMenu, ScrollSpec, Shadow, Shape, Spring, TextStyle, Tx, canvas,
    col, el, icon, row, text, text_input,
};

use crate::agent_status::{Agent, Status};
use crate::app::{
    CloseTarget, ExternalProjectTarget, History, RecordingStatus, Section, Session, State,
};
use crate::handover::{HandoverDialog, HandoverDocViewer, HandoverFallback};
use crate::launch::codex_accounts;
use crate::projects::{Conversation, HistorySnapshot, Message, Project};
use crate::terminal_view::terminal_view;

const INK: u32 = 0x0c0c0e;
const SIDEBAR: u32 = 0x131316;
const SURFACE: u32 = 0x17171b;
const RAISED: u32 = 0x1f1f25;
const HOVER: u32 = 0x27272f;
const LINE: u32 = 0x32323c;
const FOREGROUND: u32 = 0xf5f5f7;
const MUTED: u32 = 0x8e8e93;
const ACCENT: u32 = 0x5bc0be;
const ACCENT_LINE: u32 = 0x469997;
const SELECTED: u32 = 0x202a2e;
const COPY_FILL: u32 = 0x1d4b4a;
const COPY_HOVER: u32 = 0x24605e;
const CLOSE_FILL: u32 = 0x7d323e;
const CLOSE_HOVER: u32 = 0x993e4c;
const DANGER: u32 = 0xff9b93;
const COMPLETE: u32 = 0x8fdca0;
const CONFIRM: u32 = 0xf5b58c;
const CONFIRM_FILL: u32 = 0x28211e;
const CONFIRM_LINE: u32 = 0x7c5d4d;
const HISTORY_PAGE: usize = 30;
const MESSAGE_PAGE: usize = 20;
const MESSAGE_PREVIEW_BYTES: usize = 2 * 1024;
const MESSAGE_DETAIL_BYTES: usize = 8 * 1024;
const SIDEBAR_MIN_WIDTH: f32 = 244.0;
const SIDEBAR_MAX_WIDTH: f32 = 600.0;
const WORKSPACE_MIN_WIDTH: f32 = 440.0;
const DIVIDER_WIDTH: f32 = 4.0;
const PROJECT_ROW_HEIGHT: f32 = 60.0;
const PROJECT_BRANCH_PB: f32 = 4.0;
const AGENT_TREE_ML: f32 = 20.0;
const AGENT_TREE_PL: f32 = 12.0;
const AGENT_TREE_PR: f32 = 8.0;
const AGENT_TREE_INSET: f32 = AGENT_TREE_ML + AGENT_TREE_PL;
const AGENT_ROW_HEIGHT: f32 = 48.0;
const AGENT_ROW_GAP: f32 = 8.0;
const AGENT_ICON_BOX: f32 = 28.0;
const AGENT_NODE_PADDING: f32 = 10.0;
const AGENT_ICON_CENTER_X: f32 = AGENT_TREE_PL + AGENT_NODE_PADDING + AGENT_ICON_BOX * 0.5;
const PROJECT_EXPANDED_PB: f32 = 8.0;
const PROJECT_PILL_INSET_Y: f32 = 4.0;
const PROJECT_PILL_RADIUS: f32 = 12.0;
const AGENT_PILL_RADIUS: f32 = 12.0;
const BORDER_BEAM_WIDTH: f32 = 1.5;
const BORDER_BEAM_PERIOD_SECS: f64 = 3.6;
const TREE_GUIDE_TOP_OVERLAP: f32 = 15.0;
const TREE_GUIDE_TRUNK_X: f32 = 2.0;
const TREE_GUIDE_END_X: f32 = 11.5;
const TREE_GUIDE_RADIUS: f32 = 5.5;
// Leading edge surges forward faster than the trailing edge so the capsule stretches like a
// liquid droplet while travelling, then settles with an elastic bounce.
const LIQUID_LEAD: Spring = Spring::new(0.28, 0.28);
const LIQUID_TRAIL: Spring = Spring::new(0.46, 0.20);
const DISCLOSURE_SPRING: Spring = Spring::new(0.22, 0.85);

static SPINNER_ARC: Icon = Icon {
    name: "agent-task-spinner-arc",
    view: 16.0,
    body: r#"<path d="M8 1.6 A6.4 6.4 0 0 1 13.54 11.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

static PROJECT_DISCLOSURE_CHEVRON: Icon = Icon {
    name: "project-disclosure-chevron",
    view: 16.0,
    body: r#"<path d="M6.25 4.25 L10.25 8 L6.25 11.75" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PROJECT_FOLDER_CLOSED: Icon = Icon {
    name: "project-folder-closed",
    view: 20.0,
    body: r#"<path d="M2.25 5.5 A2 2 0 0 1 4.25 3.5 H7.4 C8.05 3.5 8.65 3.82 9.02 4.35 L9.65 5.25 C9.95 5.68 10.45 5.95 10.98 5.95 H15.75 A2 2 0 0 1 17.75 7.95 V14.5 A2 2 0 0 1 15.75 16.5 H4.25 A2 2 0 0 1 2.25 14.5 Z" fill="currentColor" fill-opacity="0.16" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PROJECT_FOLDER_OPEN: Icon = Icon {
    name: "project-folder-open",
    view: 20.0,
    body: r#"<path d="M2.25 14.5 V5.5 A2 2 0 0 1 4.25 3.5 H7.35 C8.0 3.5 8.6 3.82 8.98 4.35 L9.6 5.25 C9.9 5.68 10.4 5.95 10.95 5.95 H14.75 A1.75 1.75 0 0 1 16.5 7.7 V8.75" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.25 14.75 L3.85 9.95 C4.1 9.2 4.8 8.7 5.6 8.7 H16.55 C17.55 8.7 18.25 9.65 17.95 10.6 L16.6 15.1 C16.35 15.92 15.6 16.5 14.75 16.5 H4.0 C3.0 16.5 2.25 15.72 2.25 14.75 Z" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PROJECT_PIN_OUTLINE: Icon = Icon {
    name: "project-pin-outline",
    view: 16.0,
    body: r#"<path d="M9.75 2.25 L13.75 6.25 L12.5 7.5 L11.85 6.85 L9.3 9.4 V11.25 L8.45 12.1 L3.9 7.55 L4.75 6.7 H6.6 L9.15 4.15 L8.5 3.5 Z" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.15 9.85 L2.25 13.75" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

static PROJECT_PIN_FILLED: Icon = Icon {
    name: "project-pin-filled",
    view: 16.0,
    body: r#"<path d="M9.75 2.25 L13.75 6.25 L12.5 7.5 L11.85 6.85 L9.3 9.4 V11.25 L8.45 12.1 L3.9 7.55 L4.75 6.7 H6.6 L9.15 4.15 L8.5 3.5 Z" fill="currentColor" fill-opacity="0.34" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.15 9.85 L2.25 13.75" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round"/>"#,
};

fn color(hex: u32) -> Color {
    color_alpha(hex, 1.0)
}

fn color_alpha(hex: u32, alpha: f32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((hex >> shift) & 0xff) as f32 / 255.0);
    Color {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: alpha,
    }
}

fn label(content: impl Into<String>, size: f32, weight: f32, tone: u32) -> El {
    text(content)
        .font(TextStyle::new(size, weight))
        .color(color(tone))
}

fn path_label(path: String) -> El {
    text(path.clone())
        .font(TextStyle::new(12.0, 400.0).mono())
        .color(color(MUTED))
        .min_w(0.0)
        .truncate_middle()
        .help_when_truncated(path)
}

fn button(
    key: impl Into<String>,
    title: &str,
    active: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let base = row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(32.0)
        .px(12.0)
        .center()
        .radius(8.0)
        .continuous_corners();
    let styled = if active {
        base.fill(color_alpha(ACCENT, 0.20))
            .hover(color_alpha(ACCENT, 0.28))
            .border(1.0, color_alpha(ACCENT, 0.42))
    } else {
        base.fill(color(RAISED))
            .hover(color(HOVER))
            .border(1.0, color_alpha(LINE, 0.45))
    };
    styled
        .child(label(
            title,
            13.0,
            if active { 560.0 } else { 450.0 },
            FOREGROUND,
        ))
        .on_press_tx(action)
}

fn divider() -> El {
    el().w_full().h(1.0).fill(color_alpha(LINE, 0.28))
}

pub fn view(state: &State, _: &mut Cx<State>) -> El {
    let maximum = (state.window_width - WORKSPACE_MIN_WIDTH - DIVIDER_WIDTH)
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    let width = state
        .sidebar_width
        .unwrap_or((state.window_width * 0.29).clamp(282.0, 388.0))
        .clamp(SIDEBAR_MIN_WIDTH, maximum);
    let mut counts = [0; 3];
    let mut waiting = Vec::new();
    for session in state.sessions.iter().filter(|s| s.process.is_some()) {
        match session.agent {
            Some((_, Status::Blocked)) => {
                counts[0] += 1;
                waiting.push(session);
            }
            Some((_, Status::Working)) => counts[1] += 1,
            Some((_, Status::Done)) => counts[2] += 1,
            _ => {}
        }
    }
    let current = state
        .selected_session()
        .filter(|_| state.section == Section::Terminal);
    let next = current
        .and_then(|current| waiting.iter().position(|session| session.id == current.id))
        .map_or(0, |index| (index + 1) % waiting.len());
    let blocked = waiting.get(next).copied();
    col()
        .key("workbench")
        .w_full()
        .h_full()
        .fill(color(INK))
        .on_layout(|state: &mut State, [_, _, width, _]| state.window_width = width)
        .child(topbar(state))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar(state, width, counts[0], blocked))
                .child(sidebar_divider(width, maximum))
                .child(workspace(state)),
        )
        .child(statusbar(state, counts))
        .children(match state.closing {
            Some(CloseTarget::Terminal(id)) => state
                .sessions
                .iter()
                .find(|session| session.id == id)
                .map(terminal_close_confirmation),
            _ => None,
        })
        .children(state.history_deletion.as_ref().map(|deletion| {
            destructive_confirmation(
                "history-delete",
                "删除对话记录？".into(),
                format!("「{}」将从本机工作台的对话记录中移除。", deletion.title),
                "删除",
                |state, tx| {
                    state.history_deletion = None;
                    tx.instant();
                },
                State::confirm_history_delete,
            )
        }))
        .children(
            state
                .handover_dialog
                .as_ref()
                .map(|dialog| handover_dialog(state, dialog)),
        )
        .children(
            state
                .handover_doc_viewer
                .as_ref()
                .map(|doc| handover_doc_viewer(state, doc)),
        )
}

fn terminal_mark(tone: u32) -> El {
    canvas(
        Shape::new()
            .stroke([[4.0, 5.0], [8.0, 9.0], [4.0, 13.0]], 1.5, color(tone))
            .stroke([[10.0, 13.0], [15.0, 13.0]], 1.5, color(tone)),
    )
    .size(18.0, 18.0)
    .a11y_hidden()
}

fn topbar(state: &State) -> El {
    let launching = state.launching();
    let project_info = state.project.map(|index| {
        let project = &state.catalog.projects[index];
        let directory = match state.section {
            Section::Terminal => state
                .selected_session()
                .map(|session| session.working_dir())
                .unwrap_or_else(|| project.working_dir()),
            Section::History => &project.path,
        }
        .display()
        .to_string();
        (project.name(), directory)
    });
    let left = match project_info {
        Some((name, directory)) => row()
            .grow(1.0)
            .min_w(0.0)
            .gap(10.0)
            .center_y()
            .children(state.agent_icons.as_ref().map(|icons| icons.workbench()))
            .child(
                label(name.clone(), 14.5, 660.0, FOREGROUND)
                    .min_w(0.0)
                    .truncate()
                    .help_when_truncated(name),
            )
            .child(
                el().w(1.0)
                    .h(12.0)
                    .fill(color_alpha(LINE, 0.55))
                    .a11y_hidden(),
            )
            .child(path_label(directory).grow(1.0)),
        None => row()
            .grow(1.0)
            .min_w(0.0)
            .gap(10.0)
            .center_y()
            .children(state.agent_icons.as_ref().map(|icons| icons.workbench()))
            .child(label("Agent Workbench", 14.5, 660.0, FOREGROUND)),
    };
    row()
        .key("topbar")
        .w_full()
        .h(42.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .fill(color(SURFACE))
        .border_sides([0.0, 0.0, 1.0, 0.0], color_alpha(LINE, 0.32))
        .child(left)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .children(
                    (launching > 0)
                        .then(|| label(format!("{launching} 个终端正在启动"), 11.5, 400.0, MUTED)),
                )
                .children(state.project.map(|_| section_switch(state.section)))
                .children(state.project.map(|_| {
                    el().w(1.0)
                        .h(16.0)
                        .fill(color_alpha(LINE, 0.42))
                        .a11y_hidden()
                }))
                .child(
                    button("quit-workbench", "退出", false, |_, tx| tx.quit())
                        .h(28.0)
                        .px(10.0)
                        .label("退出工作台")
                        .help("退出工作台并结束其中的终端"),
                ),
        )
}

fn sidebar_divider(width: f32, maximum: f32) -> El {
    el().key("sidebar-divider")
        .role("separator")
        .label("调整项目列表宽度")
        .w(DIVIDER_WIDTH)
        .h_full()
        .fill(color(INK))
        .cursor(Cursor::ResizeColumn)
        .hover(color_alpha(ACCENT, 0.14))
        .drag_threshold(0.0)
        .on_drag(move |state: &mut State, drag, tx| match drag.phase {
            // Preserve the automatic width on cancel; negative means no user override.
            Phase::Down => drag.data = state.sidebar_width.unwrap_or(-width),
            Phase::Move => {
                state.sidebar_width = Some(
                    (drag.data.abs().min(maximum) + drag.dx).clamp(SIDEBAR_MIN_WIDTH, maximum),
                );
                tx.instant();
            }
            Phase::Up if drag.cancelled() => {
                state.sidebar_width = (drag.data >= 0.0).then_some(drag.data);
                tx.instant();
            }
            Phase::Up => {}
        })
        .range_value(
            f64::from(width),
            f64::from(SIDEBAR_MIN_WIDTH),
            f64::from(maximum),
        )
        .focusable(true)
        .on_step(move |state: &mut State, steps, tx| {
            state.sidebar_width =
                Some((width + steps as f32 * 16.0).clamp(SIDEBAR_MIN_WIDTH, maximum));
            tx.instant();
        })
        .child(
            el().w(1.0)
                .h_full()
                .fill(color_alpha(LINE, 0.38))
                .a11y_hidden(),
        )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SidebarPillTarget {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SidebarBorderBeamTarget {
    index: usize,
    y: f32,
    w: f32,
    h: f32,
}

struct SidebarBranchMetrics {
    project_index: usize,
    expanded: bool,
    agents: Vec<(u64, Status)>,
}

#[derive(Clone, Copy)]
struct ProjectAgent {
    id: u64,
    agent: Agent,
    status: Status,
    from: Option<u64>,
    generation: Option<u32>,
}

fn order_project_agents(agents: &[ProjectAgent]) -> Vec<ProjectAgent> {
    let mut children: HashMap<u64, Vec<ProjectAgent>> = HashMap::new();
    let mut roots = Vec::new();
    for agent in agents {
        // A child always has a newer terminal ID. An invisible parent leaves a root.
        if let Some(parent) = agent.from.filter(|parent| {
            *parent < agent.id && agents.binary_search_by_key(parent, |node| node.id).is_ok()
        }) {
            children.entry(parent).or_default().push(*agent);
        } else {
            roots.push(*agent);
        }
    }

    let mut stack = roots
        .into_iter()
        .rev()
        .map(|node| (node, false))
        .collect::<Vec<_>>();
    let mut ordered = Vec::with_capacity(agents.len());
    while let Some((node, visited)) = stack.pop() {
        if !visited && let Some(branch) = children.remove(&node.id) {
            stack.push((node, true));
            stack.extend(branch.into_iter().map(|child| (child, false)));
        } else {
            ordered.push(node);
        }
    }
    ordered
}

fn compute_sidebar_layout(
    branches: &[SidebarBranchMetrics],
    selected_project: Option<usize>,
    active_agent: Option<u64>,
    list_width: f32,
) -> (Option<SidebarPillTarget>, Option<SidebarBorderBeamTarget>) {
    let mut cursor_y = 0.0;
    let mut pill = None;
    let mut beam = None;
    for branch in branches {
        let show_agents = branch.expanded && !branch.agents.is_empty();
        let agents_height = if show_agents {
            let count = branch.agents.len() as f32;
            count * AGENT_ROW_HEIGHT + (count - 1.0) * AGENT_ROW_GAP + PROJECT_EXPANDED_PB
        } else {
            0.0
        };
        let card_h = PROJECT_ROW_HEIGHT + agents_height;
        if selected_project == Some(branch.project_index) {
            if should_show_project_border_beam(true, branch.expanded, !branch.agents.is_empty()) {
                beam = Some(SidebarBorderBeamTarget {
                    index: branch.project_index,
                    y: cursor_y,
                    w: list_width.max(0.0),
                    h: card_h,
                });
            }
            let mut matched_agent = None;
            if show_agents
                && let Some(active_id) = active_agent
                && let Some((pos, &(_, status))) = branch
                    .agents
                    .iter()
                    .enumerate()
                    .find(|(_, (id, _))| *id == active_id)
            {
                let y =
                    cursor_y + PROJECT_ROW_HEIGHT + pos as f32 * (AGENT_ROW_HEIGHT + AGENT_ROW_GAP);
                matched_agent = Some(SidebarPillTarget {
                    x: AGENT_TREE_INSET,
                    y,
                    w: (list_width - AGENT_TREE_INSET - AGENT_TREE_PR).max(0.0),
                    h: AGENT_ROW_HEIGHT,
                    radius: AGENT_PILL_RADIUS,
                    blocked: status == Status::Blocked,
                });
            }
            pill = matched_agent.or(Some(SidebarPillTarget {
                x: 0.0,
                y: cursor_y + PROJECT_PILL_INSET_Y,
                w: list_width.max(0.0),
                h: PROJECT_ROW_HEIGHT - PROJECT_PILL_INSET_Y * 2.0,
                radius: PROJECT_PILL_RADIUS,
                blocked: false,
            }));
        }
        cursor_y += card_h + PROJECT_BRANCH_PB;
    }
    (pill, beam)
}

fn sidebar_glass_pill(target: SidebarPillTarget) -> El {
    let (tint, top_sheen, bottom_sheen, rim_top, rim_bottom, inner_glow) = if target.blocked {
        (
            color_alpha(CONFIRM, 0.14),
            color_alpha(0xfff1e6, 0.22),
            color_alpha(CONFIRM, 0.04),
            color_alpha(0xffdfc9, 0.62),
            color_alpha(CONFIRM_LINE, 0.26),
            color_alpha(0xfff3ea, 0.28),
        )
    } else {
        (
            color_alpha(ACCENT, 0.16),
            color_alpha(0xeaf9ff, 0.24),
            color_alpha(ACCENT, 0.04),
            color_alpha(0xdff8f8, 0.56),
            color_alpha(ACCENT_LINE, 0.24),
            color_alpha(0xf0fbff, 0.26),
        )
    };
    el().key("sidebar-glass-pill")
        .a11y_hidden()
        .paint_order(-1)
        .absolute(target.x, target.y)
        .size(target.w, target.h)
        .radius(target.radius)
        .continuous_corners()
        .backdrop_blur(12.0)
        .fill(tint)
        .gradient(top_sheen, bottom_sheen)
        .border_gradient(1.0, rim_top, rim_bottom)
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 7.0,
            spread: 0.0,
            color: inner_glow,
            inset: true,
        })
        .shadow(4.0, 14.0, color_alpha(INK, 0.34))
        .motion(LIQUID_LEAD)
        .lead(LIQUID_LEAD, LIQUID_TRAIL)
        .motion_intent(MotionIntent::OVERSHOOT)
}

fn should_show_project_border_beam(selected: bool, expanded: bool, has_agents: bool) -> bool {
    selected && expanded && has_agents
}

fn project_border_beam(target: SidebarBorderBeamTarget, working: bool) -> El {
    let card_w = target.w.max(0.0);
    let card_h = target.h.max(0.0);
    let diameter = card_w.hypot(card_h) + 24.0;
    let inner_w = (card_w - BORDER_BEAM_WIDTH * 2.0).max(0.0);
    let inner_h = (card_h - BORDER_BEAM_WIDTH * 2.0).max(0.0);
    let inner_radius = (PROJECT_PILL_RADIUS - BORDER_BEAM_WIDTH).max(0.0);
    let rotor = el()
        .key(format!("project-border-beam-rotor-{}", target.index))
        .a11y_hidden()
        .absolute((card_w - diameter) * 0.5, (card_h - diameter) * 0.5)
        .size(diameter, diameter)
        .radial_gradient(
            [0.86, 0.5],
            [diameter * 0.42, diameter * 0.14],
            [
                (0.0, color_alpha(0xeefcff, 0.98)),
                (0.28, color_alpha(0x7ee8e6, 0.85)),
                (0.62, color_alpha(ACCENT, 0.32)),
                (1.0, Color::TRANSPARENT),
            ],
        );
    let rotor = if working {
        rotor.looping(LoopSpec::rotation(BORDER_BEAM_PERIOD_SECS))
    } else {
        rotor
    };
    el().key(format!("project-border-beam-{}", target.index))
        .a11y_hidden()
        .paint_order(-2)
        .absolute(0.0, target.y)
        .size(card_w, card_h)
        .radius(PROJECT_PILL_RADIUS)
        .continuous_corners()
        .clip_rounded(PROJECT_PILL_RADIUS)
        .border(1.0, color_alpha(ACCENT_LINE, 0.34))
        .child(rotor)
        .child(
            el().key(format!("project-border-beam-inner-{}", target.index))
                .a11y_hidden()
                .absolute(BORDER_BEAM_WIDTH, BORDER_BEAM_WIDTH)
                .size(inner_w, inner_h)
                .radius(inner_radius)
                .continuous_corners()
                .fill(color(0x18181d))
                .gradient(color_alpha(0xf5f5f7, 0.03), Color::TRANSPARENT),
        )
}

fn sidebar(state: &State, width: f32, pending: usize, blocked: Option<&Session>) -> El {
    let filter = state.project_filter.text.to_lowercase();
    let mut agents = vec![Vec::new(); state.catalog.projects.len()];
    for session in state
        .sessions
        .iter()
        .filter(|session| session.process.is_some())
    {
        if let Some((agent, status)) = session.agent {
            let delivered = !state.handover_target_pending(session.id);
            agents[session.project].push(ProjectAgent {
                id: session.id,
                agent,
                status,
                from: session.handover_from.filter(|_| delivered),
                generation: session.handover_generation.filter(|_| delivered),
            });
        }
    }
    for branch in &mut agents {
        if branch.iter().any(|agent| agent.from.is_some()) {
            *branch = order_project_agents(branch);
        }
    }
    let active_agent = state
        .selected_session()
        .filter(|_| state.section == Section::Terminal)
        .map(|session| session.id);
    let visible_projects = state
        .catalog
        .ordered()
        .filter(|(_, project)| {
            filter.is_empty()
                || project.name().to_lowercase().contains(&filter)
                || project
                    .path
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&filter)
                || project
                    .working_dir()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&filter)
        })
        .collect::<Vec<_>>();
    let inset = if width < 350.0 { 16.0 } else { 24.0 };
    let list_width = state
        .sidebar_list_width
        .unwrap_or((width - inset * 2.0).max(0.0));
    let metrics = visible_projects
        .iter()
        .map(|&(index, _)| SidebarBranchMetrics {
            project_index: index,
            expanded: state.project_expanded(index),
            agents: agents[index]
                .iter()
                .map(|agent| (agent.id, agent.status))
                .collect(),
        })
        .collect::<Vec<_>>();
    let (pill_target, border_beam) =
        compute_sidebar_layout(&metrics, state.project, active_agent, list_width);
    let projects = visible_projects
        .into_iter()
        .map(|(index, project)| {
            let expanded = state.project_expanded(index);
            let agent_has_pill = state.project == Some(index)
                && expanded
                && active_agent.is_some_and(|active_id| {
                    agents[index].iter().any(|agent| agent.id == active_id)
                });
            project_branch(
                state,
                index,
                project,
                &agents[index],
                active_agent,
                state.project == Some(index) && !agent_has_pill,
            )
        })
        .collect::<Vec<_>>();
    let list = if projects.is_empty() && !filter.is_empty() {
        col().child(label("没有匹配的项目", 12.5, 450.0, MUTED))
    } else {
        col()
            .key("projects-list")
            .w_full()
            .on_layout(|state: &mut State, [_, _, w, _]| {
                if state
                    .sidebar_list_width
                    .is_none_or(|prev| (prev - w).abs() > 0.5)
                {
                    state.sidebar_list_width = Some(w);
                }
            })
            .child(
                el().key("sidebar-ambient-glow")
                    .a11y_hidden()
                    .paint_order(-3)
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .radial_gradient(
                        [0.22, 0.16],
                        [240.0, 220.0],
                        [
                            (0.0, color_alpha(ACCENT, 0.11)),
                            (0.55, color_alpha(SELECTED, 0.06)),
                            (1.0, Color::TRANSPARENT),
                        ],
                    ),
            )
            .children(border_beam.map(|target| {
                let working = agents[target.index]
                    .iter()
                    .any(|agent| agent.status == Status::Working);
                project_border_beam(target, working)
            }))
            .children(pill_target.map(sidebar_glass_pill))
            .children(projects)
    };
    col()
        .key("sidebar")
        .w(width)
        .min_w(width)
        .h_full()
        .px(inset)
        .py(14.0)
        .gap(10.0)
        .fill(color(SIDEBAR))
        .child(
            row()
                .key("sidebar-header")
                .w_full()
                .justify_between()
                .center_y()
                .gap(8.0)
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(label("项目", 14.5, 660.0, FOREGROUND))
                        .child(
                            row()
                                .h(18.0)
                                .px(6.0)
                                .center()
                                .radius(9.0)
                                .fill(color(RAISED))
                                .child(label(
                                    state.catalog.projects.len().to_string(),
                                    11.0,
                                    500.0,
                                    MUTED,
                                )),
                        ),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            button("new-project", "新建", true, |state, _| {
                                state.new_project()
                            })
                            .h(28.0)
                            .px(10.0)
                            .label("新建项目")
                            .help("新建项目目录")
                            .disabled(state.catalog_busy),
                        )
                        .child(
                            button("add-project", "添加", false, State::choose_folder)
                                .h(28.0)
                                .px(10.0)
                                .label("添加项目")
                                .help("添加已有项目目录")
                                .disabled(state.catalog_busy),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .fill(color(SURFACE))
                .border(1.0, color_alpha(LINE, 0.45))
                .child(
                    el().size(15.0, 15.0)
                        .a11y_hidden()
                        .child(
                            el().size(10.0, 10.0)
                                .absolute(1.0, 1.0)
                                .radius(5.0)
                                .border(1.25, color(MUTED)),
                        )
                        .child(
                            canvas(Shape::new().stroke(
                                [[9.5, 9.5], [13.0, 13.0]],
                                1.25,
                                color(MUTED),
                            ))
                            .size(15.0, 15.0)
                            .absolute(0.0, 0.0),
                        ),
                )
                .child(
                    text_input(&state.project_filter, TextStyle::new(12.5, 400.0))
                        .key("project-search")
                        .label("搜索项目")
                        .grow(1.0)
                        .min_w(0.0)
                        .py(4.0)
                        .color(color(FOREGROUND))
                        .placeholder("搜索项目或目录", color(MUTED))
                        .on_edit(|state: &mut State| &mut state.project_filter),
                ),
        )
        .children(blocked.map(|session| attention(state, pending, session)))
        .child(
            col()
                .key("projects")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

fn project_branch(
    state: &State,
    index: usize,
    project: &Project,
    agents: &[ProjectAgent],
    active_agent: Option<u64>,
    pill_on_header: bool,
) -> El {
    let selected = state.project == Some(index);
    let expanded = state.project_expanded(index);
    let show_border_beam = should_show_project_border_beam(selected, expanded, !agents.is_empty());
    let directory = project.path.display().to_string();
    let heading = row()
        .key(format!("project-{index}"))
        .role("button")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .center_y()
        .child(
            col()
                .min_w(0.0)
                .grow(1.0)
                .gap(4.0)
                .child(
                    row().min_w(0.0).gap(7.0).center_y().child(
                        label(
                            project.name(),
                            15.5,
                            650.0,
                            if selected { ACCENT } else { FOREGROUND },
                        )
                        .min_w(0.0)
                        .truncate(),
                    ),
                )
                .child(path_label(directory)),
        )
        .on_press_tx(move |state: &mut State, tx| state.select_project(index, tx));
    let disclosure = if agents.is_empty() {
        el().w(24.0).a11y_hidden()
    } else {
        let accessible = if expanded {
            "收起 Agent"
        } else {
            "展开 Agent"
        };
        el().key(format!("project-toggle-{index}"))
            .role("button")
            .label(accessible)
            .expanded(expanded)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .size(24.0, 28.0)
            .center()
            .radius(6.0)
            .hover(color(RAISED))
            .child(
                icon(&PROJECT_DISCLOSURE_CHEVRON, 14.0)
                    .key(format!("project-toggle-icon-{index}"))
                    .color(if selected && expanded {
                        color_alpha(ACCENT, 0.88)
                    } else if expanded {
                        color_alpha(FOREGROUND, 0.68)
                    } else {
                        color(MUTED)
                    })
                    .rotate(if expanded { FRAC_PI_2 } else { 0.0 })
                    .motion(DISCLOSURE_SPRING)
                    .a11y_hidden(),
            )
            .on_press(move |state: &mut State| state.toggle_project(index))
    };
    let folder_open = expanded && !agents.is_empty();
    let folder_color = if selected {
        color(ACCENT)
    } else if folder_open {
        color_alpha(ACCENT, 0.86)
    } else {
        color_alpha(ACCENT, 0.72)
    };
    let folder_icon = icon(
        if folder_open {
            &PROJECT_FOLDER_OPEN
        } else {
            &PROJECT_FOLDER_CLOSED
        },
        18.0,
    )
    .key(format!("project-folder-icon-{index}"))
    .color(folder_color)
    .a11y_hidden();
    let mut branch = col()
        .key(format!("project-branch-{index}"))
        .w_full()
        .pb(PROJECT_BRANCH_PB)
        .child(
            row()
                .w_full()
                .h(PROJECT_ROW_HEIGHT)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .hover_group()
                .radius(PROJECT_PILL_RADIUS)
                .continuous_corners()
                .hover(if pill_on_header || show_border_beam {
                    color_alpha(0xf5f5f7, 0.04)
                } else {
                    color_alpha(HOVER, 0.72)
                })
                .on_secondary_press(move |state: &mut State, press, tx| {
                    if state.catalog_busy {
                        return;
                    }
                    let pinned = state.catalog.projects[index].pinned;
                    let menu = PopupMenu::new()
                        .item(PopupItem::new(
                            "pin",
                            if pinned { "取消置顶" } else { "置顶" },
                        ))
                        .separator()
                        .item(PopupItem::new("close-project", "关闭项目"));
                    tx.popup_menu(
                        menu,
                        press,
                        move |state: &mut State, picked, _| match picked {
                            Some("pin") => state.set_project_pinned(index, !pinned),
                            Some("close-project") => state.ask_close_project(index),
                            _ => {}
                        },
                    );
                })
                .child(disclosure)
                .child(folder_icon)
                .child(heading)
                .children((!agents.is_empty()).then(|| {
                    let waiting = agents
                        .iter()
                        .filter(|agent| agent.status == Status::Blocked)
                        .count();
                    if !expanded && waiting > 0 {
                        label(format!("{waiting} 待确认"), 12.0, 600.0, CONFIRM)
                    } else {
                        label(agents.len().to_string(), 12.0, 400.0, MUTED)
                    }
                }))
                .child({
                    let pinned = project.pinned;
                    let add_btn = button(
                        format!("new-terminal-{index}"),
                        "＋",
                        selected,
                        move |state, tx| {
                            state.open_project_terminal(index, tx);
                        },
                    )
                    .h(28.0)
                    .px(8.0)
                    .help("新建终端")
                    .label(format!("在 {} 新建终端", project.name()));
                    let add_btn = if selected {
                        add_btn
                    } else {
                        add_btn.group_opacity(0.0, 1.0)
                    };
                    let pin_btn = el()
                        .key(format!("pin-project-{index}"))
                        .role("button")
                        .label(if pinned {
                            format!("取消置顶 {}", project.name())
                        } else {
                            format!("置顶 {}", project.name())
                        })
                        .help(if pinned {
                            "取消置顶"
                        } else {
                            "置顶项目"
                        })
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(26.0, 28.0)
                        .center()
                        .radius(7.0)
                        .continuous_corners()
                        .fill(if pinned {
                            color_alpha(ACCENT, 0.14)
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover(if pinned {
                            color_alpha(ACCENT, 0.24)
                        } else {
                            color_alpha(RAISED, 0.85)
                        })
                        .border(
                            if pinned { 1.0 } else { 0.0 },
                            if pinned {
                                color_alpha(ACCENT, 0.34)
                            } else {
                                Color::TRANSPARENT
                            },
                        )
                        .disabled(state.catalog_busy)
                        .child(
                            icon(
                                if pinned {
                                    &PROJECT_PIN_FILLED
                                } else {
                                    &PROJECT_PIN_OUTLINE
                                },
                                14.5,
                            )
                            .key(format!("project-pin-icon-{index}"))
                            .color(if pinned {
                                color(ACCENT)
                            } else {
                                color_alpha(MUTED, 0.45)
                            })
                            .a11y_hidden(),
                        )
                        .on_press(move |state: &mut State| {
                            state.set_project_pinned(index, !pinned)
                        });
                    row().gap(4.0).center_y().child(add_btn).child(pin_btn)
                }),
        );
    if expanded && !agents.is_empty() {
        branch = branch.child(
            col()
                .key(format!("project-agents-{index}"))
                .ml(AGENT_TREE_ML)
                .pl(AGENT_TREE_PL)
                .pr(AGENT_TREE_PR)
                .pb(PROJECT_EXPANDED_PB)
                .gap(AGENT_ROW_GAP)
                .child(project_agent_tree_guides(index, agents.len(), selected))
                .children(project_handover_links(index, agents))
                .children(agents.iter().map(|agent| {
                    agent_node(state, *agent, agents, active_agent == Some(agent.id))
                })),
        );
    }
    branch
}

fn agent_guide_mid_y(index: usize) -> f32 {
    TREE_GUIDE_TOP_OVERLAP + agent_mid_y(index)
}

fn agent_mid_y(index: usize) -> f32 {
    index as f32 * (AGENT_ROW_HEIGHT + AGENT_ROW_GAP) + AGENT_ROW_HEIGHT * 0.5
}

fn project_agent_tree_guides(project_index: usize, count: usize, selected: bool) -> El {
    let last_mid_y = agent_guide_mid_y(count.saturating_sub(1));
    let mut path = Path::new()
        .move_to([TREE_GUIDE_TRUNK_X, 0.0])
        .line_to([
            TREE_GUIDE_TRUNK_X,
            (last_mid_y - TREE_GUIDE_RADIUS).max(0.0),
        ])
        .quad_to(
            [TREE_GUIDE_TRUNK_X, last_mid_y],
            [TREE_GUIDE_TRUNK_X + TREE_GUIDE_RADIUS, last_mid_y],
        )
        .line_to([TREE_GUIDE_END_X, last_mid_y]);
    for i in 0..count.saturating_sub(1) {
        let mid_y = agent_guide_mid_y(i);
        path = path
            .move_to([TREE_GUIDE_TRUNK_X, (mid_y - TREE_GUIDE_RADIUS).max(0.0)])
            .quad_to(
                [TREE_GUIDE_TRUNK_X, mid_y],
                [TREE_GUIDE_TRUNK_X + TREE_GUIDE_RADIUS, mid_y],
            )
            .line_to([TREE_GUIDE_END_X, mid_y]);
    }
    // Paint strokes opaque inside Shape and apply translucency on the canvas element so
    // intermediate branch junctions composite once without double-blending.
    let (tone, alpha) = if selected {
        (ACCENT_LINE, 0.72)
    } else {
        (0x4a4a58, 0.76)
    };
    let shape = Shape::new().stroke_path(&path, 1.25, LineCap::Round, color(tone));
    canvas(shape)
        .key(format!("project-agent-guides-{project_index}"))
        .a11y_hidden()
        .absolute(-TREE_GUIDE_TRUNK_X, -TREE_GUIDE_TOP_OVERLAP)
        .size(TREE_GUIDE_END_X + 2.5, last_mid_y + 4.0)
        .opacity(alpha)
}

fn project_handover_links(project: usize, agents: &[ProjectAgent]) -> Option<El> {
    let x = AGENT_ICON_CENTER_X;
    let half = AGENT_ICON_BOX * 0.5 + 1.0;
    let mut path = Path::new();
    let mut has_links = false;
    for (target, node) in agents.iter().enumerate() {
        let Some(source) = node
            .from
            .and_then(|parent| agents.iter().position(|a| a.id == parent))
        else {
            continue;
        };
        if source <= target {
            continue;
        }
        has_links = true;
        if source == target + 1 {
            let from = agent_mid_y(source) - half;
            let to = agent_mid_y(target) + half;
            let mid = (from + to) * 0.5;
            path = path
                .move_to([x, from])
                .line_to([x, to])
                .move_to([x - 3.5, mid + 3.0])
                .line_to([x, mid - 1.5])
                .line_to([x + 3.5, mid + 3.0]);
        } else {
            let edge = x - half;
            let rail = edge - 5.0;
            let from = agent_mid_y(source);
            let to = agent_mid_y(target);
            path = path
                .move_to([edge, from])
                .line_to([rail + 2.0, from])
                .quad_to([rail, from], [rail, from - 2.0])
                .line_to([rail, to + 2.0])
                .quad_to([rail, to], [rail + 2.0, to])
                .line_to([edge, to])
                .move_to([edge - 3.0, to - 3.0])
                .line_to([edge, to])
                .line_to([edge - 3.0, to + 3.0]);
        }
    }
    has_links.then(|| {
        canvas(Shape::new().stroke_path(&path, 1.5, LineCap::Round, color(COMPLETE)))
            .key(format!("project-handover-links-{project}"))
            .a11y_hidden()
            .paint_order(1)
            .absolute(0.0, 0.0)
            .size(
                x + 5.0,
                agent_mid_y(agents.len() - 1) + AGENT_ROW_HEIGHT * 0.5,
            )
    })
}

fn agent_menu(can_handover: bool) -> PopupMenu {
    PopupMenu::new()
        .item(PopupItem::new("handover-agent", "交接至新会话").enabled(can_handover))
        .separator()
        .item(PopupItem::new("close-agent", "关闭"))
}

fn agent_node(state: &State, node: ProjectAgent, branch: &[ProjectAgent], selected: bool) -> El {
    let ProjectAgent {
        id,
        agent,
        status,
        from,
        generation,
    } = node;
    let name = format!("{} · {id}", agent.label());
    let successors = branch
        .iter()
        .filter(|node| node.from == Some(id))
        .map(|node| format!("{} · {}", node.agent.label(), node.id))
        .collect::<Vec<_>>();
    let mut detail = Vec::new();
    if let Some(parent) = from {
        let source = branch.iter().find(|node| node.id == parent).map_or_else(
            || parent.to_string(),
            |node| format!("{} · {parent}", node.agent.label()),
        );
        detail.push(format!("承接自 {source}"));
    }
    if !successors.is_empty() {
        detail.push(format!("已交棒给 {}", successors.join("、")));
    }
    let badge = generation
        .map(|n| (format!("接棒 #{n}"), true))
        .or_else(|| (!successors.is_empty()).then(|| ("已交棒".into(), false)));
    let linked = badge.is_some();
    let (background, border, hover_fill) = match (selected, status) {
        (true, _) => (
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            color_alpha(0xeaf9ff, 0.04),
        ),
        (false, Status::Blocked) => (
            color_alpha(CONFIRM_FILL, 0.85),
            color_alpha(CONFIRM_LINE, 0.85),
            color_alpha(0x443f50, 0.9),
        ),
        _ => (
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            color_alpha(HOVER, 0.65),
        ),
    };
    row()
        .key(format!("agent-node-{id}"))
        .role("button")
        .label(format!("{name} {}", status_label(status)))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(AGENT_ROW_HEIGHT)
        .px(AGENT_NODE_PADDING)
        .gap(9.0)
        .center_y()
        .radius(AGENT_PILL_RADIUS)
        .continuous_corners()
        .fill(background)
        .hover(hover_fill)
        .border(if selected { 0.0 } else { 1.0 }, border)
        .child(
            el().key(format!("agent-icon-box-{id}"))
                .size(AGENT_ICON_BOX, AGENT_ICON_BOX)
                .center()
                .radius(8.0)
                .fill(color(SURFACE))
                .border(
                    1.0,
                    if selected || linked {
                        color_alpha(COMPLETE, 0.4)
                    } else {
                        color(LINE)
                    },
                )
                .a11y_hidden()
                .children(
                    state
                        .agent_icons
                        .as_ref()
                        .map(|icons| icons.view(agent, 18.0)),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(6.0)
                        .center_y()
                        .child(
                            label(
                                name.clone(),
                                13.0,
                                570.0,
                                if selected { ACCENT } else { FOREGROUND },
                            )
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .help_when_truncated(if linked {
                                format!("{name} · {}", detail.join(" · "))
                            } else {
                                name
                            }),
                        )
                        .child(status_chip(status, status_label(status))),
                )
                .children(badge.map(|(text, incoming)| {
                    let (tone, fill, border) = if incoming {
                        (
                            COMPLETE,
                            color_alpha(COMPLETE, 0.14),
                            color_alpha(COMPLETE, 0.45),
                        )
                    } else {
                        (MUTED, color_alpha(RAISED, 0.85), color_alpha(LINE, 0.65))
                    };
                    row()
                        .key(format!("handover-badge-{id}"))
                        .label(text.clone())
                        .self_start()
                        .h(18.0)
                        .px(5.0)
                        .center()
                        .radius(5.0)
                        .fill(fill)
                        .border(1.0, border)
                        .help(detail.join(" · "))
                        .child(label(text, 10.5, 550.0, tone))
                })),
        )
        .on_secondary_press(move |state: &mut State, press, tx| {
            tx.popup_menu(
                agent_menu(state.can_handover_session(id)),
                press,
                move |state: &mut State, picked, _| match picked {
                    Some("handover-agent") => state.open_handover_dialog(id),
                    Some("close-agent") => state.ask_close(id),
                    _ => {}
                },
            );
        })
        .on_press_tx(move |state: &mut State, tx| state.select_session(id, tx))
}

fn status_label(status: Status) -> &'static str {
    match status {
        Status::Ready => "就绪",
        Status::Working => "执行中",
        Status::Done => "已完成",
        Status::Blocked => "待人工确认",
    }
}

fn status_chip(status: Status, title: impl Into<String>) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(agent_indicator(status))
        .child(label(
            title,
            11.5,
            400.0,
            if status == Status::Blocked {
                CONFIRM
            } else {
                MUTED
            },
        ))
}

fn agent_indicator(status: Status) -> El {
    let dot = |tone| {
        el().size(7.0, 7.0)
            .radius(3.5)
            .fill(color(tone))
            .a11y_hidden()
    };
    match status {
        Status::Ready => el()
            .size(7.0, 7.0)
            .radius(3.5)
            .border(1.0, color(MUTED))
            .a11y_hidden(),
        Status::Done => dot(COMPLETE).key("task-done"),
        Status::Blocked => canvas(Shape::new().fill(
            [[4.5, 0.0], [9.0, 4.5], [4.5, 9.0], [0.0, 4.5]],
            color(CONFIRM),
        ))
        .key("task-blocked")
        .size(9.0, 9.0)
        .a11y_hidden(),
        Status::Working => el()
            .key("task-working")
            .size(12.0, 12.0)
            .radius(6.0)
            .border(1.0, color(LINE))
            .a11y_hidden()
            .child(
                icon(&SPINNER_ARC, 12.0)
                    .key("spinner-arc")
                    .absolute(0.0, 0.0)
                    .color(color(ACCENT))
                    .looping(LoopSpec::rotation(0.85)),
            ),
    }
}

fn attention(state: &State, pending: usize, session: &Session) -> El {
    let id = session.id;
    let project = state.catalog.projects[session.project].name();
    let title = if pending > 1 {
        format!("下一项待确认（{pending}）")
    } else {
        "1 待人工确认".into()
    };
    let target = format!("{project} / {} · {id}", session_name(session));
    row()
        .key("pending-session")
        .role("button")
        .label(format!("{title}，定位到 {target}"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(40.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(12.0)
        .continuous_corners()
        .fill(color(CONFIRM_FILL))
        .hover(color(0x322824))
        .border(1.0, color_alpha(CONFIRM_LINE, 0.65))
        .child(agent_indicator(Status::Blocked))
        .child(label(title, 12.5, 550.0, CONFIRM))
        .child(el().grow(1.0).min_w(0.0))
        .child(
            label(target.clone(), 11.5, 400.0, CONFIRM)
                .min_w(0.0)
                .shrink()
                .truncate()
                .help_when_truncated(target),
        )
        .on_press_tx(move |state: &mut State, tx| state.select_session(id, tx))
}

fn statusbar(state: &State, counts: [usize; 3]) -> El {
    let context = if state.section == Section::Terminal
        && let Some(session) = state.selected_session()
    {
        let status = if session.process.is_some() {
            status_label(session.agent.map_or(Status::Ready, |(_, status)| status))
        } else {
            "进程已退出"
        };
        format!("{} · {} · {status}", session_name(session), session.id)
    } else if state.project.is_some() {
        match state.section {
            Section::Terminal => "终端".into(),
            Section::History => "对话记录".into(),
        }
    } else {
        String::new()
    };
    row()
        .key("statusbar")
        .w_full()
        .h(30.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .fill(color(SURFACE))
        .border_sides([1.0, 0.0, 0.0, 0.0], color_alpha(LINE, 0.32))
        .children(
            [Status::Blocked, Status::Working, Status::Done]
                .into_iter()
                .zip(counts)
                .map(|(status, count)| {
                    if count == 0 {
                        label(format!("0 {}", status_label(status)), 11.5, 400.0, MUTED)
                    } else {
                        let (bg, rim) = match status {
                            Status::Blocked => {
                                (color_alpha(CONFIRM, 0.14), color_alpha(CONFIRM_LINE, 0.45))
                            }
                            Status::Working => {
                                (color_alpha(ACCENT, 0.14), color_alpha(ACCENT_LINE, 0.42))
                            }
                            Status::Done => {
                                (color_alpha(COMPLETE, 0.13), color_alpha(COMPLETE, 0.35))
                            }
                            Status::Ready => (color_alpha(RAISED, 0.65), color_alpha(LINE, 0.40)),
                        };
                        row()
                            .h(20.0)
                            .px(8.0)
                            .center_y()
                            .radius(10.0)
                            .continuous_corners()
                            .fill(bg)
                            .border(1.0, rim)
                            .child(status_chip(
                                status,
                                format!("{count} {}", status_label(status)),
                            ))
                    }
                }),
        )
        .child(el().grow(1.0).min_w(0.0))
        .child(
            label(context, 11.5, 400.0, MUTED)
                .min_w(0.0)
                .shrink()
                .truncate(),
        )
}

fn section_switch(section: Section) -> El {
    const TERMINAL_TAB_W: f32 = 64.0;
    const HISTORY_TAB_W: f32 = 78.0;
    const SEGMENT_GAP: f32 = 3.0;
    const SEGMENT_PAD: f32 = 3.0;
    const SEGMENT_H: f32 = 24.0;
    let (pill_x, pill_w) = match section {
        Section::Terminal => (SEGMENT_PAD, TERMINAL_TAB_W),
        Section::History => (SEGMENT_PAD + TERMINAL_TAB_W + SEGMENT_GAP, HISTORY_TAB_W),
    };
    row()
        .key("section-switch")
        .padding(SEGMENT_PAD)
        .gap(SEGMENT_GAP)
        .radius(9.0)
        .continuous_corners()
        .fill(color_alpha(INK, 0.55))
        .border_gradient(1.0, color_alpha(LINE, 0.56), color_alpha(LINE, 0.28))
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 4.0,
            spread: 0.0,
            color: color_alpha(0x000000, 0.28),
            inset: true,
        })
        .child(
            el().key("section-glass-pill")
                .a11y_hidden()
                .paint_order(-1)
                .absolute(pill_x, SEGMENT_PAD)
                .size(pill_w, SEGMENT_H)
                .radius(6.5)
                .continuous_corners()
                .backdrop_blur(10.0)
                .fill(color_alpha(ACCENT, 0.24))
                .gradient(color_alpha(0xeefcff, 0.24), color_alpha(ACCENT, 0.05))
                .border_gradient(
                    1.0,
                    color_alpha(0xe2fafa, 0.60),
                    color_alpha(ACCENT_LINE, 0.30),
                )
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 1.0,
                    blur: 6.0,
                    spread: 0.0,
                    color: color_alpha(0xf0fbff, 0.26),
                    inset: true,
                })
                .shadow(2.0, 10.0, color_alpha(INK, 0.34))
                .motion(LIQUID_LEAD)
                .lead(LIQUID_LEAD, LIQUID_TRAIL)
                .motion_intent(MotionIntent::OVERSHOOT),
        )
        .child(mode_button(
            "terminal-page",
            "终端",
            TERMINAL_TAB_W,
            SEGMENT_H,
            Section::Terminal,
            section,
        ))
        .child(mode_button(
            "history-page",
            "对话记录",
            HISTORY_TAB_W,
            SEGMENT_H,
            Section::History,
            section,
        ))
}

fn mode_button(
    key: &str,
    title: &str,
    width: f32,
    height: f32,
    target: Section,
    current: Section,
) -> El {
    let selected = target == current;
    row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(width)
        .h(height)
        .center()
        .radius(6.5)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(if selected {
            color_alpha(0xeaf9ff, 0.04)
        } else {
            color_alpha(HOVER, 0.55)
        })
        .child(label(
            title,
            12.5,
            if selected { 600.0 } else { 450.0 },
            if selected { 0xf2fcff } else { MUTED },
        ))
        .on_press_tx(move |state: &mut State, tx| state.set_section(target, tx))
}

fn workspace(state: &State) -> El {
    let compact = state.window_width < 1080.0;
    let mut body = col()
        .key("workspace")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .px(if compact { 10.0 } else { 12.0 })
        .py(if compact { 8.0 } else { 10.0 })
        .gap(10.0);
    if let Some(CloseTarget::Project(index)) = state.closing {
        body = body.child(project_close_confirmation(state, index));
    }
    body = body.children(
        state
            .handover_fallback
            .as_ref()
            .map(handover_fallback_banner),
    );
    if let Some(project) = state.project {
        body = body.children(
            state
                .handovers
                .iter()
                .filter(|job| {
                    state.sessions.iter().any(|session| {
                        session.id == job.source_session_id && session.project == project
                    })
                })
                .map(|job| {
                    let (message, blocked) = state.handover_banner(job);
                    let id = job.id;
                    handover_banner(
                        &format!("handover-progress-{id}"),
                        &message,
                        blocked,
                        [button(
                            format!("handover-cancel-{id}"),
                            "取消",
                            false,
                            move |state, _| state.cancel_handover(id),
                        )],
                    )
                }),
        );
        body = body.child(match state.section {
            Section::Terminal => terminals(state, project),
            Section::History => history(state),
        });
    } else {
        body = body.child(empty_panel("打开项目终端", ""));
    }
    if let Some(notice) = &state.notice
        && state
            .handover_fallback
            .as_ref()
            .is_none_or(|fallback| &fallback.reason != notice)
    {
        body = body.child(
            label(notice, 12.0, 520.0, DANGER)
                .w_full()
                .wrap_anywhere()
                .selectable(true),
        );
    }
    body
}

fn project_close_confirmation(state: &State, index: usize) -> El {
    let prompt = format!(
        "关闭「{}」并结束该项目的所有终端？",
        state.catalog.projects[index].name()
    );
    row()
        .w_full()
        .center_y()
        .padding(12.0)
        .gap(12.0)
        .radius(12.0)
        .continuous_corners()
        .fill(color(0x24191c))
        .border(1.0, color_alpha(0x7c3e4c, 0.65))
        .child(
            label(prompt, 12.5, 550.0, DANGER)
                .min_w(0.0)
                .shrink()
                .wrap(),
        )
        .child(
            button("end-confirm", "关闭项目", false, State::confirm_close)
                .disabled(state.catalog_busy),
        )
        .child(button("end-cancel", "取消", false, |state, _| {
            state.closing = None
        }))
}

fn terminal_close_confirmation(session: &Session) -> El {
    let title = format!("关闭 {} · {}？", session_name(session), session.id);
    destructive_confirmation(
        "terminal-close",
        title,
        "会话中仍在运行的进程将结束。",
        "关闭终端",
        |state, tx| {
            state.closing = None;
            tx.instant();
        },
        State::confirm_close,
    )
}

fn destructive_confirmation(
    key: &str,
    title: String,
    detail: impl Into<String>,
    action: &str,
    dismiss: fn(&mut State, &mut Tx),
    confirm: fn(&mut State, &mut Tx),
) -> El {
    col()
        .key(format!("{key}-overlay"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(color_alpha(INK, 0.64))
        .child(
            col()
                .key(format!("{key}-dialog"))
                .role("alertdialog")
                .label(title.clone())
                .modal_tx(false, dismiss)
                .w(400.0)
                .padding(24.0)
                .gap(16.0)
                .radius(20.0)
                .continuous_corners()
                .backdrop_blur(14.0)
                .fill(color_alpha(SURFACE, 0.86))
                .border_gradient(1.0, color_alpha(0xf5f5f7, 0.22), color_alpha(LINE, 0.35))
                .shadow(12.0, 32.0, color_alpha(0x000000, 0.50))
                .child(label(title, 18.0, 660.0, FOREGROUND).wrap())
                .child(label(detail, 14.0, 400.0, MUTED).wrap_anywhere())
                .child(
                    row()
                        .w_full()
                        .justify_end()
                        .gap(8.0)
                        .child(button(format!("{key}-cancel"), "取消", false, dismiss).autofocus())
                        .child(
                            button(format!("{key}-confirm"), action, false, confirm)
                                .fill(color(CLOSE_FILL))
                                .hover(color(CLOSE_HOVER))
                                .border(1.0, color_alpha(DANGER, 0.35)),
                        ),
                ),
        )
}

fn handover_overlay(
    key: &str,
    title: &str,
    width: f32,
    dismiss: fn(&mut State, &mut Tx),
    contents: El,
) -> El {
    col()
        .key(format!("{key}-overlay"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(color_alpha(INK, 0.64))
        .child(
            contents
                .key(format!("{key}-dialog"))
                .role("dialog")
                .label(title)
                .modal_tx(false, dismiss)
                .w(width)
                .padding(22.0)
                .gap(14.0)
                .radius(16.0)
                .continuous_corners()
                .fill(color(SURFACE))
                .border(1.0, color_alpha(COMPLETE, 0.34))
                .shadow(12.0, 32.0, color_alpha(0, 0.5)),
        )
}

fn handover_dialog(state: &State, dialog: &HandoverDialog) -> El {
    let source = format!(
        "来源「{} · {}」",
        dialog.source_agent.label(),
        dialog.source_session_id
    );
    let content = col()
        .child(col().gap(5.0)
            .child(label("交接至新会话", 17.0, 650.0, FOREGROUND))
            .child(label(source.clone(), 12.5, 400.0, MUTED).truncate().help_when_truncated(source)))
        .child(col().w_full().padding(12.0).radius(10.0)
            .fill(color_alpha(COMPLETE, 0.06)).border(1.0, color_alpha(COMPLETE, 0.24))
            .child(label(
                "自动向当前会话提炼「目标 / 已验证决策 / 精确路径」并叠加客观 Git 变更生成交接文档，完成后自动打开新会话并仅投递 1 行读取引导（终端不刷屏，顶部可随时打开交接文档）。",
                12.5, 400.0, MUTED,
            ).wrap()))
        .child(col().gap(8.0)
            .child(label("目标 Agent（默认沿用当前，也可跨 Agent 接棒）", 12.5, 400.0, MUTED).wrap())
            .child(row().w_full().gap(3.0).children(Agent::ALL.map(|agent| {
                handover_target_button(state, agent, dialog.target_agent == agent)
            }))))
        .child(col().gap(8.0)
            .child(label("下一阶段目标（选填）", 12.5, 400.0, MUTED))
            .child(row().w_full().h(36.0).px(10.0).center_y()
                .radius(8.0).fill(color(RAISED)).border(1.0, color(LINE))
                .child(text_input(&dialog.next_goal, TextStyle::new(12.5, 400.0))
                    .key("handover-next-goal").label("下一阶段目标").grow(1.0).min_w(0.0)
                    .py(4.0).color(color(FOREGROUND))
                    .placeholder("例如：进入编码阶段，或补齐跨平台回归测试", color(MUTED))
                    .on_edit(|state: &mut State| &mut state.handover_dialog.as_mut().expect("handover dialog is open").next_goal))))
        .child(row().w_full().justify_end().gap(8.0)
            .child(button("handover-dialog-cancel", "取消", false, dismiss_handover_dialog))
            .child(button("handover-confirm", "交接至新会话", true, State::confirm_handover)
                .fill(color_alpha(COMPLETE, 0.20)).hover(color_alpha(COMPLETE, 0.28))
                .border(1.0, color_alpha(COMPLETE, 0.65))));
    handover_overlay(
        "handover",
        "交接至新会话",
        (state.window_width - 32.0).clamp(0.0, 520.0),
        dismiss_handover_dialog,
        content,
    )
}

fn handover_target_button(state: &State, agent: Agent, selected: bool) -> El {
    let (fill, border) = if selected {
        (color_alpha(COMPLETE, 0.16), color_alpha(COMPLETE, 0.65))
    } else {
        (color(RAISED), color(LINE))
    };
    let width = match agent {
        Agent::Antigravity => 100.0,
        Agent::Codex => 73.0,
        Agent::Claude => 112.0,
        Agent::OpenCode => 90.0,
        Agent::Kimi => 88.0,
    };
    row()
        .key(format!("handover-target-{}", agent.history_key()))
        .role("radio")
        .label(agent.label())
        .focusable(true)
        .focus_selected(selected)
        .size(width, 32.0)
        .px(3.0)
        .gap(3.0)
        .center()
        .radius(7.0)
        .cursor(Cursor::Pointer)
        .fill(fill)
        .border(1.0, border)
        .hover(color(HOVER))
        .child(
            el().size(16.0, 16.0).children(
                state
                    .agent_icons
                    .as_ref()
                    .map(|icons| icons.view(agent, 16.0)),
            ),
        )
        .child(
            label(agent.label(), 12.0, 450.0, FOREGROUND)
                .min_w(0.0)
                .truncate()
                .help_when_truncated(agent.label()),
        )
        .on_press_tx(move |state: &mut State, tx| {
            state.set_handover_target(agent);
            tx.instant();
        })
}

fn dismiss_handover_dialog(state: &mut State, tx: &mut Tx) {
    state.handover_dialog = None;
    tx.instant();
}

fn handover_doc_viewer(state: &State, doc: &HandoverDocViewer) -> El {
    let close = |state: &mut State, tx: &mut Tx| {
        state.handover_doc_viewer = None;
        tx.instant();
    };
    let content = col()
        .h(440.0)
        .child(label(doc.title.clone(), 17.0, 650.0, FOREGROUND))
        .children(
            (!doc.path.as_os_str().is_empty()).then(|| path_label(doc.path.display().to_string())),
        )
        .child(
            col()
                .key("handover-document-text")
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    label(doc.content.clone(), 13.0, 400.0, FOREGROUND)
                        .w_full()
                        .wrap_anywhere()
                        .selectable(true),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(button(
                    "handover-copy-document",
                    "复制全文",
                    false,
                    |state, tx| {
                        if let Some(doc) = &state.handover_doc_viewer {
                            tx.copy(&doc.content);
                        }
                    },
                ))
                .child(button("handover-close-document", "关闭", false, close)),
        );
    handover_overlay(
        "handover-document",
        &doc.title,
        (state.window_width - 32.0).clamp(0.0, 680.0),
        close,
        content,
    )
}

fn handover_banner(
    key: &str,
    message: &str,
    blocked: bool,
    actions: impl IntoIterator<Item = El>,
) -> El {
    let tone = if blocked { CONFIRM } else { ACCENT };
    row()
        .key(key)
        .w_full()
        .px(10.0)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(color_alpha(tone, 0.08))
        .border(1.0, color_alpha(tone, 0.26))
        .child(agent_indicator(if blocked {
            Status::Blocked
        } else {
            Status::Working
        }))
        .child(
            label(
                message,
                12.5,
                520.0,
                if blocked { CONFIRM } else { FOREGROUND },
            )
            .grow(1.0)
            .min_w(0.0)
            .truncate()
            .help_when_truncated(message),
        )
        .children(actions.into_iter().map(|action| action.h(28.0).px(9.0)))
}

fn handover_fallback_banner(fallback: &HandoverFallback) -> El {
    handover_banner(
        "handover-fallback",
        &format!("会话 {} · {}", fallback.source_session_id, fallback.reason),
        true,
        [
            button("handover-recover", "查看摘要", false, |state, _| {
                state.open_handover_fallback()
            })
            .help(format!("{} 的交接摘要", fallback.project_root.display())),
            button("handover-dismiss-fallback", "关闭", false, |state, _| {
                if let Some(fallback) = state.handover_fallback.take()
                    && state.notice.as_ref() == Some(&fallback.reason)
                {
                    state.notice = None;
                }
            }),
        ],
    )
}

fn empty_panel(title: &str, subtitle: &str) -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(12.0)
        .padding(32.0)
        .child(
            el().size(44.0, 44.0)
                .radius(12.0)
                .continuous_corners()
                .fill(color(RAISED))
                .center()
                .child(terminal_mark(ACCENT)),
        )
        .child(label(title, 18.0, 620.0, FOREGROUND))
        .children((!subtitle.is_empty()).then(|| label(subtitle, 14.0, 400.0, MUTED).wrap()))
}

fn terminals(state: &State, project: usize) -> El {
    let body = col().key("terminals").grow(1.0).w_full().min_h(0.0);
    let Some(selected) = state.selected_session() else {
        return body.child(empty_panel("暂无运行中的终端", ""));
    };
    let project_sessions = state
        .sessions
        .iter()
        .filter(|session| session.project == project);
    let multiple = project_sessions.clone().nth(1).is_some();
    let tabs = project_sessions.map(|session| terminal_tab(state, session, selected.id, multiple));
    let id = selected.id;
    let exited = selected.process.is_none();
    let external = state.selected_session_external_target();
    body.radius(12.0)
        .continuous_corners()
        .clip_rounded(12.0)
        .fill(color(SURFACE))
        .border(1.0, color_alpha(LINE, 0.42))
        .child(
            row()
                .w_full()
                .h(40.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .fill(color(RAISED))
                .border_sides([0.0, 0.0, 1.0, 0.0], color_alpha(LINE, 0.28))
                .child(
                    row()
                        .key("terminal-tabs")
                        .grow(1.0)
                        .min_w(0.0)
                        .scroll_x()
                        .child(row().gap(6.0).center_y().children(tabs)),
                )
                .children(exited.then(|| {
                    label("进程已退出", 11.5, 450.0, MUTED)
                        .px(6.0)
                        .py(2.0)
                        .radius(6.0)
                        .fill(color_alpha(SURFACE, 0.72))
                }))
                .children(selected.handover_doc.as_ref().map(|_| {
                    button(
                        "handover-open-document",
                        "交接文档",
                        false,
                        move |state, _| state.open_handover_doc(id),
                    )
                    .h(28.0)
                    .px(10.0)
                }))
                .child(terminal_copy_button(selected)),
        )
        .children(external.map(|target| external_project_banner(state, target)))
        .child(terminal_view(
            &selected.display,
            id,
            move |state: &mut State, bytes| state.input(id, bytes),
            move |state: &mut State, cols, rows| state.resize(id, cols, rows),
            move |state: &mut State, lines| state.scroll(id, lines),
            move |state: &mut State| state.terminal_display_mut(id),
        ))
}

fn external_project_banner(state: &State, target: ExternalProjectTarget) -> El {
    let session_id = target.session_id;
    let target_name = target.name();
    let target_path = target.root.display().to_string();
    let (summary, action_label, action_help) = if target.existing_project.is_some() {
        (
            format!("已进入项目「{target_name}」"),
            "迁入该项目",
            format!("将当前终端迁入「{target_name}」"),
        )
    } else {
        (
            format!("已离开本项目 · 位于「{target_name}」"),
            "添加并切到",
            format!("将「{target_name}」添加为项目并切入"),
        )
    };
    let compact = state.window_width < 1080.0;
    row()
        .key("external-project-banner")
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .fill(color_alpha(ACCENT, 0.12))
        .border_sides([0.0, 0.0, 1.0, 0.0], color_alpha(ACCENT, 0.24))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .child(
                    el().size(7.0, 7.0)
                        .radius(3.5)
                        .fill(color(ACCENT))
                        .a11y_hidden(),
                )
                .child(
                    label(summary.clone(), 12.5, 520.0, FOREGROUND)
                        .min_w(0.0)
                        .max_w(if compact { 260.0 } else { 360.0 })
                        .truncate()
                        .help_when_truncated(summary),
                )
                .children((!compact).then(|| path_label(target_path).grow(1.0))),
        )
        .child(
            button(
                "switch-external-project",
                action_label,
                false,
                move |s, tx| s.switch_session_to_external_project(session_id, tx),
            )
            .h(28.0)
            .px(10.0)
            .help(action_help)
            .fill(color(COPY_FILL))
            .hover(color(COPY_HOVER))
            .border(1.0, color_alpha(ACCENT, 0.36))
            .disabled(state.catalog_busy),
        )
}

fn session_name(session: &Session) -> &'static str {
    session
        .agent
        .map_or("PowerShell", |(agent, _)| agent.label())
}

fn terminal_tab(state: &State, session: &Session, selected: u64, multiple: bool) -> El {
    let id = session.id;
    let active = id == selected;
    let title = session_name(session);
    let tab = row()
        .h(28.0)
        .gap(4.0)
        .pr(4.0)
        .center_y()
        .hover_group()
        .radius(7.0)
        .continuous_corners();
    let tab = if active {
        tab.fill(color_alpha(ACCENT, 0.16))
            .hover(color_alpha(ACCENT, 0.22))
            .border(1.0, color_alpha(ACCENT, 0.36))
    } else {
        tab.fill(Color::TRANSPARENT).hover(color_alpha(HOVER, 0.72))
    };
    let symbol = session
        .agent
        .and_then(|(agent, _)| {
            state
                .agent_icons
                .as_ref()
                .map(|icons| icons.view(agent, 20.0))
        })
        .unwrap_or_else(|| terminal_mark(ACCENT));
    let close_btn = el()
        .key(format!("close-terminal-{id}"))
        .role("button")
        .label(format!("关闭 {title} {id}"))
        .help("关闭会话")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(22.0, 22.0)
        .center()
        .radius(6.0)
        .continuous_corners()
        .hover(color(CLOSE_HOVER))
        .child(
            canvas(
                Shape::new()
                    .stroke([[3.0, 3.0], [9.0, 9.0]], 1.3, color(FOREGROUND))
                    .stroke([[9.0, 3.0], [3.0, 9.0]], 1.3, color(FOREGROUND)),
            )
            .size(12.0, 12.0)
            .a11y_hidden(),
        )
        .on_press_tx(move |state: &mut State, tx| {
            state.ask_close(id);
            tx.instant();
        });
    tab.child(
        row()
            .key(format!("terminal-tab-{id}"))
            .role("button")
            .label(format!("{title} {id}"))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .h_full()
            .pl(10.0)
            .gap(6.0)
            .center_y()
            .child(symbol)
            .child(label(
                if multiple {
                    format!("{title} · {id}")
                } else {
                    title.into()
                },
                12.5,
                if active { 600.0 } else { 400.0 },
                if active { FOREGROUND } else { MUTED },
            ))
            .children(session.process.as_ref().map(|_| {
                agent_indicator(session.agent.map_or(Status::Ready, |(_, status)| status))
            }))
            .on_press_tx(move |s: &mut State, tx| s.select_session(id, tx)),
    )
    .child(if active {
        close_btn
    } else {
        close_btn.group_opacity(0.0, 1.0)
    })
}

fn terminal_copy_button(session: &Session) -> El {
    let copy_label = if session.display.has_selection() {
        "复制选中文字"
    } else {
        "复制屏幕"
    };
    button("copy-terminal", copy_label, false, |s, tx| {
        if let Some(session) = s.selected_session() {
            tx.copy(
                session
                    .display
                    .selected_text()
                    .unwrap_or_else(|| session.display.text()),
            );
        }
    })
    .h(28.0)
    .px(10.0)
    .fill(color(COPY_FILL))
    .hover(color(COPY_HOVER))
    .border(1.0, color_alpha(ACCENT, 0.36))
}

fn history(state: &State) -> El {
    let recording = state.selected_recording_status();
    let count = if state.history_delete_busy {
        "正在删除对话记录…".to_owned()
    } else if state.history_fork_busy {
        "正在核验目标 Codex 账号…".to_owned()
    } else {
        let base = match &state.history {
            History::Ready(snapshot) if snapshot.limited => {
                format!("近期记录 · {} 个会话", snapshot.conversations.len())
            }
            History::Ready(snapshot) => format!("{} 个会话", snapshot.conversations.len()),
            _ => String::new(),
        };
        if matches!(recording, Some(RecordingStatus::Pending)) {
            if base.is_empty() {
                "正在配置项目对话采集…".to_owned()
            } else {
                format!("{base} · 正在配置项目对话采集…")
            }
        } else {
            base
        }
    };
    let recording_error = match recording {
        Some(RecordingStatus::Error(error)) => Some(error.as_str()),
        _ => None,
    };
    let empty_detail = match recording {
        Some(RecordingStatus::Pending) => "正在自动配置 Codex／Claude Code／Antigravity 采集 Hook…",
        Some(RecordingStatus::Ready) => {
            "已配置项目采集 Hook，重开 Agent 会话后即可自动记录；可点右上角「刷新」查看。"
        }
        Some(RecordingStatus::Error(_)) => {
            "请先处理上方采集配置提示，修复后点击右上角「刷新」重试。"
        }
        None => "",
    };
    col()
        .key("history")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(12.0)
        .continuous_corners()
        .clip_rounded(12.0)
        .fill(color(SURFACE))
        .border(1.0, color_alpha(LINE, 0.42))
        .child(
            row()
                .w_full()
                .h(40.0)
                .px(14.0)
                .gap(10.0)
                .center_y()
                .fill(color(RAISED))
                .border_sides([0.0, 0.0, 1.0, 0.0], color_alpha(LINE, 0.28))
                .child(
                    label(
                        if count.is_empty() {
                            "对话记录".to_owned()
                        } else {
                            count
                        },
                        12.5,
                        500.0,
                        MUTED,
                    )
                    .grow(1.0),
                )
                .child(
                    button("refresh-history", "刷新", false, |s, _| {
                        s.refresh_history()
                    })
                    .h(28.0)
                    .px(10.0),
                ),
        )
        .children(recording_error.map(|error| {
            row()
                .key("history-recording-error")
                .w_full()
                .px(20.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .fill(color_alpha(DANGER, 0.12))
                .child(
                    label(
                        format!("项目对话采集未就绪：{error}（修复后点击「刷新」重试）"),
                        12.0,
                        400.0,
                        DANGER,
                    )
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
                )
        }))
        .child(match &state.history {
            History::Empty => empty_panel("暂无对话记录", empty_detail),
            History::Loading => empty_panel("正在读取对话", ""),
            History::Error(error) => empty_panel("无法读取项目对话记录", error),
            History::Ready(snapshot) if snapshot.conversations.is_empty() => empty_panel(
                "近期范围内没有完整记录",
                "原始记录仍保存在项目的历史文件中。",
            ),
            History::Ready(snapshot) => history_body(state, snapshot),
        })
}

fn pager(
    key: &str,
    page: usize,
    pages: usize,
    set: impl Fn(&mut State, usize) + Copy + 'static,
) -> El {
    let mut bar = row().gap(8.0).center_y().key(key);
    if pages <= 1 {
        return bar;
    }
    if page > 0 {
        bar = bar.child(button(
            format!("{key}-previous"),
            "上一页",
            false,
            move |s, _| set(s, page - 1),
        ));
    }
    bar = bar.child(label(format!("{} / {pages}", page + 1), 11.5, 500.0, MUTED));
    if page + 1 < pages {
        bar = bar.child(button(
            format!("{key}-next"),
            "下一页",
            false,
            move |s, _| set(s, page + 1),
        ));
    }
    bar
}

fn history_body(state: &State, snapshot: &HistorySnapshot) -> El {
    let conversations = &snapshot.conversations;
    let offset = state.history_page * HISTORY_PAGE;
    let rows = conversations
        .iter()
        .enumerate()
        .skip(offset)
        .take(HISTORY_PAGE)
        .map(|(index, conversation)| conversation_row(state, index, conversation));
    let list = col()
        .w_frac(0.36)
        .min_w(146.0)
        .max_w(312.0)
        .h_full()
        .min_h(0.0)
        .gap(8.0)
        .padding(12.0)
        .fill(color(SIDEBAR))
        .child(
            col()
                .key("conversation-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(col().w_full().gap(4.0).children(rows)),
        )
        .child(pager(
            "conversations",
            state.history_page,
            conversations.len().div_ceil(HISTORY_PAGE),
            |s, page| {
                s.history_page = page;
                s.conversation = Some(page * HISTORY_PAGE);
                s.message_page = 0;
                s.message_detail = None;
            },
        ));
    row().w_full().grow(1.0).min_h(0.0).child(list).child(
        match state
            .conversation
            .and_then(|index| Some((index, conversations.get(index)?)))
        {
            Some((index, conversation)) => {
                if let Some((message_index, page)) = state.message_detail
                    && let Some(message) = conversation.messages.get(message_index)
                {
                    message_detail(index, message_index, message, page)
                } else {
                    conversation_detail(state, index, conversation, snapshot.limited)
                }
            }
            None => empty_panel("选择对话", ""),
        },
    )
}

fn conversation_row(state: &State, index: usize, conversation: &Conversation) -> El {
    let selected = state.conversation == Some(index);
    let title = conversation.title();
    let (name, agent) = history_agent(&conversation.agent);
    let project = state.project;
    let menu_key = format!("conversation-menu-{index}");
    let item = row()
        .key(format!("conversation-row-{index}"))
        .w_full()
        .h(60.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .hover_group()
        .radius(12.0)
        .continuous_corners();
    let item = if selected {
        item.fill(color_alpha(ACCENT, 0.16))
            .hover(color_alpha(ACCENT, 0.22))
            .border(1.0, color_alpha(ACCENT, 0.36))
    } else {
        item.fill(Color::TRANSPARENT)
            .hover(color_alpha(HOVER, 0.65))
    };
    let menu_btn = button(menu_key.clone(), "⋯", false, move |s, tx| {
        if s.project == project {
            conversation_menu(s, index, menu_key.clone().into(), tx);
        }
    })
    .px(8.0)
    .label("会话操作")
    .fill(Color::TRANSPARENT)
    .border(0.0, Color::TRANSPARENT);
    item.on_secondary_press(move |s: &mut State, press, tx| {
        if s.project == project {
            conversation_menu(s, index, press.into(), tx);
        }
    })
    .child(
        row()
            .key(format!("conversation-{index}"))
            .role("button")
            .label(title.clone())
            .focusable(true)
            .cursor(Cursor::Pointer)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .gap(8.0)
            .center_y()
            .children(agent.and_then(|agent| {
                state
                    .agent_icons
                    .as_ref()
                    .map(|icons| icons.view(agent, 18.0))
            }))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(4.0)
                    .child(
                        label(title.clone(), 14.0, 600.0, FOREGROUND)
                            .truncate()
                            .help_when_truncated(title),
                    )
                    .child(
                        label(
                            format!("{name} · {} 条消息", conversation.messages.len()),
                            12.0,
                            400.0,
                            MUTED,
                        )
                        .truncate(),
                    ),
            )
            .on_press(move |s: &mut State| {
                s.conversation = Some(index);
                s.message_page = 0;
                s.message_detail = None;
            }),
    )
    .child(if selected {
        menu_btn
    } else {
        menu_btn.group_opacity(0.0, 1.0)
    })
}

fn conversation_menu(state: &mut State, index: usize, anchor: PopupAnchor, tx: &mut Tx) {
    let History::Ready(snapshot) = &state.history else {
        return;
    };
    let Some(conversation) = snapshot.conversations.get(index) else {
        return;
    };
    let request =
        state.prepare_history_resume(index, &conversation.agent, &conversation.session_id);
    let deletion = state.prepare_history_deletion(index);
    let can_resume = request.is_some();
    let can_fork = can_resume && !state.history_fork_busy;
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("resume-conversation", "续接历史会话").enabled(can_resume));
    let mut accounts = Vec::new();
    if conversation.agent == "codex" {
        if can_fork {
            accounts = codex_accounts();
        }
        let mut options =
            PopupMenu::new().items(accounts.iter().enumerate().map(|(index, (label, _))| {
                PopupItem::new(format!("fork-account-{index}"), label.clone())
            }));
        if !accounts.is_empty() {
            options = options.separator();
        }
        options = options.item(PopupItem::new("fork-account-custom", "选择其他配置目录…"));
        menu = menu.submenu_enabled("使用其他账号继续", options, can_fork);
    }
    menu = menu
        .separator()
        .item(PopupItem::new("delete-conversation", "删除对话记录…").enabled(deletion.is_some()));
    if state.conversation != Some(index) {
        state.conversation = Some(index);
        state.message_page = 0;
        state.message_detail = None;
    }
    tx.popup_menu(menu, anchor, move |state: &mut State, picked, tx| {
        if picked == Some("delete-conversation") {
            if let Some(deletion) = deletion {
                state.ask_history_delete(deletion);
            }
            return;
        }
        let (Some(picked), Some(request)) = (picked, request) else {
            return;
        };
        if picked == "resume-conversation" {
            state.resume_history(request, tx);
        } else if picked == "fork-account-custom" {
            let options = FileDialogOptions {
                title: "选择 Codex 账号配置目录".into(),
                directory: std::env::var_os("USERPROFILE").map(Into::into),
                ..FileDialogOptions::default()
            };
            tx.open_folder(options, move |state: &mut State, result, _| match result {
                Ok(Some(path)) => state.fork_history(request, path),
                Ok(None) => {}
                Err(error) => state.notice = Some(format!("无法选择 Codex 配置目录：{error}")),
            });
        } else if let Some(profile) = picked
            .strip_prefix("fork-account-")
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| accounts.into_iter().nth(index).map(|(_, profile)| profile))
        {
            state.fork_history(request, profile);
        }
    });
}

fn conversation_detail(
    state: &State,
    index: usize,
    conversation: &Conversation,
    limited: bool,
) -> El {
    let title = conversation.title();
    let page = state.message_page;
    let (name, _) = history_agent(&conversation.agent);
    let agent = conversation.agent.clone();
    let session_id = conversation.session_id.clone();
    let can_resume = state
        .prepare_history_resume(index, &agent, &session_id)
        .is_some();
    let cwd_omitted = limited && conversation.cwd.is_none();
    let cwd = conversation.cwd.as_deref().or_else(|| {
        state
            .project
            .filter(|_| !limited)
            .map(|index| state.catalog.projects[index].path.as_path())
    });
    let messages = conversation
        .messages
        .iter()
        .enumerate()
        .skip(page * MESSAGE_PAGE)
        .take(MESSAGE_PAGE)
        .map(|(message_index, message)| {
            let is_user = message.role == "user";
            let preview = message_text_page(&message.text, 0, MESSAGE_PREVIEW_BYTES);
            let role = match message.role.as_str() {
                "user" => "你",
                "assistant" => name,
                role => role,
            };
            col()
                .key(format!("message-{}", message.seq))
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(8.0)
                .radius(12.0)
                .continuous_corners()
                .fill(if is_user {
                    color_alpha(ACCENT, 0.10)
                } else {
                    color_alpha(RAISED, 0.52)
                })
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .child(label(
                            role,
                            12.0,
                            640.0,
                            if is_user { ACCENT } else { MUTED },
                        ))
                        .children((preview.len() < message.text.len()).then(|| {
                            button(
                                format!("message-open-{}", message.seq),
                                "查看全文",
                                false,
                                move |s, _| s.message_detail = Some((message_index, 0)),
                            )
                        })),
                )
                .child(
                    label(preview, 14.0, 400.0, FOREGROUND)
                        .w_full()
                        .wrap_anywhere()
                        .selectable(true),
                )
        });
    col()
        .key(format!("details-{}", conversation.session_id))
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .padding(16.0)
        .gap(7.0)
        .fill(color(SURFACE))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(label(name, 11.5, 400.0, MUTED))
                        .child(
                            label(title.clone(), 20.0, 660.0, FOREGROUND)
                                .truncate()
                                .help_when_truncated(title),
                        ),
                )
                .children(can_resume.then(|| {
                    button(
                        "resume-history",
                        "续接历史会话",
                        true,
                        move |s, tx| {
                            if let Some(request) =
                                s.prepare_history_resume(index, &agent, &session_id)
                            {
                                s.resume_history(request, tx);
                            }
                        },
                    )
                })),
        )
        .children(cwd.map(|cwd| path_label(cwd.display().to_string())))
        .children(cwd_omitted.then(|| label("近期记录缺少续接所需的工作目录", 12.0, 400.0, MUTED)))
        .child(path_label(format!("会话 {}", conversation.session_id)))
        .child(divider())
        .child(
            col()
                .key(format!("messages-{page}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(col().w_full().gap(8.0).children(messages)),
        )
        .child(pager(
            "message-pages",
            page,
            conversation.messages.len().div_ceil(MESSAGE_PAGE),
            |s, page| s.message_page = page,
        ))
}

fn message_text_page(text: &str, page: usize, limit: usize) -> &str {
    let start = text.floor_char_boundary(page * limit);
    let end = text.floor_char_boundary((page + 1) * limit);
    &text[start..end]
}

fn message_detail(index: usize, message_index: usize, message: &Message, page: usize) -> El {
    let seq = message.seq;
    let pages = message.text.len().div_ceil(MESSAGE_DETAIL_BYTES);
    col()
        .key(format!("message-detail-{seq}"))
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .padding(16.0)
        .gap(8.0)
        .fill(color(SURFACE))
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(button(
                    "message-detail-back",
                    "返回对话",
                    false,
                    |s, _| {
                        s.message_detail = None;
                    },
                ))
                .child(button(
                    "message-detail-copy",
                    "复制全文",
                    false,
                    move |s, tx| {
                        if s.conversation == Some(index)
                            && let History::Ready(snapshot) = &s.history
                            && let Some(message) = snapshot
                                .conversations
                                .get(index)
                                .and_then(|conversation| conversation.messages.get(message_index))
                                .filter(|message| message.seq == seq)
                        {
                            tx.copy(message.text.as_str());
                        }
                    },
                )),
        )
        .child(
            col()
                .key(format!("message-detail-page-{page}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    label(
                        message_text_page(&message.text, page, MESSAGE_DETAIL_BYTES),
                        14.0,
                        400.0,
                        FOREGROUND,
                    )
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
                ),
        )
        .child(pager(
            "message-detail-pages",
            page,
            pages,
            move |s, page| {
                s.message_detail = Some((message_index, page));
            },
        ))
}

fn history_agent(id: &str) -> (&str, Option<Agent>) {
    let agent = match id {
        "codex" => Agent::Codex,
        "claude" => Agent::Claude,
        "agy" => Agent::Antigravity,
        "opencode" => Agent::OpenCode,
        "kimi" => Agent::Kimi,
        _ => return (id, None),
    };
    (agent.label(), Some(agent))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_agent(id: u64, agent: Agent, status: Status) -> ProjectAgent {
        ProjectAgent {
            id,
            agent,
            status,
            from: None,
            generation: None,
        }
    }

    #[test]
    fn handover_order_keeps_related_sessions_above_their_source() {
        let mut agents = (1..=7)
            .map(|id| project_agent(id, Agent::Codex, Status::Ready))
            .collect::<Vec<_>>();
        agents[2].from = Some(1);
        agents[4].from = Some(3);
        agents[5].from = Some(1);
        agents[6].from = Some(99);
        let ids = |agents: &[ProjectAgent]| {
            order_project_agents(agents)
                .iter()
                .map(|node| node.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&agents[..5]), [5, 3, 1, 2, 4]);
        assert_eq!(ids(&agents), [6, 5, 3, 1, 2, 4, 7]);
    }

    #[cfg(windows)]
    #[test]
    fn handover_menu_and_dialog_follow_the_clicked_agent() {
        let mut state = State::open();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let id = state.add_session_for_test(0, cwd, None);
        state.set_handover_agent_for_test(id, Agent::Codex, Status::Ready);

        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        let menu = |rt: &mut rune::Runtime<State>| {
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            let ([x, y, w, h], _) = rt.presented(&format!("agent-node-{id}")).unwrap();
            rt.secondary_down(x + w * 0.5, y + h * 0.5);
            rt.secondary_up(x + w * 0.5, y + h * 0.5);
            rt.frame(1.0 / 60.0);
            let item = rt.popup_menu().unwrap().find("handover-agent").unwrap();
            assert_eq!(item.title(), "交接至新会话");
            item.is_enabled()
        };
        for status in [Status::Working, Status::Blocked] {
            runtime.update(|state, _| state.sessions[0].agent = Some((Agent::Codex, status)));
            assert!(!menu(&mut runtime));
            runtime.resolve_popup(None).unwrap();
            runtime.frame(1.0 / 60.0);
        }
        runtime.update(|state, _| state.sessions[0].agent = Some((Agent::Codex, Status::Ready)));
        assert!(menu(&mut runtime));
        runtime.resolve_popup(Some("handover-agent")).unwrap();
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        let dialog = runtime.state.handover_dialog.as_ref().unwrap();
        assert_eq!(dialog.source_session_id, id);
        assert_eq!(dialog.target_agent, Agent::Codex);
        let ([dx, _, dw, _], _) = runtime.presented("handover-dialog").unwrap();
        for agent in Agent::ALL {
            let ([x, _, w, _], _) = runtime
                .presented(&format!("handover-target-{}", agent.history_key()))
                .unwrap();
            assert!(
                x >= dx && x + w <= dx + dw,
                "{} at {x}..{} versus dialog {dx}..{}",
                agent.label(),
                x + w,
                dx + dw
            );
        }
        let click = |rt: &mut rune::Runtime<State>, key| {
            let ([x, y, w, h], _) = rt.presented(key).unwrap();
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
            rt.frame(1.0 / 60.0);
        };
        click(&mut runtime, "handover-target-claude");
        assert_eq!(
            runtime.state.handover_dialog.as_ref().unwrap().target_agent,
            Agent::Claude
        );
        click(&mut runtime, "handover-next-goal");
        runtime.key(rune::KeyEvent {
            key: rune::Key::Text("回归测试".into()),
            mods: Default::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert_eq!(
            runtime
                .state
                .handover_dialog
                .as_ref()
                .unwrap()
                .next_goal
                .text,
            "回归测试"
        );
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.handover_dialog.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn handover_link_aligns_icon_centers_and_disappears_without_both_sessions() {
        let mut state = State::open();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let source = state.add_session_for_test(0, cwd.clone(), None);
        let target = state.add_session_for_test(0, cwd, None);
        state.set_handover_agent_for_test(source, Agent::Codex, Status::Done);
        state.set_handover_agent_for_test(target, Agent::Claude, Status::Ready);
        state.sessions[1].handover_from = Some(source);
        state.sessions[1].handover_generation = Some(2);
        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        for id in [source, target] {
            assert!(runtime.presented(&format!("handover-badge-{id}")).is_some());
        }
        let ([sx, sy, sw, sh], _) = runtime
            .presented(&format!("agent-icon-box-{source}"))
            .unwrap();
        let ([tx, ty, _, _], _) = runtime
            .presented(&format!("agent-icon-box-{target}"))
            .unwrap();
        let ([lx, ly, _, _], _) = runtime.presented("project-handover-links-0").unwrap();
        assert!((sx - tx).abs() < 0.5);
        assert!((lx + AGENT_ICON_CENTER_X - (sx + sw * 0.5)).abs() < 0.5);
        assert!((sy + sh * 0.5 - ly - agent_mid_y(1)).abs() < 0.5);
        assert!((sy - ty - AGENT_ROW_HEIGHT - AGENT_ROW_GAP).abs() < 0.5);
        runtime.update(|state, tx| {
            state.sessions[1].process = None;
            tx.instant();
        });
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("project-handover-links-0").is_none());
        assert!(
            runtime
                .presented(&format!("handover-badge-{source}"))
                .is_none()
        );
    }

    #[test]
    fn long_history_message_opens_pages_and_copies_the_original_text() {
        let content = "界🦀\r\n".repeat(2_000);
        let joined = (0..content.len().div_ceil(MESSAGE_DETAIL_BYTES))
            .map(|page| message_text_page(&content, page, MESSAGE_DETAIL_BYTES))
            .collect::<String>();
        assert_eq!(joined, content);

        let cwd = std::env::temp_dir();
        let mut state = State::open();
        state.catalog.projects = vec![Project {
            path: cwd,
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::History;
        state.conversation = Some(0);
        state.history = History::Ready(HistorySnapshot {
            conversations: vec![Conversation {
                agent: "codex".into(),
                session_id: "fixture".into(),
                cwd: None,
                messages: vec![Message {
                    role: "assistant".into(),
                    text: content.clone(),
                    seq: 1,
                }],
            }],
            limited: false,
        });
        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        let clipboard = rune::clipboard::memory();
        runtime.use_clipboard(&clipboard);
        let mut settle = |key| {
            for _ in 0..30 {
                runtime.frame(1.0 / 60.0);
            }
            let ([x, y, w, h], _) = runtime.presented(key).expect(key);
            runtime.pointer_down(x + w / 2.0, y + h / 2.0);
            runtime.pointer_up(x + w / 2.0, y + h / 2.0);
            runtime.frame(1.0 / 60.0);
        };
        settle("message-open-1");
        settle("message-detail-pages-next");
        settle("message-detail-copy");
        assert_eq!(runtime.state.message_detail, Some((0, 1)));
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some(content.as_str())
        );
    }

    #[test]
    fn pill_targets_project_header_when_collapsed_or_no_active_agent() {
        let branches = vec![
            SidebarBranchMetrics {
                project_index: 0,
                expanded: false,
                agents: vec![(1, Status::Ready)],
            },
            SidebarBranchMetrics {
                project_index: 1,
                expanded: true,
                agents: vec![],
            },
        ];
        let (pill, beam) = compute_sidebar_layout(&branches, Some(1), Some(1), 260.0);
        let pill = pill.unwrap();
        assert_eq!(pill.x, 0.0);
        assert_eq!(
            pill.y,
            PROJECT_ROW_HEIGHT + PROJECT_BRANCH_PB + PROJECT_PILL_INSET_Y
        );
        assert_eq!(pill.w, 260.0);
        assert_eq!(pill.h, PROJECT_ROW_HEIGHT - PROJECT_PILL_INSET_Y * 2.0);
        assert_eq!(pill.radius, PROJECT_PILL_RADIUS);
        assert!(!pill.blocked);
        assert!(beam.is_none());
    }

    #[test]
    fn pill_targets_expanded_agent_node_with_indent_and_blocked_tint() {
        let branches = vec![
            SidebarBranchMetrics {
                project_index: 0,
                expanded: true,
                agents: vec![(10, Status::Working), (11, Status::Blocked)],
            },
            SidebarBranchMetrics {
                project_index: 1,
                expanded: true,
                agents: vec![(12, Status::Done)],
            },
        ];
        let (pill, beam) = compute_sidebar_layout(&branches, Some(0), Some(11), 300.0);
        let pill = pill.unwrap();
        let beam = beam.unwrap();
        let project0_card_h =
            PROJECT_ROW_HEIGHT + 2.0 * AGENT_ROW_HEIGHT + AGENT_ROW_GAP + PROJECT_EXPANDED_PB;
        assert_eq!(beam.index, 0);
        assert_eq!(beam.y, 0.0);
        assert_eq!(beam.w, 300.0);
        assert_eq!(beam.h, project0_card_h);
        assert_eq!(pill.x, AGENT_TREE_INSET);
        assert_eq!(
            pill.y,
            PROJECT_ROW_HEIGHT + AGENT_ROW_HEIGHT + AGENT_ROW_GAP
        );
        assert_eq!(pill.w, 300.0 - AGENT_TREE_INSET - AGENT_TREE_PR);
        assert_eq!(pill.h, AGENT_ROW_HEIGHT);
        assert_eq!(pill.radius, AGENT_PILL_RADIUS);
        assert!(pill.blocked);

        // Selecting project 1 accounts for project 0's expanded card height.
        let (second, second_beam) = compute_sidebar_layout(&branches, Some(1), Some(12), 300.0);
        let second = second.unwrap();
        let second_beam = second_beam.unwrap();
        let project0_total = project0_card_h + PROJECT_BRANCH_PB;
        assert_eq!(second.x, AGENT_TREE_INSET);
        assert_eq!(second.y, project0_total + PROJECT_ROW_HEIGHT);
        assert!(!second.blocked);
        assert_eq!(second_beam.index, 1);
        assert_eq!(second_beam.y, project0_total);
        assert_eq!(
            second_beam.h,
            PROJECT_ROW_HEIGHT + AGENT_ROW_HEIGHT + PROJECT_EXPANDED_PB
        );
    }

    #[test]
    fn pill_is_none_when_selected_project_is_filtered_out() {
        let branches = vec![SidebarBranchMetrics {
            project_index: 2,
            expanded: true,
            agents: vec![(20, Status::Ready)],
        }];
        let (pill, beam) = compute_sidebar_layout(&branches, Some(0), Some(20), 280.0);
        assert!(pill.is_none());
        assert!(beam.is_none());
    }

    #[test]
    fn border_beam_only_shows_for_selected_expanded_project_with_agents() {
        assert!(should_show_project_border_beam(true, true, true));
        assert!(!should_show_project_border_beam(false, true, true));
        assert!(!should_show_project_border_beam(true, false, true));
        assert!(!should_show_project_border_beam(true, true, false));
    }

    #[test]
    fn expanded_project_tree_guides_keep_agent_rows_aligned() {
        let mut state = State::open();
        state.catalog.projects = vec![
            Project {
                path: std::path::PathBuf::from(r"F:\8KW-Projects"),
                pinned: true,
                working_dir: None,
            },
            Project {
                path: std::path::PathBuf::from(r"F:\AgentWorkbench"),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(0);
        fn view_fn(s: &State, _: &mut Cx<State>) -> El {
            let agents0 = [
                project_agent(1, Agent::Codex, Status::Working),
                project_agent(2, Agent::Claude, Status::Blocked),
            ];
            let agents1 = [project_agent(3, Agent::Antigravity, Status::Done)];
            let metrics = vec![
                SidebarBranchMetrics {
                    project_index: 0,
                    expanded: s.project_expanded(0),
                    agents: agents0.iter().map(|node| (node.id, node.status)).collect(),
                },
                SidebarBranchMetrics {
                    project_index: 1,
                    expanded: s.project_expanded(1),
                    agents: agents1.iter().map(|node| (node.id, node.status)).collect(),
                },
            ];
            let (pill, beam) = compute_sidebar_layout(&metrics, s.project, Some(1), 300.0);
            col()
                .w(300.0)
                .fill(color(SIDEBAR))
                .children(beam.map(|target| project_border_beam(target, true)))
                .children(pill.map(sidebar_glass_pill))
                .child(project_branch(
                    s,
                    0,
                    &s.catalog.projects[0],
                    &agents0,
                    Some(1),
                    false,
                ))
                .child(project_branch(
                    s,
                    1,
                    &s.catalog.projects[1],
                    &agents1,
                    Some(1),
                    false,
                ))
        }
        let mut runtime =
            rune::Runtime::new(state, view_fn, (300.0, 480.0), rune::Env::new(true, 1.0));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        let ([ax, ay, aw, ah], _) = runtime.presented("agent-node-1").expect("agent-node-1");
        let ([bx, by, _, _], _) = runtime.presented("agent-node-2").expect("agent-node-2");
        let ([tx, _, tw, _], _) = runtime
            .presented("project-toggle-0")
            .expect("project-toggle-0");
        let ([gx, _, _, _], _) = runtime
            .presented("project-agent-guides-0")
            .expect("project-agent-guides-0");
        assert!((ax - AGENT_TREE_INSET).abs() < 0.5);
        assert!((ay - PROJECT_ROW_HEIGHT).abs() < 0.5);
        assert!((aw - (300.0 - AGENT_TREE_INSET - AGENT_TREE_PR)).abs() < 0.5);
        assert!((ah - AGENT_ROW_HEIGHT).abs() < 0.5);
        assert!((bx - ax).abs() < 0.5);
        assert!((by - (PROJECT_ROW_HEIGHT + AGENT_ROW_HEIGHT + AGENT_ROW_GAP)).abs() < 0.5);
        // Vertical trunk at gx + TREE_GUIDE_TRUNK_X aligns with the center of project-toggle-0.
        assert!(((gx + TREE_GUIDE_TRUNK_X) - (tx + tw * 0.5)).abs() < 0.5);

        // Clicking project-toggle-0 collapses its agent branch and hides guides.
        let ([cx, cy, cw, ch], _) = runtime.presented("project-toggle-0").unwrap();
        runtime.pointer_down(cx + cw * 0.5, cy + ch * 0.5);
        runtime.pointer_up(cx + cw * 0.5, cy + ch * 0.5);
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.project_expanded(0));
        assert!(runtime.find("project-agent-guides-0").is_none());
    }

    #[test]
    fn history_panel_renders_agy_conversation_and_recording_error_banner() {
        let mut state = State::open();
        let project_path = std::path::PathBuf::from(r"F:\wx-writer-project");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::History;
        state.set_recording_status_for_test(
            project_path.clone(),
            RecordingStatus::Error("示例采集异常".into()),
        );
        state.history = History::Ready(HistorySnapshot {
            conversations: vec![Conversation {
                agent: "agy".into(),
                session_id: "f8d5f99a-44bf-41f8-9d71-e4a502be319b".into(),
                cwd: Some(project_path),
                messages: vec![
                    Message {
                        role: "user".into(),
                        text: "最近一次任务是什么？".into(),
                        seq: 1,
                    },
                    Message {
                        role: "assistant".into(),
                        text: "主人，最近一次任务已完成。".into(),
                        seq: 2,
                    },
                ],
            }],
            limited: false,
        });
        state.conversation = Some(0);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([_, _, bw, bh], _) = runtime
            .presented("history-recording-error")
            .expect("recording error banner");
        assert!(bw > 200.0 && bh >= 24.0);
        assert!(runtime.presented("conversation-row-0").is_some());
        assert!(runtime.presented("resume-history").is_some());
        assert!(runtime.presented("message-1").is_some());
        assert!(runtime.presented("message-2").is_some());
    }

    #[test]
    fn external_project_banner_renders_and_switches_session_on_click() {
        let mut state = State::open();
        let proj_a = std::path::PathBuf::from(r"F:\agents-go-cy");
        let proj_b = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![
            Project {
                path: proj_a.clone(),
                pinned: false,
                working_dir: Some(proj_b.clone()),
            },
            Project {
                path: proj_b.clone(),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(0);
        state.section = Section::Terminal;
        let sid = state.add_session_for_test(0, proj_b.clone(), Some(proj_b.clone()));

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([_, _, bw, bh], _) = runtime
            .presented("external-project-banner")
            .expect("external project banner");
        assert!(bw > 300.0 && bh >= 32.0);
        let ([bx, by, btn_w, btn_h], _) = runtime
            .presented("switch-external-project")
            .expect("switch external project button");
        assert!(btn_w > 60.0 && btn_h >= 24.0);

        // Clicking the button migrates the terminal into AgentWorkbench and dismisses the banner.
        runtime.pointer_down(bx + btn_w * 0.5, by + btn_h * 0.5);
        runtime.pointer_up(bx + btn_w * 0.5, by + btn_h * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.project, Some(1));
        assert_eq!(runtime.state.selected_session().map(|s| s.id), Some(sid));
        assert!(runtime.find("external-project-banner").is_none());
    }

    #[test]
    fn external_project_banner_stays_within_narrow_window_and_respects_catalog_busy() {
        let mut state = State::open();
        let proj_a = std::path::PathBuf::from(r"F:\agents-go-cy");
        let long_new = std::path::PathBuf::from(
            r"F:\very-long-external-repository-directory-name-for-narrow-layout-check",
        );
        state.catalog.projects = vec![Project {
            path: proj_a,
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::Terminal;
        state.catalog_busy = true;
        state.add_session_for_test(0, long_new.clone(), Some(long_new));

        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([banner_x, _, banner_w, banner_h], _) = runtime
            .presented("external-project-banner")
            .expect("external project banner");
        let ([btn_x, _, btn_w, btn_h], _) = runtime
            .presented("switch-external-project")
            .expect("switch external project button");
        assert!((28.0..=48.0).contains(&banner_h));
        assert!((64.0..=140.0).contains(&btn_w) && btn_h >= 24.0);
        assert!(btn_x + btn_w <= banner_x + banner_w + 0.5);

        // Clicking while catalog_busy does nothing.
        runtime.pointer_down(btn_x + btn_w * 0.5, 100.0);
        runtime.pointer_up(btn_x + btn_w * 0.5, 100.0);
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.project, Some(0));
    }

    #[test]
    fn compact_chrome_merges_topbar_and_maximizes_terminal_space() {
        let mut state = State::open();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::Terminal;
        state.sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        state.add_session_for_test(0, project_path.clone(), Some(project_path));

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }

        // Topbar hosts section-switch and quit button in a single compact 42px row.
        let ([_, top_y, _, top_h], _) = runtime.presented("topbar").expect("topbar");
        let ([_, sw_y, _, sw_h], _) = runtime.presented("section-switch").expect("section-switch");
        let ([_, q_y, _, q_h], _) = runtime.presented("quit-workbench").expect("quit-workbench");
        assert!((top_h - 42.0).abs() < 0.5);
        assert!(sw_y >= top_y && sw_y + sw_h <= top_y + top_h);
        assert!(q_y >= top_y && q_y + q_h <= top_y + top_h);

        // Redundant project-header and terminal-heading bars are removed.
        assert!(runtime.find("project-header").is_none());
        assert!(runtime.find("terminal-heading").is_none());

        // Sidebar header keeps New/Add buttons on a single row even at SIDEBAR_MIN_WIDTH.
        let ([_, sh_y, sh_w, sh_h], _) =
            runtime.presented("sidebar-header").expect("sidebar-header");
        let ([new_x, new_y, new_w, new_h], _) =
            runtime.presented("new-project").expect("new-project");
        let ([add_x, add_y, add_w, _], _) = runtime.presented("add-project").expect("add-project");
        assert!(sh_h <= 32.0);
        assert!((new_y - add_y).abs() < 0.5);
        assert!(new_y >= sh_y && new_y + new_h <= sh_y + sh_h + 0.5);
        assert!(add_x >= new_x + new_w);
        assert!(add_x + add_w <= sh_w + 20.0);

        // Terminals card starts immediately below topbar + compact workspace padding.
        let ([_, term_y, _, term_h], _) = runtime.presented("terminals").expect("terminals");
        assert!(term_y <= 56.0, "expected terminals y <= 56, got {term_y}");
        assert!(term_h >= 680.0, "expected terminals h >= 680, got {term_h}");

        // Switching to History via topbar segmented control works.
        let ([hx, hy, hw, hh], _) = runtime.presented("history-page").expect("history-page");
        runtime.pointer_down(hx + hw * 0.5, hy + hh * 0.5);
        runtime.pointer_up(hx + hw * 0.5, hy + hh * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.section == Section::History);
        assert!(runtime.presented("history").is_some());
    }

    #[test]
    fn project_pin_button_toggles_pin_state_and_fits_sidebar() {
        let temp = std::env::temp_dir().join(format!(
            "awb-ui-pin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let proj_a = temp.join("AlphaProject");
        let proj_b = temp.join("BetaProject");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();
        let catalog_file = temp.join("projects.json");
        let imported_a = crate::projects::Catalog::import(&catalog_file, &proj_a).unwrap();
        crate::projects::Catalog::import(&catalog_file, &proj_b).unwrap();
        crate::projects::Catalog::set_pinned(&catalog_file, &imported_a.path, true).unwrap();

        let mut state = State::open();
        state.catalog = crate::projects::Catalog::load(&catalog_file).unwrap();
        state.set_catalog_path_for_test(Some(catalog_file.clone()));
        state.project = Some(0);
        state.section = Section::Terminal;
        state.sidebar_width = Some(SIDEBAR_MIN_WIDTH);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }

        let ([sb_x, _, sb_w, _], _) = runtime.presented("sidebar").expect("sidebar");
        let ([p0_x, _, p0_w, p0_h], _) = runtime.presented("pin-project-0").expect("pin-project-0");
        let ([p1_x, p1_y, p1_w, p1_h], _) =
            runtime.presented("pin-project-1").expect("pin-project-1");
        assert!(runtime.presented("project-pin-icon-0").is_some());
        assert!(runtime.presented("project-pin-icon-1").is_some());
        assert!(p0_w >= 24.0 && p0_h >= 24.0);
        assert!(p1_w >= 24.0 && p1_h >= 24.0);
        assert!(p0_x + p0_w <= sb_x + sb_w + 0.5);
        assert!(p1_x + p1_w <= sb_x + sb_w + 0.5);

        // Clicking pin-project-1 pins project 1 without changing the selected project.
        runtime.pointer_down(p1_x + p1_w * 0.5, p1_y + p1_h * 0.5);
        runtime.pointer_up(p1_x + p1_w * 0.5, p1_y + p1_h * 0.5);
        runtime.frame(1.0 / 60.0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut tx = Tx::default();
        while runtime.state.catalog_busy && std::time::Instant::now() < deadline {
            runtime.state.poll(0.0, &mut tx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !runtime.state.catalog_busy,
            "notice: {:?}",
            runtime.state.notice
        );
        assert!(
            runtime.state.catalog.projects[1].pinned,
            "notice: {:?}, projects: {:?}",
            runtime.state.notice,
            runtime
                .state
                .catalog
                .projects
                .iter()
                .map(|p| (&p.path, p.pinned))
                .collect::<Vec<_>>()
        );
        assert_eq!(runtime.state.project, Some(0));

        // Clicking while catalog_busy does nothing.
        runtime.state.catalog_busy = true;
        runtime.frame(1.0 / 60.0);
        let ([p0_x, p0_y, p0_w, p0_h], _) =
            runtime.presented("pin-project-0").expect("pin-project-0");
        runtime.pointer_down(p0_x + p0_w * 0.5, p0_y + p0_h * 0.5);
        runtime.pointer_up(p0_x + p0_w * 0.5, p0_y + p0_h * 0.5);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.catalog.projects[0].pinned);

        let _ = std::fs::remove_dir_all(&temp);
    }
}
