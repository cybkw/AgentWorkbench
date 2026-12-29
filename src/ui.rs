use std::{
    collections::HashMap,
    f32::consts::{FRAC_PI_2, TAU},
    time::Duration,
};

use rune::{
    Align, Color, Cursor, Cx, Easing, El, FileDialogOptions, Icon, LineCap, LoopSpec, MotionIntent,
    Path, Phase, PopupAnchor, PopupItem, PopupMenu, ScrollSpec, Shadow, Shape, Side, Spring,
    SpringPair, TextStyle, Transition, Tx, canvas, col, el, icon, row, text, text_input,
};

use crate::agent_status::{Agent, Status};
use crate::app::{
    CloseTarget, ExternalProjectTarget, HISTORY_PAGE, History, LauncherHover, RecordingStatus,
    Section, Session, SidebarSort, State, TerminalLauncher, TerminalRename,
};
use crate::handover::{
    HandoverDialog, HandoverDocViewer, HandoverFallback, SessionWorkflow, same_codex_home,
};
use crate::launch::{AgentAccount, SessionAccount};
use crate::projects::{Conversation, HistorySnapshot, Message, Project};
use crate::terminal_view::{TrailLayout, terminal_view_with_trail_layout};
use awok::APP_NAME;
mod desk;
mod inbox;
mod mobile;

const CANVAS: u32 = 0x07080a;
const INK: u32 = 0x0c0d10;
const STATUSBAR_BG: u32 = 0x090a0d;
const SIDEBAR: u32 = 0x111317;
const RAISED: u32 = 0x17191f;
const HOVER: u32 = 0x1e2129;
const LINE: u32 = 0x22252c;
const LINE_STRONG: u32 = 0x30343f;
const FOREGROUND: u32 = 0xf4f5f7;
const SECONDARY: u32 = 0xc6ccd6;
const MUTED: u32 = 0x8b92a0;
const SUBTLE: u32 = 0x5e6470;
const PATH_TONE: u32 = 0x788090;
const ACCENT: u32 = 0x5bc0be;
const ACCENT_BRIGHT: u32 = 0x6ed6d3;
const ACCENT_LINE: u32 = 0x3b8a88;
const WORKING: u32 = 0x6ea8fe;
const CLOSE_FILL: u32 = 0x6e2b33;
const CLOSE_HOVER: u32 = 0x8b3741;
const DANGER: u32 = 0xf28482;
const COMPLETE: u32 = 0x5ad19a;
const CONFIRM: u32 = 0xf2b46e;
const CONFIRM_FILL: u32 = 0x221b14;
const CONFIRM_LINE: u32 = 0x6f5133;
const ACCOUNT_TONE: u32 = 0xd2a8e8;
const ACCOUNT_BG: u32 = 0x261d2e;
const QUOTA_HEALTHY: u32 = 0xe2e8f0;
const QUOTA_LABEL: u32 = 0x7d8594;
const QUOTA_RESET_TEXT: u32 = 0x848b99;
const QUOTA_RESET_ICON_TONE: u32 = 0x6e7585;
const MODAL_BG: u32 = 0x13151b;
const MESSAGE_PAGE: usize = 20;
const MESSAGE_PREVIEW_BYTES: usize = 2 * 1024;
const MESSAGE_DETAIL_BYTES: usize = 8 * 1024;
pub const TITLEBAR_HEIGHT: f32 = 42.0;
// Optical baseline shifts compensate Rune's descender-inclusive line box on single-line topbar
// text without descenders (CJK, digits, symbols), calibrated against rendered pixels.
const TOPBAR_TEXT_OPTICAL_Y_SM: f32 = 1.0;
const TOPBAR_TEXT_OPTICAL_Y_MD: f32 = 0.75;
const TERMINAL_TAB_WIDTH: f32 = 76.0;
const HISTORY_TAB_WIDTH: f32 = 104.0;
const SECTION_SWITCH_GAP: f32 = 2.0;
const SECTION_SWITCH_PAD: f32 = 2.0;
const SECTION_SWITCH_WIDTH: f32 =
    TERMINAL_TAB_WIDTH + HISTORY_TAB_WIDTH + SECTION_SWITCH_GAP + 2.0 * SECTION_SWITCH_PAD;
const TOPBAR_PULSE_PERIOD_SECS: f64 = 3.2;
const TOPBAR_PULSE_LENGTH: f32 = 108.0;
const SIDEBAR_MIN_WIDTH: f32 = 236.0;
const SIDEBAR_MAX_WIDTH: f32 = 600.0;
const SIDEBAR_RAIL_WIDTH: f32 = 58.0;
const SIDEBAR_COMPACT_STATUS_WIDTH: f32 = 228.0;
const WORKSPACE_MIN_WIDTH: f32 = 440.0;
const DIVIDER_WIDTH: f32 = 5.0;
const WATCH_INLINE_MIN: f32 = 836.0;
const PARALLEL_WATCH_GAP: f32 = 8.0;
const TRAIL_SIDE_MIN_WORKSPACE: f32 = 1060.0;
const GROUP_HEADER_HEIGHT: f32 = 22.0;
const GROUP_SECTION_GAP: f32 = 8.0;
const PROJECT_ROW_HEIGHT: f32 = 34.0;
const PROJECT_BRANCH_PB: f32 = 2.0;
const AGENT_TREE_ML: f32 = 16.0;
const AGENT_TREE_PL: f32 = 12.0;
const AGENT_TREE_PR: f32 = 6.0;
const AGENT_TREE_INSET: f32 = AGENT_TREE_ML + AGENT_TREE_PL;
const AGENT_ROW_HEIGHT: f32 = 44.0;
const AGENT_ROW_GAP: f32 = 5.0;
const AGENT_ICON_BOX: f32 = 24.0;
const AGENT_NODE_PADDING: f32 = 8.0;
const AGENT_ICON_CENTER_X: f32 = AGENT_TREE_PL + AGENT_NODE_PADDING + AGENT_ICON_BOX * 0.5;
const PROJECT_EXPANDED_PB: f32 = 6.0;
const PROJECT_PILL_INSET_Y: f32 = 1.0;
const PROJECT_PILL_RADIUS: f32 = 8.0;
const AGENT_PILL_RADIUS: f32 = 7.0;
const BORDER_BEAM_WIDTH: f32 = 2.2;
const BORDER_BEAM_PERIOD_SECS: f64 = 2.4;
const TREE_GUIDE_TOP_OVERLAP: f32 = 6.0;
const TREE_GUIDE_TRUNK_X: f32 = 2.0;
const TREE_GUIDE_END_X: f32 = 11.5;
const TREE_GUIDE_RADIUS: f32 = 5.0;
// Leading edge surges forward faster than the trailing edge so the capsule stretches like a
// liquid droplet while travelling, then settles with an elastic bounce.
const LIQUID_LEAD: Spring = Spring::new(0.28, 0.28);
const LIQUID_TRAIL: Spring = Spring::new(0.46, 0.20);
const DISCLOSURE_SPRING: Spring = Spring::new(0.22, 0.85);
const LAUNCHER_COLOR_SPRING: Spring = Spring::new(0.24, 0.88);
const LAUNCHER_WHEEL_SPRINGS: SpringPair =
    SpringPair::new(Spring::new(0.32, 0.70), Spring::new(0.20, 0.92));
const LAUNCHER_PETAL_SPRINGS: SpringPair =
    SpringPair::new(Spring::new(0.36, 0.66), Spring::new(0.18, 0.94));
const LAUNCHER_LEAVE_DELAY: Duration = Duration::from_millis(120);

static QUOTA_RESET_ICON: Icon = Icon {
    name: "quota-reset",
    view: 24.0,
    body: r#"<path d="M4 5v5h5 M4.6 10a7.8 7.8 0 1 1 0.6 5.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static TERMINAL_TAB_ICON: Icon = Icon {
    name: "terminal-tab",
    view: 16.0,
    body: r#"<path d="M3.2 4.6 L6.8 8 L3.2 11.4 M8.6 11.4 H13" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHECK_ICON: Icon = Icon {
    name: "check-action",
    view: 20.0,
    body: r#"<path d="M4.5 10.5 L8.2 14.2 L15.5 6.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static SETTINGS: Icon = Icon {
    name: "workbench-settings",
    view: 24.0,
    body: r#"<path d="M10.4 2 H13.6 L14.3 4.5 L15.7 5.1 L18 3.8 L20.2 6 L18.9 8.3 L19.5 9.7 L22 10.4 V13.6 L19.5 14.3 L18.9 15.7 L20.2 18 L18 20.2 L15.7 18.9 L14.3 19.5 L13.6 22 H10.4 L9.7 19.5 L8.3 18.9 L6 20.2 L3.8 18 L5.1 15.7 L4.5 14.3 L2 13.6 V10.4 L4.5 9.7 L5.1 8.3 L3.8 6 L6 3.8 L8.3 5.1 L9.7 4.5 Z M15.4 12 A3.4 3.4 0 1 1 8.6 12 A3.4 3.4 0 1 1 15.4 12 Z" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linejoin="round"/>"#,
};

static PROJECT_DISCLOSURE_CHEVRON: Icon = Icon {
    name: "project-disclosure-chevron",
    view: 16.0,
    body: r#"<path d="M6.25 4.25 L10.25 8 L6.25 11.75" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_DOWN_ICON: Icon = Icon {
    name: "chevron-down",
    view: 16.0,
    body: r#"<path d="M4.25 6.25 L8 10 L11.75 6.25" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static SORT_ARROWS_ICON: Icon = Icon {
    name: "sort-arrows",
    view: 16.0,
    body: r#"<path d="M5.25 12.25 V3.75 M3 6 L5.25 3.75 L7.5 6 M10.75 3.75 V12.25 M8.5 10 L10.75 12.25 L13 10" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"/>"#,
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

static LAUNCHER_CLOSE_ICON: Icon = Icon {
    name: "launcher-close-icon",
    view: 16.0,
    body: r#"<path d="M4.5 4.5 L11.5 11.5 M11.5 4.5 L4.5 11.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

static LAUNCHER_BACK_ICON: Icon = Icon {
    name: "launcher-back-icon",
    view: 16.0,
    body: r#"<path d="M9.5 3.75 L5.25 8 L9.5 12.25 M6.0 8 H12.25" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PANEL_LEFT_CLOSE_ICON: Icon = Icon {
    name: "panel-left-close",
    view: 20.0,
    body: r#"<rect x="2.5" y="3.25" width="15" height="13.5" rx="2.25" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M7.5 3.5 V16.5 M13.75 7.5 L11.25 10 L13.75 12.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PANEL_LEFT_OPEN_ICON: Icon = Icon {
    name: "panel-left-open",
    view: 20.0,
    body: r#"<rect x="2.5" y="3.25" width="15" height="13.5" rx="2.25" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M7.5 3.5 V16.5 M11.5 7.5 L14 10 L11.5 12.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PENDING_INBOX_ICON: Icon = Icon {
    name: "pending-inbox",
    view: 20.0,
    body: r#"<path d="M3.25 11.25 L5.2 4.75 A1.5 1.5 0 0 1 6.64 3.75 H13.36 A1.5 1.5 0 0 1 14.8 4.75 L16.75 11.25 V14.75 A1.5 1.5 0 0 1 15.25 16.25 H4.75 A1.5 1.5 0 0 1 3.25 14.75 Z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M3.5 11.25 H7.2 L8.3 13 H11.7 L12.8 11.25 H16.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PARALLEL_WATCH_ICON: Icon = Icon {
    name: "parallel-watch",
    view: 20.0,
    body: r#"<rect x="2.5" y="3.25" width="15" height="13.5" rx="2.25" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M11.5 3.5 V16.5 M11.5 10 H17.25" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

static ARROW_RIGHT_ICON: Icon = Icon {
    name: "arrow-right",
    view: 16.0,
    body: r#"<path d="M3.5 8 H12.25 M8.75 4.5 L12.25 8 L8.75 11.5" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static LOCATE_ICON: Icon = Icon {
    name: "locate-session",
    view: 20.0,
    body: r#"<path d="M3 7V4Q3 3 4 3H7 M13 3H16Q17 3 17 4V7 M3 13V16Q3 17 4 17H7 M13 17H16Q17 17 17 16V13 M12 12L14 14" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="9.5" cy="9.5" r="3" stroke="currentColor" stroke-width="1.5" fill="none"/>"#,
};

static MESSAGES_ICON: Icon = Icon {
    name: "history-messages",
    view: 20.0,
    body: r#"<path d="M2.5 4.5Q2.5 2.75 4.25 2.75H11.25Q13 2.75 13 4.5V9.25Q13 11 11.25 11H6.25L2.5 13.75Z M15.75 7.25Q17.5 7.25 17.5 9V17.25L13.75 14.5H9.25Q7.5 14.5 7.5 12.75" stroke="currentColor" fill="none" stroke-linejoin="round" stroke-width="1.55"/>"#,
};

static TRAIL_ICON: Icon = Icon {
    name: "prompt-trail",
    view: 20.0,
    body: r#"<path d="M3 3V15Q3 16 4 16H7M3 9H7M10 9H17M10 16H17M7 3H17" stroke="currentColor" fill="none" stroke-width="1.5" stroke-linecap="round"/>"#,
};

static COPY_ICON: Icon = Icon {
    name: "copy-action",
    view: 20.0,
    body: r#"<rect x="7" y="7" width="10" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M4 13Q2.5 13 2.5 11.5V4Q2.5 2.5 4 2.5H11.5Q13 2.5 13 4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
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
        .font(TextStyle::new(11.5, 400.0).mono())
        .color(color(PATH_TONE))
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
    let weight = if active { 560.0 } else { 460.0 };
    button_with_weight(key, title, active, weight, action)
}

fn button_with_weight(
    key: impl Into<String>,
    title: &str,
    active: bool,
    weight: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let base = row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(10.0)
        .center()
        .radius(6.0)
        .continuous_corners();
    let styled = if active {
        base.fill(color_alpha(ACCENT, 0.065))
            .hover(color_alpha(ACCENT, 0.115))
            .border(1.0, color_alpha(ACCENT, 0.32))
    } else {
        base.fill(color(RAISED))
            .hover(color(HOVER))
            .border(1.0, color(LINE))
    };
    styled
        .child(label(
            title,
            12.0,
            weight,
            if active { ACCENT_BRIGHT } else { SECONDARY },
        ))
        .on_press_tx(action)
}

fn count_chip(count: impl Into<String>, active: bool, weight: f32) -> El {
    row()
        .h(16.0)
        .px(5.0)
        .center()
        .radius(4.0)
        .fill(if active {
            color_alpha(ACCENT, 0.09)
        } else {
            color_alpha(0xffffff, 0.03)
        })
        .child(
            text(count.into())
                .font(TextStyle::new(10.5, weight).mono())
                .color(if active {
                    color(ACCENT_BRIGHT)
                } else {
                    color(MUTED)
                }),
        )
}

pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    cx.caption_color(color(SECONDARY));
    // Keep live status and output visible without running decorative loops in the background.
    if !state.window_focused {
        cx.reduced_motion(true);
    }
    let current = state
        .selected_session()
        .filter(|_| state.section == Section::Terminal);
    let maximum = (state.window_width - WORKSPACE_MIN_WIDTH - DIVIDER_WIDTH)
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    let width = state
        .sidebar_width
        .unwrap_or(if state.window_width < 1010.0 {
            SIDEBAR_MIN_WIDTH
        } else {
            268.0
        })
        .clamp(SIDEBAR_MIN_WIDTH, maximum);
    let sidebar_effective = if state.sidebar_collapsed {
        SIDEBAR_RAIL_WIDTH
    } else {
        width + DIVIDER_WIDTH
    };
    let workspace_pad = 16.0;
    let workspace_avail = (state.window_width - sidebar_effective - workspace_pad).max(0.0);
    let mut counts = [0; 3];
    let mut waiting = Vec::new();
    for session in state.sessions.iter().rev().filter(|s| s.process.is_some()) {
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
    let next = state
        .pending_session_reveal
        .or_else(|| current.map(|session| session.id))
        .and_then(|id| waiting.iter().position(|session| session.id == id))
        .map_or(0, |index| (index + 1) % waiting.len());
    let blocked = waiting.get(next).copied();
    let main_row = if state.sidebar_collapsed {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(sidebar_rail(state, counts[0]))
            .child(workspace(state, workspace_avail))
    } else {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(sidebar(state, width, counts[0], next, blocked, &waiting))
            .child(sidebar_divider(width, maximum))
            .child(workspace(state, workspace_avail))
    };
    col()
        .key("workbench")
        .on_window_focus(|s: &mut State, focused, _| s.window_focused = focused)
        .on_key(|s: &mut State, event, tx| {
            if event.mods.ctrl && !event.mods.alt && event.is_command('k') {
                s.sidebar_collapsed = false;
                s.project_filter.focused = true;
                tx.focus_when_shown("project-search", true);
                tx.instant();
                return true;
            }
            false
        })
        .w_full()
        .h_full()
        .fill(color(INK))
        .on_layout(|state: &mut State, [_, _, width, _]| state.window_width = width)
        .child(topbar(state, current, counts[1] > 0, cx.chrome_insets()))
        .child(main_row)
        .child(statusbar(state, counts, blocked))
        .children(state.work.open.then(|| inbox::dialog(state, &waiting)))
        .children(state.resume_dialog.as_ref().map(|resume| {
            let dismiss = |s: &mut State, tx: &mut Tx| {
                s.resume_dialog = None;
                tx.focus_when_shown("resume-history", false);
                tx.instant();
            };
            let cwd = resume.cwd.display().to_string();
            dialog_overlay(
                "history-resume",
                "续接历史会话",
                460.0,
                dismiss,
                col()
                    .child(label("续接历史会话", 16.0, 650.0, FOREGROUND))
                    .child(label(
                        format!(
                            "将在新终端中启动 {}，保留已有终端。",
                            history_agent(&resume.agent).0
                        ),
                        12.5,
                        430.0,
                        SECONDARY,
                    ))
                    .child(
                        col()
                            .padding(12.0)
                            .radius(8.0)
                            .fill(color(CANVAS))
                            .gap(6.0)
                            .child(
                                label(&resume.title, 13.0, 550.0, FOREGROUND)
                                    .w_full()
                                    .truncate()
                                    .help_when_truncated(resume.title.clone()),
                            )
                            .child(path_label(cwd).w_full())
                            .child(
                                text(resume.session_id.clone())
                                    .font(TextStyle::new(11.5, 400.0).mono())
                                    .color(color(MUTED)),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .justify_end()
                            .gap(8.0)
                            .child(button("cancel-resume", "取消", false, dismiss).autofocus())
                            .child(button(
                                "confirm-resume",
                                "在新终端续接",
                                true,
                                |s, tx| {
                                    if let Some(resume) = s.resume_dialog.take() {
                                        s.resume_history(resume, tx)
                                    }
                                },
                            )),
                    ),
            )
        }))
        .children(
            state
                .pending_queue_open
                .then(|| pending_queue_dialog(state, &waiting)),
        )
        .children(match state.closing {
            Some(CloseTarget::Terminal(id)) => state
                .sessions
                .iter()
                .find(|session| session.id == id)
                .map(|session| terminal_close_popover(session, state.sidebar_collapsed)),
            _ => None,
        })
        .children(state.history_deletion.as_ref().map(|deletion| {
            destructive_confirmation(
                "history-delete",
                "删除会话历史？".into(),
                format!(
                    "「{}」将从本机 {APP_NAME} 的会话历史中移除。",
                    deletion.title
                ),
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
        .children(state.terminal_rename.as_ref().and_then(|rename| {
            let session = state
                .sessions
                .iter()
                .find(|session| session.id == rename.id)?;
            Some(terminal_rename_dialog(rename, session))
        }))
        .children(
            state
                .handover_doc_viewer
                .as_ref()
                .map(|doc| handover_doc_viewer(state, doc)),
        )
        .children(
            state
                .terminal_launcher
                .as_ref()
                .map(|launcher| terminal_launcher_overlay(state, launcher)),
        )
        .children(state.settings_open.then(|| settings_dialog(state)))
        .children(state.quota_details.as_ref().map(quota_dialog))
        .children(
            state
                .quit_dialog
                .then(|| quit_workbench_confirmation(state)),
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

fn topbar(
    state: &State,
    current: Option<&Session>,
    working: bool,
    insets: rune::ChromeInsets,
) -> El {
    let project_info = state
        .project
        .and_then(|index| state.catalog.projects.get(index))
        .map(|project| {
            let directory = match state.section {
                Section::Terminal => current
                    .map(|session| session.working_dir())
                    .unwrap_or_else(|| project.working_dir()),
                Section::History => &project.path,
            }
            .display()
            .to_string();
            (project.name(), directory)
        });
    let terminal_count = state.project.map_or(0, |project| {
        state
            .sessions
            .iter()
            .filter(|session| session.project == project)
            .count()
    });
    let history_count = match &state.history {
        History::Ready(snapshot) => Some(snapshot.conversations.len()),
        _ => None,
    };
    let available = state.window_width - insets.leading - insets.trailing;
    let quota = current.and_then(|s| state.quota_label(s));
    let has_quota = quota.is_some();
    let project_title_max = if has_quota {
        match available as u32 {
            0..=849 => 64.,
            850..=1149 => 126.,
            1150..=1400 => 176.,
            _ => 210.,
        }
    } else if current.is_some() && state.window_width < 1040.0 {
        170.0
    } else {
        300.0
    };
    let path_copied = state.topbar_path_copied();
    let left = match project_info {
        Some((name, directory)) => {
            let copy_dir = directory.clone();
            row()
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .children(state.agent_icons.as_ref().map(|icons| icons.workbench()))
                .child(
                    row().max_w(project_title_max).center_y().child(
                        label(name.clone(), 13.0, 560.0, FOREGROUND)
                            .truncate()
                            .help_when_truncated(name),
                    ),
                )
                .child(
                    el().w(1.0)
                        .h(12.0)
                        .fill(color_alpha(0xffffff, 0.09))
                        .a11y_hidden(),
                )
                .child(
                    row()
                        .key("topbar-path")
                        .role("button")
                        .label("复制当前工作目录")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .shrink()
                        .h(24.0)
                        .px(7.0)
                        .center_y()
                        .radius(6.0)
                        .fill(if path_copied {
                            color_alpha(COMPLETE, 0.08)
                        } else {
                            Color::TRANSPARENT
                        })
                        .border(
                            1.0,
                            if path_copied {
                                color_alpha(COMPLETE, 0.26)
                            } else {
                                Color::TRANSPARENT
                            },
                        )
                        .hover(if path_copied {
                            color_alpha(COMPLETE, 0.10)
                        } else {
                            color_alpha(0xffffff, 0.04)
                        })
                        .gap(5.0)
                        .children(
                            (available >= if has_quota { 1120. } else { 1010. }).then(|| {
                                path_label(directory.clone())
                                    .color(color(if path_copied { COMPLETE } else { PATH_TONE }))
                                    .shrink()
                            }),
                        )
                        .child(
                            icon(if path_copied { &CHECK_ICON } else { &COPY_ICON }, 12.5)
                                .color(color(if path_copied { COMPLETE } else { SUBTLE }))
                                .a11y_hidden(),
                        )
                        .help(if path_copied {
                            format!("已复制工作目录 · {directory}")
                        } else {
                            format!("复制工作目录 · {directory}")
                        })
                        .on_press_tx(move |state: &mut State, tx| {
                            tx.copy(copy_dir.clone());
                            state.mark_topbar_path_copied(tx);
                        }),
                )
        }
        None => row()
            .min_w(0.0)
            .gap(8.0)
            .center_y()
            .children(state.agent_icons.as_ref().map(|icons| icons.workbench()))
            .child(label(APP_NAME, 13.0, 560.0, FOREGROUND)),
    };
    let mut left = row()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .pl(14.0 + insets.leading)
        .pr(12.0)
        .center_y()
        .child(left.shrink());
    let right_padding = 14.0 + insets.trailing;
    let right_min = 12.0 + right_padding + SECTION_SWITCH_WIDTH;
    let mut right = row()
        .pl(12.0)
        .pr(right_padding)
        .center_y()
        .justify_end()
        .children(
            state
                .project
                .map(|_| section_switch(state.section, terminal_count, history_count)),
        );
    if current.is_some() {
        // Keep the title centered when space allows, and reserve room for the section switch.
        left = row().w(0.0).grow(1.0).min_w(0.0).child(left);
        right = row()
            .w(0.0)
            .grow(1.0)
            .min_w(right_min)
            .justify_end()
            .child(right);
    }
    row()
        .key("topbar")
        .w_full()
        .h(TITLEBAR_HEIGHT)
        .center_y()
        .window_drag()
        .fill(color(INK))
        .border_sides([0.0, 0.0, 1.0, 0.0], color(LINE))
        .child(left)
        .children(current.map(|session| current_terminal_title(state, session, quota, available)))
        .child(right)
        .children(working.then(topbar_working_pulses))
}

fn quota_tone(remaining: Option<u8>) -> u32 {
    match remaining {
        None => SUBTLE,
        Some(n) if n < 25 => DANGER,
        Some(n) if n < 50 => CONFIRM,
        Some(_) => QUOTA_HEALTHY,
    }
}

fn quota_bar_tone(remaining: Option<u8>) -> u32 {
    match remaining {
        None => SUBTLE,
        Some(n) if n < 25 => DANGER,
        Some(n) if n < 50 => CONFIRM,
        Some(_) => ACCENT_BRIGHT,
    }
}

fn current_terminal_title(
    state: &State,
    session: &Session,
    quota: Option<crate::quota::QuotaLabel>,
    available: f32,
) -> El {
    let max_title = if quota.is_some() {
        ((available - 840.) * 0.35).clamp(44., 185.)
    } else {
        (available * 0.22).clamp(100., 260.)
    };
    let agent = session_agent(session);
    let name = agent.map_or("PowerShell", Agent::label);
    let account = session.account();
    let compact = quota.is_some() && available < 1070.;
    let has_quota = quota.is_some();
    let quota = quota.map(|mut quota| {
        if let Some(acct) = &account {
            quota.update = format!("{} · {}", acct.tag, quota.update);
        }
        topbar_quota(quota, available)
    });
    let identity = row()
        .gap(6.)
        .center_y()
        .child(session_icon(state, agent, 16.))
        .child(
            label(name, 12.5, 560., FOREGROUND)
                .min_w(0.)
                .max_w(max_title)
                .truncate()
                .offset(0., 0.5)
                .help_when_truncated(name),
        )
        .child(
            row().key("topbar-session-id").center_y().child(
                text(format!("#{}", session.id))
                    .font(TextStyle::new(11., 400.).mono().features("'tnum' 1"))
                    .color(color(SUBTLE))
                    .offset(0., TOPBAR_TEXT_OPTICAL_Y_SM),
            ),
        )
        .children(account.map(|mut acct| {
            let max_width = if compact {
                39.
            } else if available < 1250. {
                88.
            } else {
                140.
            };
            if compact {
                acct.tag = acct.badge.clone();
            }
            account_tag_pill("topbar-account-tag", &acct, max_width, 450.0)
        }));
    row()
        .key("current-terminal-title")
        .h(26.)
        .pl(9.)
        .pr(if has_quota { 4. } else { 9. })
        .gap(9.)
        .center_y()
        .radius(7.)
        .continuous_corners()
        .fill(color_alpha(0xffffff, 0.020))
        .border(1.0, color_alpha(0xffffff, 0.055))
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 0.0,
            color: color_alpha(0xffffff, 0.022),
            inset: true,
        })
        .child(identity)
        .child(topbar_status_chip(session_status(session)).key("topbar-status"))
        .children(quota.map(|quota| {
            row()
                .center_y()
                .gap(4.)
                .child(
                    el().w(1.)
                        .h(12.)
                        .fill(color_alpha(0xffffff, 0.09))
                        .a11y_hidden(),
                )
                .child(quota)
        }))
}

fn topbar_quota(quota: crate::quota::QuotaLabel, available: f32) -> El {
    let block = row()
        .key("topbar-agent-quota")
        .role("button")
        .label("查看额度详情")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .help(quota.help())
        .h(20.)
        .pl(8.)
        .pr(6.)
        .gap(11.)
        .center_y()
        .radius(5.)
        .hover(color_alpha(0xffffff, 0.045));
    let period = |period: &crate::quota::QuotaPeriod, key| {
        let missing = period.remaining.is_none();
        let value_tone = quota_tone(period.remaining);
        row()
            .gap(4.)
            .center_y()
            .child(
                text(&period.name)
                    .font(TextStyle::new(11., 400.).mono())
                    .color(color(if missing { SUBTLE } else { QUOTA_LABEL }))
                    .offset(0., TOPBAR_TEXT_OPTICAL_Y_SM),
            )
            .child(
                text(period.amount())
                    .font(TextStyle::new(11.5, 550.).mono().features("'tnum' 1"))
                    .color(color(value_tone)),
            )
            .children(
                period
                    .reset
                    .as_ref()
                    .filter(|_| available >= 1100.)
                    .map(|time| {
                        row()
                            .key(key)
                            .center_y()
                            .gap(3.5)
                            .ml(2.)
                            .child(
                                icon(&QUOTA_RESET_ICON, 12.)
                                    .color(color(QUOTA_RESET_ICON_TONE))
                                    .offset(0., -0.25)
                                    .a11y_hidden(),
                            )
                            .child(
                                text(&time.compact)
                                    .font(TextStyle::new(10.5, 400.).mono().features("'tnum' 1"))
                                    .color(color(QUOTA_RESET_TEXT))
                                    .offset(0., TOPBAR_TEXT_OPTICAL_Y_SM),
                            )
                    }),
            )
    };
    let block = match &quota.periods {
        Some([short, week]) => block
            .child(period(short, "quota-reset-short"))
            .child(period(week, "quota-reset-week")),
        None => {
            block.child(label(quota.scope, 11., 400., SUBTLE).offset(0., TOPBAR_TEXT_OPTICAL_Y_SM))
        }
    };
    block.on_press_tx(move |s: &mut State, tx| {
        s.quota_details = Some(quota.clone());
        tx.focus_when_shown("close-quota", false);
        tx.instant();
    })
}

fn topbar_working_pulses() -> El {
    row()
        .key("topbar-working-pulses")
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(1.5)
        .a11y_hidden()
        .transition(Transition::none())
        .child(topbar_pulse(true))
        .child(topbar_pulse(false))
}

fn topbar_pulse(leftward: bool) -> El {
    let direction = if leftward { -1.0 } else { 1.0 };
    let angle = direction * FRAC_PI_2;
    let (left_edge, right_edge) = if leftward { (96.0, 16.0) } else { (16.0, 96.0) };
    let (left, right, keys) = if leftward {
        (
            Some(0.0),
            None,
            ["topbar-pulse-left", "topbar-pulse-left-2"],
        )
    } else {
        (
            None,
            Some(0.0),
            ["topbar-pulse-right", "topbar-pulse-right-2"],
        )
    };
    // Start at the center and overshoot so the tail clears the outer edge before wrapping.
    let slide = LoopSpec::slide(
        TOPBAR_PULSE_PERIOD_SECS,
        [-direction, 0.0],
        [0.15 * direction, 0.0],
    )
    .easing(Easing::LINEAR);
    el().w_frac(0.5)
        .h_full()
        .clip_fade(left_edge, 0.0, right_edge, 0.0)
        .children(keys.into_iter().enumerate().map(|(index, key)| {
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .looping(LoopSpec {
                    delay: index as f64 * slide.period / keys.len() as f64,
                    ..slide
                })
                .child(
                    el().key(key)
                        .pin(left, None, right, Some(0.0))
                        .size(TOPBAR_PULSE_LENGTH, 1.5)
                        .radius(0.75)
                        .linear_gradient(
                            angle,
                            [
                                (0.0, Color::TRANSPARENT),
                                (0.40, color_alpha(WORKING, 0.50)),
                                (0.68, color_alpha(ACCENT_BRIGHT, 0.72)),
                                (1.0, Color::TRANSPARENT),
                            ],
                        ),
                )
        }))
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
    pinned: bool,
    expanded: bool,
    agents: Vec<(u64, Status)>,
}

#[cfg(test)]
fn sidebar_group_header_before(
    branches: &[SidebarBranchMetrics],
    idx: usize,
) -> Option<(&'static str, bool, usize)> {
    let any_pinned = branches.iter().any(|branch| branch.pinned);
    if !any_pinned {
        return None;
    }
    let branch = branches.get(idx)?;
    if idx == 0 && branch.pinned {
        let count = branches.iter().filter(|item| item.pinned).count();
        return Some(("已置顶", false, count));
    }
    if !branch.pinned && branches[..idx].iter().all(|item| item.pinned) {
        let count = branches.iter().filter(|item| !item.pinned).count();
        return Some(("其他项目", true, count));
    }
    None
}

#[derive(Clone)]
struct ProjectAgent {
    id: u64,
    agent: Option<Agent>,
    name: Option<String>,
    can_rename: bool,
    status: Option<Status>,
    from: Option<u64>,
    generation: Option<u32>,
    review_from: Option<u64>,
    account: Option<SessionAccount>,
}

impl ProjectAgent {
    fn title(&self) -> String {
        session_title(self.agent, self.id, self.name.as_deref())
    }

    fn matches(&self, query: &str) -> bool {
        if let Some(id) = query.strip_prefix('#') {
            return id.parse::<u64>() == Ok(self.id);
        }
        self.name
            .as_ref()
            .is_some_and(|name| name.to_lowercase().contains(query))
            || self
                .agent
                .map_or("PowerShell", Agent::label)
                .to_lowercase()
                .contains(query)
            || self.id.to_string() == query
    }
}

// Only a session hit should reveal a collapsed branch. A project path hit
// (including an inherited parent directory) keeps the user's disclosure state.
fn branch_expanded(state: &State, index: usize, agents: &[ProjectAgent]) -> bool {
    if state.project_expanded(index) {
        return true;
    }
    let query = state.project_filter.text.trim().to_lowercase();
    !query.is_empty() && agents.iter().any(|node| node.matches(&query))
}

fn order_project_agents(agents: &[ProjectAgent]) -> Vec<ProjectAgent> {
    if agents.len() <= 1 {
        return agents.to_vec();
    }
    let mut by_id = HashMap::with_capacity(agents.len());
    let mut ids = Vec::with_capacity(agents.len());
    for agent in agents {
        if by_id.insert(agent.id, agent).is_none() {
            ids.push(agent.id);
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));

    let mut children: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut subtree_max: HashMap<u64, u64> = ids.iter().map(|&id| (id, id)).collect();
    let mut roots = Vec::new();
    for &id in &ids {
        let agent = by_id[&id];
        // A child always has a newer terminal ID. An invisible parent leaves a root.
        if let Some(parent) = agent
            .from
            .filter(|parent| *parent < id && by_id.contains_key(parent))
        {
            children.entry(parent).or_default().push(id);
            let child_max = subtree_max[&id];
            let parent_max = subtree_max.entry(parent).or_insert(parent);
            *parent_max = (*parent_max).max(child_max);
        } else {
            roots.push(id);
        }
    }

    let desc_by_latest =
        |a: &u64, b: &u64| subtree_max[b].cmp(&subtree_max[a]).then_with(|| b.cmp(a));
    roots.sort_unstable_by(desc_by_latest);
    for branch in children.values_mut() {
        branch.sort_unstable_by(desc_by_latest);
    }

    let mut stack = roots
        .into_iter()
        .rev()
        .map(|id| (id, false))
        .collect::<Vec<_>>();
    let mut ordered = Vec::with_capacity(ids.len());
    while let Some((id, visited)) = stack.pop() {
        if !visited && let Some(branch) = children.remove(&id) {
            stack.push((id, true));
            stack.extend(branch.into_iter().rev().map(|child| (child, false)));
        } else {
            ordered.push(by_id[&id].clone());
        }
    }
    ordered
}

enum SidebarLayoutEntry<'a> {
    GroupHeader { has_gap: bool },
    Branch(&'a SidebarBranchMetrics),
}

fn compute_sidebar_layout_entries(
    entries: &[SidebarLayoutEntry<'_>],
    selected_project: Option<usize>,
    active_agent: Option<u64>,
    list_width: f32,
) -> (Option<SidebarPillTarget>, Option<SidebarBorderBeamTarget>) {
    let mut cursor_y = 0.0;
    let mut pill = None;
    let mut beam = None;
    for entry in entries {
        match entry {
            SidebarLayoutEntry::GroupHeader { has_gap } => {
                if *has_gap {
                    cursor_y += GROUP_SECTION_GAP;
                }
                cursor_y += GROUP_HEADER_HEIGHT;
            }
            SidebarLayoutEntry::Branch(branch) => {
                let show_agents = branch.expanded && !branch.agents.is_empty();
                let agents_height = if show_agents {
                    let count = branch.agents.len() as f32;
                    count * AGENT_ROW_HEIGHT + (count - 1.0) * AGENT_ROW_GAP + PROJECT_EXPANDED_PB
                } else {
                    0.0
                };
                let card_h = PROJECT_ROW_HEIGHT + agents_height;
                if selected_project == Some(branch.project_index) {
                    let has_working = branch
                        .agents
                        .iter()
                        .any(|&(_, status)| status == Status::Working);
                    if should_show_project_border_beam(true, branch.expanded, has_working) {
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
                        let y = cursor_y
                            + PROJECT_ROW_HEIGHT
                            + pos as f32 * (AGENT_ROW_HEIGHT + AGENT_ROW_GAP);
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
        }
    }
    (pill, beam)
}

#[cfg(test)]
fn compute_sidebar_layout(
    branches: &[SidebarBranchMetrics],
    selected_project: Option<usize>,
    active_agent: Option<u64>,
    list_width: f32,
) -> (Option<SidebarPillTarget>, Option<SidebarBorderBeamTarget>) {
    let mut entries = Vec::with_capacity(branches.len() + 2);
    for (idx, branch) in branches.iter().enumerate() {
        if let Some((_, has_gap, _)) = sidebar_group_header_before(branches, idx) {
            entries.push(SidebarLayoutEntry::GroupHeader { has_gap });
        }
        entries.push(SidebarLayoutEntry::Branch(branch));
    }
    compute_sidebar_layout_entries(&entries, selected_project, active_agent, list_width)
}

fn sidebar_glass_pill(target: SidebarPillTarget) -> El {
    let _ = target.blocked;
    let (tint, top_sheen, bottom_sheen, rim_top, rim_bottom, inner_glow) = (
        color_alpha(ACCENT, 0.055),
        color_alpha(0xe6fafa, 0.035),
        color_alpha(ACCENT, 0.014),
        color_alpha(ACCENT_BRIGHT, 0.34),
        color_alpha(ACCENT_LINE, 0.22),
        color_alpha(0xffffff, 0.045),
    );
    el().key("sidebar-glass-pill")
        .a11y_hidden()
        .paint_order(-1)
        .absolute(target.x, target.y)
        .size(target.w, target.h)
        .radius(target.radius)
        .continuous_corners()
        .backdrop_blur(10.0)
        .fill(tint)
        .gradient(top_sheen, bottom_sheen)
        .border_gradient(1.0, rim_top, rim_bottom)
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 4.0,
            spread: 0.0,
            color: inner_glow,
            inset: true,
        })
        .shadow(3.0, 10.0, color_alpha(0x000000, 0.34))
        .motion(LIQUID_LEAD)
        .lead(LIQUID_LEAD, LIQUID_TRAIL)
        .motion_intent(MotionIntent::OVERSHOOT)
}

fn should_show_project_border_beam(
    selected: bool,
    expanded: bool,
    has_working_agent: bool,
) -> bool {
    selected && expanded && has_working_agent
}

fn project_border_beam(target: SidebarBorderBeamTarget) -> El {
    let card_w = target.w.max(0.0);
    let card_h = target.h.max(0.0);
    let inner_w = (card_w - BORDER_BEAM_WIDTH * 2.0).max(0.0);
    let inner_h = (card_h - BORDER_BEAM_WIDTH * 2.0).max(0.0);
    let inner_radius = (PROJECT_PILL_RADIUS - BORDER_BEAM_WIDTH).max(0.0);
    let diameter = card_w.hypot(card_h) + 24.0;
    let offset_x = (card_w - diameter) * 0.5;
    let offset_y = (card_h - diameter) * 0.5;
    // Rune applies `LoopSpec::rotation` to the element's own quad, not child subtrees, so each
    // opposing beam carries its own radial gradient and synchronized rotation loop.
    let primary_rotor = el()
        .key(format!("project-border-beam-rotor-{}", target.index))
        .a11y_hidden()
        .absolute(offset_x, offset_y)
        .size(diameter, diameter)
        .radial_gradient(
            [0.74, 0.5],
            [diameter * 0.36, diameter * 0.11],
            [
                (0.0, color_alpha(0xffffff, 1.0)),
                (0.26, color_alpha(0x8ef7ff, 0.98)),
                (0.58, color_alpha(0x5aa8ff, 0.76)),
                (1.0, Color::TRANSPARENT),
            ],
        )
        .looping(LoopSpec::rotation(BORDER_BEAM_PERIOD_SECS));
    let secondary_rotor = el()
        .key(format!("project-border-beam-rotor-opp-{}", target.index))
        .a11y_hidden()
        .absolute(offset_x, offset_y)
        .size(diameter, diameter)
        .radial_gradient(
            [0.26, 0.5],
            [diameter * 0.34, diameter * 0.10],
            [
                (0.0, color_alpha(0xe8fdff, 0.98)),
                (0.30, color_alpha(ACCENT_BRIGHT, 0.88)),
                (0.62, color_alpha(WORKING, 0.52)),
                (1.0, Color::TRANSPARENT),
            ],
        )
        .looping(LoopSpec::rotation(BORDER_BEAM_PERIOD_SECS));
    el().key(format!("project-border-beam-{}", target.index))
        .a11y_hidden()
        .paint_order(-2)
        .absolute(0.0, target.y)
        .size(card_w, card_h)
        .radius(PROJECT_PILL_RADIUS)
        .continuous_corners()
        .clip_rounded(PROJECT_PILL_RADIUS)
        .fill(color_alpha(WORKING, 0.08))
        .shadow(0.0, 10.0, color_alpha(WORKING, 0.16))
        .child(primary_rotor)
        .child(secondary_rotor)
        .child(
            el().key(format!("project-border-beam-inner-{}", target.index))
                .a11y_hidden()
                .absolute(BORDER_BEAM_WIDTH, BORDER_BEAM_WIDTH)
                .size(inner_w, inner_h)
                .radius(inner_radius)
                .continuous_corners()
                .fill(color(0x14161b))
                .gradient(color_alpha(0xffffff, 0.02), Color::TRANSPARENT),
        )
}

fn sidebar_group_header(
    title: &str,
    count: usize,
    has_gap: bool,
    collapsible: Option<(bool, bool)>,
) -> El {
    let header = if let Some((is_pinned, collapsed)) = collapsible {
        let key = if is_pinned {
            "sidebar-group-pinned"
        } else {
            "sidebar-group-other"
        };
        row()
            .key(key)
            .role("button")
            .label(format!("{title}（{count}）"))
            .expanded(!collapsed)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(GROUP_HEADER_HEIGHT)
            .px(6.0)
            .radius(5.0)
            .center_y()
            .justify_between()
            .hover(color_alpha(0xffffff, 0.035))
            .child(
                row()
                    .gap(4.0)
                    .center_y()
                    .child(
                        icon(&PROJECT_DISCLOSURE_CHEVRON, 10.0)
                            .color(color(SUBTLE))
                            .rotate(if collapsed { 0.0 } else { FRAC_PI_2 })
                            .motion(DISCLOSURE_SPRING)
                            .a11y_hidden(),
                    )
                    .child(label(title, 10.5, 600.0, SUBTLE)),
            )
            .child(
                text(count.to_string())
                    .font(TextStyle::new(10.5, 500.0).mono())
                    .color(color(SUBTLE)),
            )
            .on_press(move |state: &mut State| state.toggle_sidebar_group_collapsed(is_pinned))
    } else {
        row()
            .w_full()
            .h(GROUP_HEADER_HEIGHT)
            .px(6.0)
            .center_y()
            .justify_between()
            .child(label(title, 10.5, 600.0, SUBTLE))
            .child(
                text(count.to_string())
                    .font(TextStyle::new(10.5, 500.0).mono())
                    .color(color(SUBTLE)),
            )
    };
    if has_gap {
        col()
            .w_full()
            .child(el().h(GROUP_SECTION_GAP).a11y_hidden())
            .child(header)
    } else {
        header
    }
}

fn sidebar(
    state: &State,
    width: f32,
    pending: usize,
    pending_index: usize,
    blocked: Option<&Session>,
    waiting: &[&Session],
) -> El {
    let filter = state.project_filter.text.trim().to_lowercase();
    let mut agents = vec![Vec::new(); state.catalog.projects.len()];
    for session in &state.sessions {
        let delivered = !state.handover_target_pending(session.id);
        let Some(branch) = agents.get_mut(session.project) else {
            continue;
        };
        branch.push(ProjectAgent {
            id: session.id,
            agent: session_agent(session),
            name: session.title().map(str::to_owned),
            can_rename: session.agent.is_some() || session.custom_name.is_some(),
            status: session_status(session),
            from: session.handover_from.filter(|_| delivered),
            generation: session.handover_generation.filter(|_| delivered),
            review_from: session.review_from.filter(|_| delivered),
            account: session.account(),
        });
    }
    for branch in &mut agents {
        if branch.len() > 1 {
            *branch = order_project_agents(branch);
        }
    }
    let active_project_count = agents.iter().filter(|branch| !branch.is_empty()).count();
    let active_agent = state
        .selected_session()
        .filter(|_| state.section == Section::Terminal)
        .map(|session| session.id);
    let mut first_match = None;
    let visible_projects = state
        .sidebar_ordered_projects()
        .into_iter()
        .filter(|&(index, project)| {
            let branch = agents.get_mut(index);
            if state.sidebar_active_only && branch.as_ref().is_none_or(|branch| branch.is_empty()) {
                return false;
            }
            let project_matches = filter.is_empty()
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
                    .contains(&filter);
            if let Some(branch) = branch {
                if !project_matches {
                    branch.retain(|node| node.matches(&filter));
                }
                if !filter.is_empty() && first_match.is_none() {
                    first_match = branch
                        .iter()
                        .find(|node| node.matches(&filter))
                        .map(|node| node.id);
                }
                project_matches || !branch.is_empty()
            } else {
                project_matches
            }
        })
        .collect::<Vec<_>>();
    let first_project = visible_projects.first().map(|(index, _)| *index);
    let inset = if width < 320.0 { 11.0 } else { 14.0 };
    let list_width = state
        .sidebar_list_width
        .unwrap_or((width - inset * 2.0).max(0.0));
    let compact_status = list_width < SIDEBAR_COMPACT_STATUS_WIDTH;
    let metrics = visible_projects
        .iter()
        .map(|&(index, project)| {
            let branch: &[ProjectAgent] = agents.get(index).map_or(&[], Vec::as_slice);
            SidebarBranchMetrics {
                project_index: index,
                pinned: project.pinned,
                expanded: branch_expanded(state, index, branch),
                agents: branch
                    .iter()
                    .map(|agent| (agent.id, agent.status.unwrap_or(Status::Ready)))
                    .collect(),
            }
        })
        .collect::<Vec<_>>();

    enum SidebarRenderItem {
        Header {
            title: &'static str,
            count: usize,
            has_gap: bool,
            collapsible: Option<(bool, bool)>,
        },
        Branch(usize),
    }

    let mut render_items = Vec::with_capacity(visible_projects.len() + 2);
    if !visible_projects.is_empty() {
        match state.sidebar_sort {
            SidebarSort::RecentActive => {
                render_items.push(SidebarRenderItem::Header {
                    title: "按最近活跃",
                    count: visible_projects.len(),
                    has_gap: false,
                    collapsible: None,
                });
                for idx in 0..visible_projects.len() {
                    render_items.push(SidebarRenderItem::Branch(idx));
                }
            }
            SidebarSort::PinnedFirst => {
                let pinned_indices: Vec<usize> = metrics
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| m.pinned)
                    .map(|(idx, _)| idx)
                    .collect();
                let other_indices: Vec<usize> = metrics
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !m.pinned)
                    .map(|(idx, _)| idx)
                    .collect();
                if pinned_indices.is_empty() {
                    for idx in other_indices {
                        render_items.push(SidebarRenderItem::Branch(idx));
                    }
                } else {
                    let pinned_collapsed = state.sidebar_pinned_collapsed && filter.is_empty();
                    render_items.push(SidebarRenderItem::Header {
                        title: "已置顶",
                        count: pinned_indices.len(),
                        has_gap: false,
                        collapsible: filter.is_empty().then_some((true, pinned_collapsed)),
                    });
                    if !pinned_collapsed {
                        for idx in pinned_indices {
                            render_items.push(SidebarRenderItem::Branch(idx));
                        }
                    }
                    if !other_indices.is_empty() {
                        let other_collapsed = state.sidebar_other_collapsed && filter.is_empty();
                        render_items.push(SidebarRenderItem::Header {
                            title: "其他项目",
                            count: other_indices.len(),
                            has_gap: true,
                            collapsible: filter.is_empty().then_some((false, other_collapsed)),
                        });
                        if !other_collapsed {
                            for idx in other_indices {
                                render_items.push(SidebarRenderItem::Branch(idx));
                            }
                        }
                    }
                }
            }
        }
    }

    let layout_entries: Vec<SidebarLayoutEntry<'_>> = render_items
        .iter()
        .map(|item| match *item {
            SidebarRenderItem::Header { has_gap, .. } => {
                SidebarLayoutEntry::GroupHeader { has_gap }
            }
            SidebarRenderItem::Branch(idx) => SidebarLayoutEntry::Branch(&metrics[idx]),
        })
        .collect();
    let (pill_target, border_beam) =
        compute_sidebar_layout_entries(&layout_entries, state.project, active_agent, list_width);

    let mut projects = Vec::with_capacity(render_items.len());
    for item in render_items {
        match item {
            SidebarRenderItem::Header {
                title,
                count,
                has_gap,
                collapsible,
            } => projects.push(sidebar_group_header(title, count, has_gap, collapsible)),
            SidebarRenderItem::Branch(idx) => {
                let (index, project) = visible_projects[idx];
                let expanded = metrics.get(idx).is_some_and(|metric| metric.expanded);
                let branch: &[ProjectAgent] = agents.get(index).map_or(&[], Vec::as_slice);
                let agent_has_pill = state.project == Some(index)
                    && expanded
                    && active_agent
                        .is_some_and(|active_id| branch.iter().any(|agent| agent.id == active_id));
                projects.push(project_branch(
                    state,
                    index,
                    project,
                    branch,
                    active_agent,
                    state.project == Some(index) && !agent_has_pill,
                    compact_status,
                ));
            }
        }
    }
    let list = if projects.is_empty() && !filter.is_empty() {
        col()
            .py(18.0)
            .center()
            .gap(10.0)
            .child(label("没有匹配的项目或会话", 12.0, 450.0, MUTED))
            .child(button("clear-search", "清除搜索", false, |s, tx| {
                s.project_filter = Default::default();
                s.project_filter.focused = true;
                tx.focus("project-search", true);
            }))
    } else if projects.is_empty() && state.sidebar_active_only {
        col()
            .py(18.0)
            .center()
            .gap(10.0)
            .child(label("当前没有活跃会话", 12.0, 450.0, MUTED))
            .child(button(
                "clear-active-filter",
                "显示全部项目",
                false,
                |s, _| s.set_sidebar_active_only(false),
            ))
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
            .children(border_beam.map(project_border_beam))
            .children(pill_target.map(sidebar_glass_pill))
            .children(projects)
    };
    let sort_label = match state.sidebar_sort {
        SidebarSort::PinnedFirst => "置顶优先",
        SidebarSort::RecentActive => "最近活跃",
    };
    col()
        .key("sidebar")
        .w(width)
        .min_w(width)
        .h_full()
        .pt(12.0)
        .gap(8.0)
        .fill(color(SIDEBAR))
        .child(
            row()
                .key("sidebar-header")
                .w_full()
                .px(inset)
                .justify_between()
                .center_y()
                .gap(6.0)
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(label("项目", 13.0, 620.0, FOREGROUND))
                        .child(count_chip(
                            state.catalog.projects.len().to_string(),
                            false,
                            500.0,
                        )),
                )
                .child(
                    row()
                        .gap(5.0)
                        .center_y()
                        .child(
                            row()
                                .key("add-project-menu")
                                .role("button")
                                .label("添加项目")
                                .help("选择已有项目目录或在当前目录新建终端")
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .h(25.0)
                                .px(8.0)
                                .gap(4.0)
                                .center_y()
                                .radius(6.0)
                                .continuous_corners()
                                .fill(color_alpha(ACCENT, 0.065))
                                .hover(color_alpha(ACCENT, 0.115))
                                .border(1.0, color_alpha(ACCENT, 0.32))
                                .disabled(state.catalog_busy)
                                .child(label("＋ 添加", 12.0, 400.0, ACCENT_BRIGHT))
                                .child(
                                    icon(&CHEVRON_DOWN_ICON, 11.0)
                                        .color(color_alpha(ACCENT_BRIGHT, 0.85))
                                        .a11y_hidden(),
                                )
                                .on_press_tx(|state: &mut State, tx| {
                                    if state.catalog_busy {
                                        return;
                                    }
                                    let menu = PopupMenu::new()
                                        .item(PopupItem::new("add-project", "选择已有目录…"))
                                        .item(PopupItem::new("new-project", "在当前目录开终端"));
                                    tx.popup_menu(
                                        menu,
                                        "add-project-menu",
                                        |s: &mut State, picked, tx| match picked {
                                            Some("add-project") => s.choose_folder(tx),
                                            Some("new-project") => s.new_project(),
                                            _ => {}
                                        },
                                    );
                                }),
                        )
                        .child(
                            el().key("sidebar-collapse-toggle")
                                .role("button")
                                .label("收起项目树")
                                .help("收起项目树为图标窄轨")
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .size(25.0, 25.0)
                                .center()
                                .radius(6.0)
                                .continuous_corners()
                                .hover(color(HOVER))
                                .child(
                                    icon(&PANEL_LEFT_CLOSE_ICON, 16.0)
                                        .color(color(SECONDARY))
                                        .a11y_hidden(),
                                )
                                .on_press(State::toggle_sidebar_collapsed),
                        ),
                ),
        )
        .child(
            col()
                .w_full()
                .px(inset)
                .gap(7.0)
                .child(
                    row()
                        .w_full()
                        .h(30.0)
                        .px(9.0)
                        .gap(7.0)
                        .center_y()
                        .radius(7.0)
                        .continuous_corners()
                        .fill(color(CANVAS))
                        .border(1.0, color(LINE))
                        .child(
                            el().size(14.0, 14.0)
                                .a11y_hidden()
                                .child(
                                    el().size(9.0, 9.0)
                                        .absolute(1.0, 1.0)
                                        .radius(4.5)
                                        .border(1.25, color(SUBTLE)),
                                )
                                .child(
                                    canvas(Shape::new().stroke(
                                        [[8.5, 8.5], [12.0, 12.0]],
                                        1.25,
                                        color(SUBTLE),
                                    ))
                                    .size(14.0, 14.0)
                                    .absolute(0.0, 0.0),
                                ),
                        )
                        .child(
                            text_input(&state.project_filter, TextStyle::new(12.0, 400.0))
                                .key("project-search")
                                .label("搜索项目或会话")
                                .grow(1.0)
                                .min_w(0.0)
                                .py(3.0)
                                .color(color(FOREGROUND))
                                .placeholder("搜索项目或会话", color(MUTED))
                                .help(
                                    "搜索项目、目录、Agent、会话名或 #编号。终端聚焦时用 Ctrl+Shift+K。",
                                )
                                .on_edit(|state: &mut State| &mut state.project_filter)
                                .on_submit(move |s: &mut State, tx| {
                                    if let Some(id) = first_match {
                                        s.select_session(id, tx);
                                    } else if let Some(project) = first_project {
                                        s.project_filter = Default::default();
                                        s.select_project(project, tx);
                                        if s.section != Section::Terminal
                                            || s.selected_session().is_none()
                                        {
                                            tx.blur();
                                        }
                                    }
                                })
                                .on_input_key(|s: &mut State, event, tx| {
                                    if event.key != rune::Key::Escape {
                                        return false;
                                    }
                                    s.project_filter = Default::default();
                                    if let Some(session) = s
                                        .selected_session()
                                        .filter(|_| s.section == Section::Terminal)
                                    {
                                        tx.focus_when_shown(
                                            crate::terminal_view::terminal_key(session.id),
                                            false,
                                        );
                                    } else {
                                        tx.blur();
                                    }
                                    true
                                }),
                        )
                        .children(if !filter.is_empty() {
                            Some(
                                button("reset-project-search", "×", false, |s, tx| {
                                    s.project_filter = Default::default();
                                    s.project_filter.focused = true;
                                    tx.focus("project-search", true);
                                })
                                .h(20.0)
                                .px(5.0)
                                .label("清除搜索"),
                            )
                        } else if !state.project_filter.focused {
                            let shortcut = if active_agent.is_some() {
                                "Ctrl+Shift+K"
                            } else {
                                "Ctrl+K"
                            };
                            Some(
                                row()
                                    .h(17.0)
                                    .px(5.0)
                                    .center()
                                    .radius(4.0)
                                    .fill(color(RAISED))
                                    .child(label(shortcut, 10.5, 430.0, MUTED))
                                    .a11y_hidden(),
                            )
                        } else {
                            None
                        }),
                )
                .child(
                    row()
                        .key("sidebar-controls")
                        .w_full()
                        .center_y()
                        .justify_between()
                        .gap(6.0)
                        .child(
                            row()
                                .padding(2.0)
                                .gap(2.0)
                                .center_y()
                                .radius(6.0)
                                .continuous_corners()
                                .fill(color(CANVAS))
                                .border(1.0, color(LINE))
                                .child(
                                    row()
                                        .key("sidebar-filter-all")
                                        .role("button")
                                        .label("显示全部项目")
                                        .focusable(true)
                                        .cursor(Cursor::Pointer)
                                        .h(20.0)
                                        .px(7.0)
                                        .center()
                                        .radius(4.0)
                                        .fill(if !state.sidebar_active_only {
                                            color(HOVER)
                                        } else {
                                            Color::TRANSPARENT
                                        })
                                        .hover(if !state.sidebar_active_only {
                                            color(HOVER)
                                        } else {
                                            color_alpha(0xffffff, 0.04)
                                        })
                                        .child(label(
                                            "全部",
                                            11.0,
                                            if !state.sidebar_active_only {
                                                560.0
                                            } else {
                                                450.0
                                            },
                                            if !state.sidebar_active_only {
                                                FOREGROUND
                                            } else {
                                                MUTED
                                            },
                                        ))
                                        .on_press(|s: &mut State| {
                                            s.set_sidebar_active_only(false)
                                        }),
                                )
                                .child(
                                    row()
                                        .key("sidebar-filter-active")
                                        .role("button")
                                        .label(format!("仅显示活跃项目（{active_project_count}）"))
                                        .focusable(true)
                                        .cursor(Cursor::Pointer)
                                        .h(20.0)
                                        .px(7.0)
                                        .gap(4.0)
                                        .center()
                                        .radius(4.0)
                                        .fill(if state.sidebar_active_only {
                                            color(HOVER)
                                        } else {
                                            Color::TRANSPARENT
                                        })
                                        .hover(if state.sidebar_active_only {
                                            color(HOVER)
                                        } else {
                                            color_alpha(0xffffff, 0.04)
                                        })
                                        .child(label(
                                            "活跃",
                                            11.0,
                                            if state.sidebar_active_only {
                                                560.0
                                            } else {
                                                450.0
                                            },
                                            if state.sidebar_active_only {
                                                FOREGROUND
                                            } else {
                                                MUTED
                                            },
                                        ))
                                        .child(
                                            text(active_project_count.to_string())
                                                .font(TextStyle::new(10.5, 500.0).mono())
                                                .color(color(if active_project_count > 0 {
                                                    ACCENT_BRIGHT
                                                } else {
                                                    SUBTLE
                                                })),
                                        )
                                        .on_press(|s: &mut State| s.set_sidebar_active_only(true)),
                                ),
                        )
                        .child(
                            row()
                                .key("sidebar-sort-toggle")
                                .role("button")
                                .label(format!("切换项目排序（当前：{sort_label}）"))
                                .help("切换排序：置顶优先 / 最近活跃")
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .h(22.0)
                                .px(6.0)
                                .gap(4.0)
                                .center_y()
                                .radius(5.0)
                                .hover(color(HOVER))
                                .child(
                                    icon(&SORT_ARROWS_ICON, 11.5)
                                        .color(color(if state.sidebar_sort == SidebarSort::RecentActive {
                                            ACCENT_BRIGHT
                                        } else {
                                            MUTED
                                        }))
                                        .a11y_hidden(),
                                )
                                .child(label(
                                    sort_label,
                                    11.0,
                                    460.0,
                                    if state.sidebar_sort == SidebarSort::RecentActive {
                                        SECONDARY
                                    } else {
                                        MUTED
                                    },
                                ))
                                .on_press(State::toggle_sidebar_sort),
                        ),
                ),
        )
        .children(blocked.map(|session| {
            el().w_full()
                .px(inset)
                .child(attention(state, pending, pending_index, session, waiting))
        }))
        .child(
            col()
                .key("projects")
                .w_full()
                .px(inset)
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
        .child(
            row()
                .key("sidebar-footer")
                .w_full()
                .h(36.0)
                .px(inset)
                .center_y()
                .justify_between()
                .fill(color(0x0e1014))
                .border_sides([1.0, 0.0, 0.0, 0.0], color(LINE))
                .child(
                    row()
                        .key("open-settings")
                        .role("button")
                        .label("设置")
                        .help("设置 · 功能介绍与版本信息")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .h(26.0)
                        .px(7.0)
                        .gap(6.0)
                        .center_y()
                        .radius(6.0)
                        .hover(color(HOVER))
                        .child(icon(&SETTINGS, 14.5).color(color(MUTED)).a11y_hidden())
                        .child(label("设置与介绍", 11.5, 450.0, SECONDARY))
                        .on_press_tx(|state: &mut State, tx| {
                            state.settings_open = true;
                            tx.instant();
                        }),
                )
                .child(
                    row()
                        .h(18.0)
                        .px(6.0)
                        .center()
                        .radius(4.0)
                        .fill(color_alpha(ACCENT, 0.09))
                        .a11y_hidden()
                        .child(
                            text(concat!("v", env!("CARGO_PKG_VERSION")))
                                .font(TextStyle::new(10.0, 520.0).mono())
                                .color(color(ACCENT_BRIGHT)),
                        ),
                ),
        )
}

fn mini_agent_indicator(status: Option<Status>) -> El {
    match status {
        Some(Status::Blocked) => canvas(Shape::new().fill(
            [[3.5, 0.5], [6.5, 3.5], [3.5, 6.5], [0.5, 3.5]],
            color(CONFIRM),
        ))
        .size(7.0, 7.0)
        .a11y_hidden(),
        Some(Status::Working) => el()
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(color(WORKING))
            .cycle(rune::Cycle {
                period: 1.4,
                phase: 0.0,
                stops: &[(0.0, 0.35), (0.5, 1.0), (1.0, 0.35)],
                still: 1.0,
                fps: 18.0,
            })
            .a11y_hidden(),
        Some(Status::Done) => el()
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(color(MUTED))
            .a11y_hidden(),
        Some(Status::Ready) | None => el()
            .size(6.0, 6.0)
            .radius(3.0)
            .border(1.2, color(SUBTLE))
            .a11y_hidden(),
    }
}

fn sidebar_rail(state: &State, pending: usize) -> El {
    let active_agent = state
        .selected_session()
        .filter(|_| state.section == Section::Terminal)
        .map(|session| session.id);
    let target_project = state
        .project
        .or_else(|| (!state.catalog.projects.is_empty()).then_some(0));
    let mut grouped = vec![Vec::new(); state.catalog.projects.len()];
    for session in &state.sessions {
        let delivered = !state.handover_target_pending(session.id);
        let Some(branch) = grouped.get_mut(session.project) else {
            continue;
        };
        branch.push(ProjectAgent {
            id: session.id,
            agent: session_agent(session),
            name: session.title().map(str::to_owned),
            can_rename: session.agent.is_some() || session.custom_name.is_some(),
            status: session_status(session),
            from: session.handover_from.filter(|_| delivered),
            generation: session.handover_generation.filter(|_| delivered),
            review_from: session.review_from.filter(|_| delivered),
            account: session.account(),
        });
    }
    let mut rail_items = Vec::new();
    let mut prev_had_sessions = false;
    for (project_idx, project) in state.sidebar_ordered_projects() {
        let Some(slot) = grouped.get_mut(project_idx) else {
            continue;
        };
        let mut nodes = std::mem::take(slot);
        if nodes.is_empty() {
            continue;
        }
        if nodes.len() > 1 {
            nodes = order_project_agents(&nodes);
        }
        if prev_had_sessions {
            rail_items.push(
                row()
                    .w_full()
                    .center()
                    .a11y_hidden()
                    .child(el().w(20.0).h(1.0).fill(color(LINE))),
            );
        }
        prev_had_sessions = true;
        let project_name = project.name();
        for node in nodes {
            let id = node.id;
            let selected = active_agent == Some(id);
            let title = node.title();
            let can_rename = node.can_rename;
            let status = node.status;
            let tip = format!(
                "{project_name} / {title} · {}",
                session_status_label(status)
            );
            rail_items.push(
                el().key(format!("rail-session-{id}"))
                    .role("button")
                    .label(tip.clone())
                    .help(tip)
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(38.0, 38.0)
                    .center()
                    .radius(10.0)
                    .continuous_corners()
                    .fill(if selected {
                        color_alpha(ACCENT, 0.14)
                    } else {
                        color_alpha(0xffffff, 0.03)
                    })
                    .hover(if selected {
                        color_alpha(ACCENT, 0.20)
                    } else {
                        color(HOVER)
                    })
                    .border(
                        1.0,
                        if selected {
                            color_alpha(ACCENT_BRIGHT, 0.48)
                        } else {
                            color_alpha(0xffffff, 0.06)
                        },
                    )
                    .child(session_icon(state, node.agent, 20.0))
                    .child(
                        el().absolute(23.0, 23.0)
                            .size(14.0, 14.0)
                            .center()
                            .radius(7.0)
                            .fill(color(CANVAS))
                            .border(1.0, color(LINE))
                            .a11y_hidden()
                            .child(mini_agent_indicator(status)),
                    )
                    .on_press_tx(move |state: &mut State, tx| state.select_session(id, tx))
                    .on_secondary_press(move |state: &mut State, press, tx| {
                        tx.popup_menu(
                            agent_menu(state.can_handover_session(id), can_rename),
                            press,
                            move |state: &mut State, picked, tx| match picked {
                                Some("rename-agent") => state.open_terminal_rename(id, tx),
                                Some("review-agent") => state.open_review_dialog(id),
                                Some("handover-agent") => state.open_handover_dialog(id),
                                Some("close-agent") => {
                                    state.ask_close(id);
                                    tx.instant();
                                }
                                _ => {}
                            },
                        );
                    }),
            );
        }
    }
    col()
        .key("sidebar-rail")
        .w(SIDEBAR_RAIL_WIDTH)
        .min_w(SIDEBAR_RAIL_WIDTH)
        .h_full()
        .px(10.0)
        .py(10.0)
        .gap(8.0)
        .fill(color(SIDEBAR))
        .border_sides([0.0, 1.0, 0.0, 0.0], color(LINE))
        .child(
            el().key("sidebar-expand-toggle")
                .role("button")
                .label("展开项目树")
                .help("展开项目树")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(38.0, 38.0)
                .center()
                .radius(10.0)
                .continuous_corners()
                .hover(color(HOVER))
                .child(
                    icon(&PANEL_LEFT_OPEN_ICON, 17.0)
                        .color(color(SECONDARY))
                        .a11y_hidden(),
                )
                .on_press(State::toggle_sidebar_collapsed),
        )
        .child(
            el().key("rail-pending-queue")
                .role("button")
                .label(if pending > 0 {
                    format!("待确认会话（{pending}）")
                } else {
                    "待确认会话".into()
                })
                .help("查看全部待确认会话")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(38.0, 38.0)
                .center()
                .radius(10.0)
                .continuous_corners()
                .fill(if pending > 0 {
                    color_alpha(CONFIRM, 0.12)
                } else {
                    Color::TRANSPARENT
                })
                .hover(if pending > 0 {
                    color_alpha(CONFIRM, 0.20)
                } else {
                    color(HOVER)
                })
                .border(
                    1.0,
                    if pending > 0 {
                        color_alpha(CONFIRM, 0.40)
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .child(
                    icon(&PENDING_INBOX_ICON, 18.0)
                        .color(color(if pending > 0 { CONFIRM } else { SUBTLE }))
                        .a11y_hidden(),
                )
                .children((pending > 0).then(|| {
                    el().absolute(22.0, 2.0)
                        .min_w(14.0)
                        .h(14.0)
                        .px(3.0)
                        .center()
                        .radius(7.0)
                        .fill(color(CONFIRM))
                        .a11y_hidden()
                        .child(
                            text(pending.to_string())
                                .font(TextStyle::new(9.5, 700.0).mono())
                                .color(color(0x1f1408)),
                        )
                }))
                .on_press(State::open_pending_queue),
        )
        .child(
            row()
                .w_full()
                .center()
                .a11y_hidden()
                .child(el().w(26.0).h(1.0).fill(color(LINE))),
        )
        .child(
            col()
                .key("rail-sessions")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(7.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(rail_items)
                .child(
                    el().key("rail-new-terminal")
                        .role("button")
                        .label("新建终端")
                        .help("在当前项目新建终端")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(38.0, 38.0)
                        .center()
                        .radius(10.0)
                        .continuous_corners()
                        .fill(Color::TRANSPARENT)
                        .hover(color(HOVER))
                        .border(1.0, color(LINE))
                        .disabled(state.catalog_busy || target_project.is_none())
                        .child(label("＋", 15.0, 500.0, MUTED).a11y_hidden())
                        .on_press(move |state: &mut State| {
                            if let Some(project) = target_project {
                                state.open_terminal_launcher_at(project, "rail-new-terminal");
                            }
                        }),
                ),
        )
        .child(
            el().key("open-settings")
                .role("button")
                .label("设置")
                .help("设置 · 功能介绍与版本信息")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(38.0, 38.0)
                .center()
                .radius(10.0)
                .continuous_corners()
                .hover(color(HOVER))
                .child(icon(&SETTINGS, 17.0).color(color(SECONDARY)).a11y_hidden())
                .on_press_tx(|state: &mut State, tx| {
                    state.settings_open = true;
                    tx.instant();
                }),
        )
}

fn project_branch(
    state: &State,
    index: usize,
    project: &Project,
    agents: &[ProjectAgent],
    active_agent: Option<u64>,
    pill_on_header: bool,
    compact_status: bool,
) -> El {
    let selected = state.project == Some(index);
    let expanded = branch_expanded(state, index, agents);
    let has_working = agents
        .iter()
        .any(|agent| agent.status == Some(Status::Working));
    let has_blocked = agents
        .iter()
        .any(|agent| agent.status == Some(Status::Blocked));
    let show_border_beam = should_show_project_border_beam(selected, expanded, has_working);
    let launcher_open = state
        .terminal_launcher
        .as_ref()
        .is_some_and(|launcher| launcher.project == index);
    let directory = project.path.display().to_string();
    let heading_tip = format!("{}\n{}", project.name(), directory);
    let heading = row()
        .key(format!("project-{index}"))
        .role("button")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .center_y()
        .help(heading_tip)
        .child(
            label(
                project.name(),
                13.0,
                if selected { 620.0 } else { 480.0 },
                if selected { FOREGROUND } else { SECONDARY },
            )
            .min_w(0.0)
            .truncate(),
        )
        .on_press_tx(move |state: &mut State, tx| state.select_project(index, tx));
    let disclosure = if agents.is_empty() {
        el().w(20.0).a11y_hidden()
    } else {
        let accessible = if expanded {
            "收起会话"
        } else {
            "展开会话"
        };
        el().key(format!("project-toggle-{index}"))
            .role("button")
            .label(accessible)
            .expanded(expanded)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .size(20.0, 22.0)
            .center()
            .radius(5.0)
            .hover(color_alpha(0xffffff, 0.06))
            .child(
                icon(&PROJECT_DISCLOSURE_CHEVRON, 12.0)
                    .key(format!("project-toggle-icon-{index}"))
                    .color(if selected && expanded {
                        color(ACCENT_BRIGHT)
                    } else if expanded {
                        color(MUTED)
                    } else {
                        color(SUBTLE)
                    })
                    .rotate(if expanded { FRAC_PI_2 } else { 0.0 })
                    .motion(DISCLOSURE_SPRING)
                    .a11y_hidden(),
            )
            .on_press(move |state: &mut State| {
                if expanded && !state.project_filter.text.trim().is_empty() {
                    state.project_filter = Default::default();
                }
                if expanded == state.project_expanded(index) {
                    state.toggle_project(index);
                }
            })
    };
    let folder_open = expanded && !agents.is_empty();
    let folder_color = if selected {
        color(ACCENT_BRIGHT)
    } else if has_blocked {
        color(CONFIRM)
    } else if has_working {
        color(WORKING)
    } else {
        color(0x7d8594)
    };
    let folder_icon = icon(
        if folder_open {
            &PROJECT_FOLDER_OPEN
        } else {
            &PROJECT_FOLDER_CLOSED
        },
        15.0,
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
                .px(if compact_status { 3.0 } else { 6.0 })
                .gap(if compact_status { 3.0 } else { 6.0 })
                .center_y()
                .hover_group()
                .radius(PROJECT_PILL_RADIUS)
                .continuous_corners()
                .hover(if pill_on_header || show_border_beam {
                    color_alpha(0xffffff, 0.03)
                } else {
                    color_alpha(0xffffff, 0.045)
                })
                .on_secondary_press(move |state: &mut State, press, tx| {
                    if state.catalog_busy {
                        return;
                    }
                    let Some(project) = state.catalog.projects.get(index) else {
                        return;
                    };
                    let pinned = project.pinned;
                    let menu = PopupMenu::new()
                        .item(PopupItem::new("new-terminal", "新建终端…"))
                        .separator()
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
                            Some("new-terminal") => state.open_terminal_launcher(index),
                            Some("pin") => state.set_project_pinned(index, !pinned),
                            Some("close-project") => state.ask_close_project(index),
                            _ => {}
                        },
                    );
                })
                .child(disclosure)
                .child(folder_icon)
                .child(heading)
                .children(
                    (!agents.is_empty() && (!compact_status || !expanded)).then(|| {
                        let waiting = agents
                            .iter()
                            .filter(|agent| agent.status == Some(Status::Blocked))
                            .count();
                        let meta = if !expanded && waiting > 0 {
                            row()
                                .h(18.0)
                                .px(5.0)
                                .center()
                                .radius(4.0)
                                .fill(color_alpha(CONFIRM, 0.12))
                                .border(1.0, color_alpha(CONFIRM, 0.28))
                                .child(label(format!("{waiting} 待确认"), 10.5, 600.0, CONFIRM))
                        } else {
                            let (tone, fill, border) = if has_working {
                                (
                                    WORKING,
                                    color_alpha(WORKING, 0.10),
                                    color_alpha(WORKING, 0.24),
                                )
                            } else if has_blocked {
                                (
                                    CONFIRM,
                                    color_alpha(CONFIRM, 0.10),
                                    color_alpha(CONFIRM, 0.24),
                                )
                            } else {
                                (SUBTLE, color(RAISED), Color::TRANSPARENT)
                            };
                            row()
                                .h(17.0)
                                .px(5.0)
                                .center()
                                .radius(4.0)
                                .fill(fill)
                                .border(1.0, border)
                                .child(
                                    text(agents.len().to_string())
                                        .font(TextStyle::new(10.5, 480.0).mono())
                                        .color(color(tone)),
                                )
                        };
                        meta.group_opacity(if launcher_open { 0.0 } else { 1.0 }, 0.0)
                    }),
                )
                .child({
                    let pinned = project.pinned;
                    let add_btn = button(
                        format!("new-terminal-{index}"),
                        "＋",
                        false,
                        move |state, _| {
                            state.open_terminal_launcher(index);
                        },
                    )
                    .h(PROJECT_ADD_BTN_HEIGHT)
                    .px(6.0)
                    .radius(5.0)
                    .fill(Color::TRANSPARENT)
                    .hover(color_alpha(0xffffff, 0.10))
                    .border(0.0, Color::TRANSPARENT)
                    .help("新建终端（选择 Agent CLI 或 PowerShell）")
                    .label(format!("在 {} 新建终端", project.name()))
                    .disabled(state.catalog_busy);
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
                        .size(24.0, 24.0)
                        .center()
                        .radius(5.0)
                        .continuous_corners()
                        .hover(if pinned {
                            color_alpha(ACCENT, 0.14)
                        } else {
                            color_alpha(0xffffff, 0.08)
                        })
                        .disabled(state.catalog_busy)
                        .child(
                            icon(
                                if pinned {
                                    &PROJECT_PIN_FILLED
                                } else {
                                    &PROJECT_PIN_OUTLINE
                                },
                                13.0,
                            )
                            .key(format!("project-pin-icon-{index}"))
                            .color(if pinned {
                                color(ACCENT_BRIGHT)
                            } else {
                                color(MUTED)
                            })
                            .a11y_hidden(),
                        )
                        .on_press(move |state: &mut State| {
                            state.set_project_pinned(index, !pinned)
                        });
                    let actions_h = PROJECT_ADD_BTN_HEIGHT + 2.0;
                    row()
                        .key(format!("project-actions-{index}"))
                        .paint_order(2)
                        .pin(
                            None,
                            Some((PROJECT_ROW_HEIGHT - actions_h) * 0.5),
                            Some(4.0),
                            None,
                        )
                        .h(actions_h)
                        .px(2.0)
                        .gap(2.0)
                        .center_y()
                        .radius(6.0)
                        .continuous_corners()
                        .fill(color(HOVER))
                        .border(1.0, color(LINE_STRONG))
                        .group_opacity(if launcher_open { 1.0 } else { 0.0 }, 1.0)
                        .child(add_btn)
                        .child(pin_btn)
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
                    agent_node(
                        state,
                        agent,
                        agents,
                        active_agent == Some(agent.id),
                        compact_status,
                    )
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
        (ACCENT_LINE, 0.65)
    } else {
        (0x3a3f4b, 0.72)
    };
    let shape = Shape::new().stroke_path(&path, 1.15, LineCap::Round, color(tone));
    canvas(shape)
        .key(format!("project-agent-guides-{project_index}"))
        .a11y_hidden()
        .absolute(-TREE_GUIDE_TRUNK_X, -TREE_GUIDE_TOP_OVERLAP)
        .size(TREE_GUIDE_END_X + 2.5, last_mid_y + 4.0)
        .opacity(alpha)
}

fn allocate_handover_rail_lanes(links: &[(usize, usize)]) -> Vec<(usize, usize, usize)> {
    let mut non_adjacent = links
        .iter()
        .copied()
        .filter(|&(target, source)| source > target + 1)
        .collect::<Vec<_>>();
    // Shorter spans take inner lanes so longer spans wrap cleanly outside without crossing.
    non_adjacent.sort_unstable_by_key(|&(target, source)| (source - target, target, source));
    let mut lanes: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut assigned = Vec::with_capacity(non_adjacent.len());
    for (target, source) in non_adjacent {
        let lane = lanes
            .iter()
            .position(|spans| spans.iter().all(|&(t, s)| source <= t || s <= target))
            .unwrap_or_else(|| {
                lanes.push(Vec::new());
                lanes.len() - 1
            });
        lanes[lane].push((target, source));
        assigned.push((target, source, lane));
    }
    assigned
}

fn handover_rail_x(lane: usize) -> f32 {
    (9.5 - lane as f32 * 3.5).max(2.5)
}

fn project_handover_links(project: usize, agents: &[ProjectAgent]) -> Option<El> {
    let x = AGENT_ICON_CENTER_X;
    let half = AGENT_ICON_BOX * 0.5 + 1.0;
    let mut links = Vec::new();
    for (target, node) in agents.iter().enumerate() {
        let Some(source) = node
            .from
            .and_then(|parent| agents.iter().position(|a| a.id == parent))
        else {
            continue;
        };
        if source > target {
            links.push((target, source));
        }
    }
    if links.is_empty() {
        return None;
    }
    let mut path = Path::new();
    let mut dots = Path::new();
    for &(target, source) in &links {
        if source == target + 1 {
            let from = agent_mid_y(source) - half;
            let to = agent_mid_y(target) + half;
            let mid = (from + to) * 0.5;
            dots = dots.move_to([x, from]).line_to([x, from + 0.01]);
            path = path
                .move_to([x, from])
                .line_to([x, to])
                .move_to([x - 3.5, mid + 2.75])
                .line_to([x, mid - 1.75])
                .line_to([x + 3.5, mid + 2.75]);
        }
    }
    let edge = x - half;
    for (target, source, lane) in allocate_handover_rail_lanes(&links) {
        let rail = handover_rail_x(lane);
        let from = agent_mid_y(source);
        let to = agent_mid_y(target);
        dots = dots.move_to([edge, from]).line_to([edge, from + 0.01]);
        path = path
            .move_to([edge, from])
            .line_to([rail + 2.5, from])
            .quad_to([rail, from], [rail, from - 2.5])
            .line_to([rail, to + 2.5])
            .quad_to([rail, to], [rail + 2.5, to])
            .line_to([edge, to])
            .move_to([edge - 3.5, to - 3.0])
            .line_to([edge, to])
            .line_to([edge - 3.5, to + 3.0]);
    }
    Some(
        canvas(
            Shape::new()
                .stroke_path(&path, 1.5, LineCap::Round, color_alpha(COMPLETE, 0.88))
                .stroke_path(&dots, 4.0, LineCap::Round, color(COMPLETE)),
        )
        .key(format!("project-handover-links-{project}"))
        .a11y_hidden()
        .paint_order(1)
        .absolute(0.0, 0.0)
        .size(
            x + 5.0,
            agent_mid_y(agents.len() - 1) + AGENT_ROW_HEIGHT * 0.5,
        ),
    )
}

fn agent_menu(can_start_workflow: bool, can_rename: bool) -> PopupMenu {
    PopupMenu::new()
        .items(can_rename.then(|| PopupItem::new("rename-agent", "重命名…")))
        .item(PopupItem::new("review-agent", "发起审查…").enabled(can_start_workflow))
        .item(PopupItem::new("handover-agent", "交接至新会话").enabled(can_start_workflow))
        .separator()
        .item(PopupItem::new("close-agent", "关闭"))
}

fn account_tag_pill(
    key: impl Into<String>,
    account: &SessionAccount,
    max_width: f32,
    weight: f32,
) -> El {
    row()
        .key(key)
        .label(format!("账号 {}", account.tag))
        .help(account.label.clone())
        .shrink()
        .min_w(0.0)
        .max_w(max_width)
        .h(16.0)
        .px(5.0)
        .gap(4.0)
        .center_y()
        .radius(4.0)
        .fill(color_alpha(ACCOUNT_TONE, 0.11))
        .border(1.0, color_alpha(ACCOUNT_TONE, 0.26))
        .child(
            el().size(4.0, 4.0)
                .radius(2.0)
                .fill(color(ACCOUNT_TONE))
                .a11y_hidden(),
        )
        .child(
            text(account.tag.clone())
                .font(TextStyle::new(10.0, weight).mono())
                .color(color(ACCOUNT_TONE))
                .min_w(0.0)
                .truncate()
                .offset(0.0, 0.5),
        )
}

fn agent_node(
    state: &State,
    node: &ProjectAgent,
    branch: &[ProjectAgent],
    selected: bool,
    compact_status: bool,
) -> El {
    let ProjectAgent {
        id,
        agent,
        can_rename,
        status,
        from,
        generation,
        review_from,
        ref account,
        ..
    } = *node;
    let name = node.title();
    let has_title = node.name.is_some();
    let agent_label = agent.map_or("PowerShell", Agent::label);
    let display_name = node.name.clone().unwrap_or_else(|| agent_label.to_owned());
    let confirming = matches!(state.closing, Some(CloseTarget::Terminal(target)) if target == id);
    let successors = branch
        .iter()
        .filter(|node| node.from == Some(id))
        .map(ProjectAgent::title)
        .collect::<Vec<_>>();
    let mut detail = Vec::new();
    if has_title {
        detail.push(agent_label.to_owned());
    }
    if let Some(acct) = account {
        detail.push(acct.label.clone());
    }
    let source_title = |parent: u64| {
        branch
            .iter()
            .find(|node| node.id == parent)
            .map_or_else(|| format!("会话 {parent}"), ProjectAgent::title)
    };
    if let Some(parent) = from {
        detail.push(format!("承接自 {}", source_title(parent)));
    }
    if let Some(source) = review_from {
        detail.push(format!("审查来源：{}", source_title(source)));
    }
    if !successors.is_empty() {
        detail.push(format!("已交接给 {}", successors.join("、")));
    }
    let badge = generation
        .map(|n| (format!("接棒 #{n}"), true))
        .or_else(|| (!successors.is_empty()).then(|| ("已交接".into(), false)));
    let linked = badge.is_some();
    let review_badge = review_from.is_some() && badge.is_none();
    let has_meta_row = has_title || account.is_some() || badge.is_some() || review_badge;
    let hover_fill = if selected {
        color_alpha(0xeaf9ff, 0.03)
    } else {
        color_alpha(0xffffff, 0.045)
    };
    let full_tip = if !detail.is_empty() {
        format!("{name} · {}", detail.join(" · "))
    } else {
        name.clone()
    };
    row()
        .key(format!("agent-node-{id}"))
        .w_full()
        .h(AGENT_ROW_HEIGHT)
        .center_y()
        .hover_group()
        .radius(AGENT_PILL_RADIUS)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(hover_fill)
        .child(
            row()
                .key(format!("select-agent-{id}"))
                .role("button")
                .label(format!("{name} {}", session_status_label(status)))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .px(AGENT_NODE_PADDING)
                .gap(8.0)
                .center_y()
                .child(
                    el().key(format!("agent-icon-box-{id}"))
                        .size(AGENT_ICON_BOX, AGENT_ICON_BOX)
                        .center()
                        .radius(6.0)
                        .fill(color(CANVAS))
                        .border(
                            1.0,
                            if linked {
                                color_alpha(COMPLETE, 0.42)
                            } else if selected {
                                color_alpha(ACCENT, 0.36)
                            } else {
                                color(LINE)
                            },
                        )
                        .a11y_hidden()
                        .child(session_icon(state, agent, 15.0))
                        .children(account.as_ref().map(|acct| {
                            let badge_style = if acct.badge.is_ascii() {
                                TextStyle::new(8.0, 700.0).mono()
                            } else {
                                TextStyle::new(8.0, 620.0)
                            };
                            el().key(format!("agent-account-corner-{id}"))
                                .absolute(13.0, 13.0)
                                .size(12.0, 12.0)
                                .center()
                                .radius(3.5)
                                .fill(color(ACCOUNT_BG))
                                .border(1.0, color_alpha(ACCOUNT_TONE, 0.62))
                                .child(
                                    text(acct.badge.clone())
                                        .font(badge_style)
                                        .color(color(ACCOUNT_TONE)),
                                )
                        })),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            row()
                                .w_full()
                                .min_w(0.0)
                                .gap(6.0)
                                .center_y()
                                .child(
                                    row()
                                        .grow(1.0)
                                        .min_w(0.0)
                                        .gap(4.0)
                                        .center_y()
                                        .child(
                                            label(
                                                display_name,
                                                12.5,
                                                if selected { 400.0 } else { 480.0 },
                                                if selected { ACCENT_BRIGHT } else { FOREGROUND },
                                            )
                                            .min_w(0.0)
                                            .truncate()
                                            .help_when_truncated(full_tip),
                                        )
                                        .children((!has_title).then(|| {
                                            text(format!("#{id}"))
                                                .font(TextStyle::new(10.5, 450.0).mono())
                                                .color(color(SUBTLE))
                                                .a11y_hidden()
                                        })),
                                )
                                .child(
                                    sidebar_status_chip(status, compact_status)
                                        .group_opacity(if confirming { 0.0 } else { 1.0 }, 0.0),
                                ),
                        )
                        .children(has_meta_row.then(|| {
                            let account_max_w = if has_title && compact_status {
                                60.0
                            } else if has_title {
                                84.0
                            } else {
                                112.0
                            };
                            row()
                                .w_full()
                                .min_w(0.0)
                                .gap(4.0)
                                .center_y()
                                .children(has_title.then(|| {
                                    label(agent_label, 10.5, 450.0, MUTED).min_w(0.0).truncate()
                                }))
                                .children(has_title.then(|| {
                                    text(format!("#{id}"))
                                        .font(TextStyle::new(10.0, 450.0).mono())
                                        .color(color(SUBTLE))
                                        .a11y_hidden()
                                }))
                                .children(account.as_ref().map(|acct| {
                                    account_tag_pill(
                                        format!("account-badge-{id}"),
                                        acct,
                                        account_max_w,
                                        550.0,
                                    )
                                }))
                                .children(review_badge.then(|| {
                                    row()
                                        .key(format!("review-badge-{id}"))
                                        .label("审查")
                                        .help(detail.join(" · "))
                                        .self_start()
                                        .h(16.0)
                                        .px(5.0)
                                        .center()
                                        .radius(4.0)
                                        .fill(color_alpha(ACCENT, 0.12))
                                        .border(1.0, color_alpha(ACCENT, 0.30))
                                        .child(label("审查", 10.0, 550.0, ACCENT_BRIGHT))
                                }))
                                .children(badge.map(|(text, incoming)| {
                                    let (tone, fill, border) = if incoming {
                                        (
                                            COMPLETE,
                                            color_alpha(COMPLETE, 0.12),
                                            color_alpha(COMPLETE, 0.30),
                                        )
                                    } else {
                                        (MUTED, color_alpha(0xffffff, 0.05), color(LINE))
                                    };
                                    row()
                                        .key(format!("handover-badge-{id}"))
                                        .label(text.clone())
                                        .self_start()
                                        .h(16.0)
                                        .px(5.0)
                                        .center()
                                        .radius(4.0)
                                        .fill(fill)
                                        .border(1.0, border)
                                        .help(detail.join(" · "))
                                        .child(label(text, 10.0, 550.0, tone))
                                }))
                        })),
                )
                .on_press_tx(move |state: &mut State, tx| state.select_session(id, tx)),
        )
        .child(close_terminal_button(id, &name, confirming))
        .on_secondary_press(move |state: &mut State, press, tx| {
            tx.popup_menu(
                agent_menu(state.can_handover_session(id), can_rename),
                press,
                move |state: &mut State, picked, tx| match picked {
                    Some("rename-agent") => state.open_terminal_rename(id, tx),
                    Some("review-agent") => state.open_review_dialog(id),
                    Some("handover-agent") => state.open_handover_dialog(id),
                    Some("close-agent") => {
                        state.ask_close(id);
                        tx.instant();
                    }
                    _ => {}
                },
            );
        })
}

fn session_status(session: &Session) -> Option<Status> {
    session
        .process
        .as_ref()
        .map(|_| session.agent.map_or(Status::Ready, |(_, status)| status))
}

fn session_status_label(status: Option<Status>) -> &'static str {
    status.map_or("进程已退出", status_label)
}

fn sidebar_status_label(status: Status) -> &'static str {
    match status {
        Status::Ready => "就绪",
        Status::Working => "执行中",
        Status::Done => "本轮结束",
        Status::Blocked => "待确认",
    }
}

fn sidebar_status_chip(status: Option<Status>, icon_only: bool) -> El {
    let Some(status) = status else {
        return label("已退出", 10.5, 450.0, MUTED);
    };
    if icon_only {
        return el()
            .size(14.0, 14.0)
            .center()
            .help(status_label(status))
            .child(agent_indicator(status));
    }
    status_chip(status, sidebar_status_label(status), 480.0)
}

fn topbar_status_chip(status: Option<Status>) -> El {
    let title = session_status_label(status);
    match status {
        Some(Status::Ready) => row()
            .gap(5.0)
            .center_y()
            .child(agent_indicator(Status::Ready).border(1.2, color(MUTED)))
            .child(label(title, 11.0, 450.0, MUTED).offset(0.0, TOPBAR_TEXT_OPTICAL_Y_SM)),
        Some(Status::Done) => row()
            .gap(5.0)
            .center_y()
            .child(
                el().size(6.5, 6.5)
                    .radius(3.25)
                    .fill(color(COMPLETE))
                    .key("task-done")
                    .a11y_hidden(),
            )
            .child(label(title, 11.0, 450.0, COMPLETE).offset(0.0, TOPBAR_TEXT_OPTICAL_Y_SM)),
        Some(status) => {
            let tone = match status {
                Status::Blocked => CONFIRM,
                Status::Working => WORKING,
                Status::Done => COMPLETE,
                Status::Ready => MUTED,
            };
            row()
                .gap(5.0)
                .center_y()
                .child(agent_indicator(status))
                .child(label(title, 11.0, 450.0, tone).offset(0.0, TOPBAR_TEXT_OPTICAL_Y_SM))
        }
        None => row()
            .center_y()
            .child(label(title, 11.0, 450.0, MUTED).offset(0.0, TOPBAR_TEXT_OPTICAL_Y_SM)),
    }
}

fn status_label(status: Status) -> &'static str {
    match status {
        Status::Ready => "就绪",
        Status::Working => "执行中",
        Status::Done => "本轮结束",
        Status::Blocked => "待人工确认",
    }
}

fn status_chip(status: Status, title: impl Into<String>, weight: f32) -> El {
    let tone = match status {
        Status::Blocked => CONFIRM,
        Status::Working => WORKING,
        Status::Done => MUTED,
        Status::Ready => SUBTLE,
    };
    row()
        .gap(5.0)
        .center_y()
        .child(agent_indicator(status))
        .child(label(title, 11.0, weight, tone))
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
            .border(1.2, color(SUBTLE))
            .a11y_hidden(),
        Status::Done => dot(MUTED).key("task-done"),
        Status::Blocked => canvas(Shape::new().fill(
            [[4.5, 0.0], [9.0, 4.5], [4.5, 9.0], [0.0, 4.5]],
            color(CONFIRM),
        ))
        .key("task-blocked")
        .size(9.0, 9.0)
        .a11y_hidden(),
        Status::Working => working_indicator(),
    }
}

fn working_indicator() -> El {
    const PERIOD: f32 = 1.6;
    const CENTER: &[(f32, f32)] = &[(0.0, 0.64), (0.5, 1.0), (1.0, 0.64)];
    // Corners flash briefly, while the adjacent edges linger to form a new cluster.
    const CORNER: &[(f32, f32)] = &[(0.0, 1.0), (0.11, 0.04), (0.89, 0.04), (1.0, 1.0)];
    const EDGE: &[(f32, f32)] = &[
        (0.0, 1.0),
        (0.15, 0.92),
        (0.25, 0.72),
        (0.35, 0.04),
        (0.65, 0.04),
        (0.75, 0.72),
        (0.85, 0.92),
        (1.0, 1.0),
    ];
    const PHASES: [[u8; 3]; 3] = [[0, 1, 2], [7, 8, 3], [6, 5, 4]];
    let mut grid = el().key("task-working").size(11.0, 11.0).a11y_hidden();
    for (row, phases) in PHASES.iter().enumerate() {
        for (col, &step) in phases.iter().enumerate() {
            let (x, y) = (col as f32 * 4.0, row as f32 * 4.0);
            let (period, stops, still) = match step {
                8 => (PERIOD / 4.0, CENTER, 1.0),
                0 | 2 | 4 | 6 => (PERIOD, CORNER, 0.04),
                _ => (PERIOD, EDGE, 0.85),
            };
            // A one-pixel core stays visible as the outer square fades back into it.
            grid = grid
                .child(
                    el().absolute(x + 1.0, y + 1.0)
                        .size(1.0, 1.0)
                        .fill(color_alpha(WORKING, 0.32))
                        .a11y_hidden(),
                )
                .child(
                    el().absolute(x, y)
                        .size(3.0, 3.0)
                        .fill(color(WORKING))
                        .cycle(rune::Cycle {
                            period,
                            phase: step as f32 / 8.0,
                            stops,
                            still,
                            fps: 24.0,
                        })
                        .a11y_hidden(),
                );
        }
    }
    grid
}

fn attention(
    state: &State,
    pending: usize,
    pending_index: usize,
    session: &Session,
    waiting: &[&Session],
) -> El {
    let id = session.id;
    let project_index = session.project;
    let project = session_project_name(state, session);
    let title = format!("{pending} 项待确认");
    let name = session_title(session_agent(session), id, session.title());
    let target = format!("{project} / {name}");
    let icon_count = waiting.len().min(3);
    let stack_w = if icon_count == 0 {
        0.0
    } else {
        20.0 + (icon_count - 1) as f32 * 13.0
    };
    let icon_stack = (icon_count > 0).then(|| {
        let mut stack = el().size(stack_w, 20.0).a11y_hidden();
        for (i, item) in waiting.iter().take(3).enumerate() {
            stack = stack.child(
                el().absolute(i as f32 * 13.0, 0.0)
                    .size(20.0, 20.0)
                    .center()
                    .radius(10.0)
                    .fill(color(0x231e19))
                    .border(1.5, color(CONFIRM_FILL))
                    .child(session_icon(state, session_agent(item), 13.0)),
            );
        }
        stack
    });
    row()
        .w_full()
        .h(40.0)
        .radius(8.0)
        .continuous_corners()
        .fill(color(CONFIRM_FILL))
        .gradient(color_alpha(CONFIRM, 0.055), Color::TRANSPARENT)
        .border(1.0, color(CONFIRM_LINE))
        .center_y()
        .child(
            row()
                .key("pending-queue-open")
                .role("button")
                .label(format!("{title}，查看全部待确认会话"))
                .help("展开全部待确认会话并切换终端")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .px(10.0)
                .gap(8.0)
                .center_y()
                .radius(7.0)
                .hover(color_alpha(CONFIRM, 0.10))
                .child(agent_indicator(Status::Blocked))
                .child(label(title, 12.0, 620.0, CONFIRM).min_w(0.0).truncate())
                .child(el().grow(1.0).min_w(0.0))
                .children(icon_stack)
                .on_press(State::open_pending_queue),
        )
        .child(
            el().w(1.0)
                .h(20.0)
                .fill(color_alpha(CONFIRM, 0.28))
                .a11y_hidden(),
        )
        .child(
            el().key("pending-session")
                .role("button")
                .label(format!("{pending} 项待人工确认，定位到 {target}"))
                .help(format!(
                    "逐个定位 ({}/{pending})：{target}",
                    pending_index + 1
                ))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(34.0, 38.0)
                .center()
                .radius(7.0)
                .hover(color_alpha(CONFIRM, 0.14))
                .child(icon(&LOCATE_ICON, 16.0).color(color(CONFIRM)).a11y_hidden())
                .on_press_tx(move |state: &mut State, tx| {
                    state.reveal_pending_session(project_index, id, tx)
                }),
        )
}

fn pending_queue_dialog(state: &State, waiting: &[&Session]) -> El {
    let mut list = col().w_full().gap(6.0);
    if waiting.is_empty() {
        list = list.child(el().w_full().py(20.0).center().child(label(
            "当前没有待确认会话",
            12.5,
            450.0,
            MUTED,
        )));
    } else {
        for (idx, session) in waiting.iter().enumerate() {
            let id = session.id;
            let project_name = state
                .catalog
                .projects
                .get(session.project)
                .map(Project::name)
                .unwrap_or_else(|| "项目".into());
            let agent = session_agent(session);
            let title = session_title(agent, id, session.title());
            let snippet = session
                .display
                .watch_preview()
                .lines()
                .last()
                .unwrap_or("")
                .trim();
            let mut item = col()
                .key(format!("pending-queue-item-{id}"))
                .role("button")
                .label(format!("切换到 {title} · {project_name}"))
                .help("切换到该终端查看并处理确认")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(5.0)
                .radius(9.0)
                .continuous_corners()
                .fill(color_alpha(0xffffff, 0.03))
                .hover(color_alpha(CONFIRM, 0.11))
                .border(1.0, color_alpha(CONFIRM, 0.24))
                .child(
                    row()
                        .w_full()
                        .gap(9.0)
                        .center_y()
                        .child(
                            el().size(26.0, 26.0)
                                .center()
                                .radius(7.0)
                                .fill(color(CANVAS))
                                .border(1.0, color(LINE))
                                .a11y_hidden()
                                .child(session_icon(state, agent, 16.0)),
                        )
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(1.0)
                                .child(label(title, 13.0, 580.0, FOREGROUND).min_w(0.0).truncate())
                                .child(
                                    label(project_name, 11.0, 420.0, MUTED)
                                        .min_w(0.0)
                                        .truncate(),
                                ),
                        )
                        .child(status_chip(Status::Blocked, "待确认", 520.0))
                        .child(
                            icon(&ARROW_RIGHT_ICON, 13.5)
                                .color(color(MUTED))
                                .a11y_hidden(),
                        ),
                )
                .children((!snippet.is_empty()).then(|| {
                    text(snippet.to_owned())
                        .font(TextStyle::new(11.0, 400.0).mono())
                        .color(color(SECONDARY))
                        .w_full()
                        .min_w(0.0)
                        .truncate()
                        .a11y_hidden()
                }))
                .on_press_tx(move |state: &mut State, tx| state.select_session(id, tx));
            if idx == 0 {
                item = item.autofocus();
            }
            list = list.child(item);
        }
    }
    let content = col()
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(agent_indicator(Status::Blocked))
                        .child(label("待确认会话", 16.0, 640.0, FOREGROUND))
                        .child(count_chip(waiting.len().to_string(), false, 520.0)),
                )
                .child(
                    el().key("pending-queue-close-x")
                        .role("button")
                        .label("关闭")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(26.0, 26.0)
                        .center()
                        .radius(6.0)
                        .hover(color(HOVER))
                        .child(
                            icon(&LAUNCHER_CLOSE_ICON, 13.0)
                                .color(color(MUTED))
                                .a11y_hidden(),
                        )
                        .on_press_tx(State::close_pending_queue),
                ),
        )
        .child(label(
            "选择要处理的终端。切换会话不会自动批准命令。",
            12.5,
            400.0,
            MUTED,
        ))
        .child(
            col()
                .key("pending-queue-list")
                .w_full()
                .max_h(340.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
        .child(row().w_full().justify_end().child({
            let close_btn = button(
                "pending-queue-close",
                "关闭",
                false,
                State::close_pending_queue,
            );
            if waiting.is_empty() {
                close_btn.autofocus()
            } else {
                close_btn
            }
        }));
    dialog_overlay(
        "pending-queue",
        "待确认会话",
        460.0,
        State::close_pending_queue,
        content,
    )
}

fn statusbar(state: &State, counts: [usize; 3], blocked: Option<&Session>) -> El {
    let target = blocked.map(|session| (session.project, session.id));
    let launching = state.launching();
    row()
        .key("statusbar")
        .w_full()
        .h(28.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .fill(color(STATUSBAR_BG))
        .border_sides([1.0, 0.0, 0.0, 0.0], color(LINE))
        .children(
            [Status::Blocked, Status::Working, Status::Done]
                .into_iter()
                .zip(counts)
                .map(|(status, count)| {
                    if count == 0 {
                        label(format!("0 {}", status_label(status)), 11.0, 400.0, SUBTLE).px(4.0)
                    } else {
                        let (bg, rim) = match status {
                            Status::Blocked => {
                                (color_alpha(CONFIRM, 0.045), color_alpha(CONFIRM, 0.26))
                            }
                            Status::Working => {
                                (color_alpha(WORKING, 0.045), color_alpha(WORKING, 0.24))
                            }
                            Status::Done => (color_alpha(MUTED, 0.04), color_alpha(MUTED, 0.22)),
                            Status::Ready => (color_alpha(RAISED, 0.65), color(LINE)),
                        };
                        let pill = row()
                            .h(20.0)
                            .px(7.0)
                            .center_y()
                            .radius(5.0)
                            .continuous_corners()
                            .fill(bg)
                            .border(1.0, rim)
                            .child(status_chip(
                                status,
                                format!("{count} {}", status_label(status)),
                                450.0,
                            ));
                        if status == Status::Blocked
                            && let Some((project, id)) = target
                        {
                            pill.key("statusbar-pending")
                                .role("button")
                                .label("定位待人工确认会话")
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .hover(color_alpha(CONFIRM, 0.18))
                                .on_press_tx(move |state: &mut State, tx| {
                                    state.reveal_pending_session(project, id, tx)
                                })
                        } else {
                            pill
                        }
                    }
                }),
        )
        .child(el().w(1.0).h(13.0).fill(color(LINE_STRONG)))
        .child(inbox::entry(state, "status-inbox"))
        .child(desk::entry(state))
        .children(inbox::risk(state))
        .child(terminal_mark(MUTED))
        .child(label(
            format!("{} 个终端", state.active_session_count()),
            11.0,
            420.0,
            MUTED,
        ))
        .child(el().grow(1.0).min_w(0.0))
        .children(
            (launching > 0)
                .then(|| label(format!("{launching} 个终端启动中"), 11.5, 450.0, WORKING)),
        )
}

fn section_switch(section: Section, terminal_count: usize, history_count: Option<usize>) -> El {
    const SEGMENT_H: f32 = 22.0;
    let (pill_x, pill_w) = match section {
        Section::Terminal => (SECTION_SWITCH_PAD, TERMINAL_TAB_WIDTH),
        Section::History => (
            SECTION_SWITCH_PAD + TERMINAL_TAB_WIDTH + SECTION_SWITCH_GAP,
            HISTORY_TAB_WIDTH,
        ),
    };
    row()
        .key("section-switch")
        .padding(SECTION_SWITCH_PAD)
        .gap(SECTION_SWITCH_GAP)
        .radius(7.0)
        .continuous_corners()
        .fill(color(CANVAS))
        .border(1.0, color_alpha(0xffffff, 0.075))
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 2.0,
            spread: 0.0,
            color: color_alpha(0x000000, 0.45),
            inset: true,
        })
        .child(
            el().key("section-glass-pill")
                .a11y_hidden()
                .paint_order(-1)
                .absolute(pill_x, SECTION_SWITCH_PAD)
                .size(pill_w, SEGMENT_H)
                .radius(5.0)
                .continuous_corners()
                .backdrop_blur(8.0)
                .fill(color_alpha(ACCENT, 0.11))
                .gradient(color_alpha(0xeefcff, 0.055), color_alpha(ACCENT, 0.02))
                .border_gradient(
                    1.0,
                    color_alpha(ACCENT_BRIGHT, 0.28),
                    color_alpha(ACCENT_LINE, 0.16),
                )
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 1.0,
                    blur: 0.0,
                    spread: 0.0,
                    color: color_alpha(0xffffff, 0.10),
                    inset: true,
                })
                .motion(LIQUID_LEAD)
                .lead(LIQUID_LEAD, LIQUID_TRAIL)
                .motion_intent(MotionIntent::OVERSHOOT),
        )
        .child(mode_button(
            "terminal-page",
            "终端",
            Some(terminal_count),
            TERMINAL_TAB_WIDTH,
            SEGMENT_H,
            Section::Terminal,
            section,
        ))
        .child(mode_button(
            "history-page",
            "会话历史",
            history_count,
            HISTORY_TAB_WIDTH,
            SEGMENT_H,
            Section::History,
            section,
        ))
}

fn mode_button(
    key: &str,
    title: &str,
    count: Option<usize>,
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
        .gap(5.0)
        .center()
        .radius(5.0)
        .continuous_corners()
        .fill(Color::TRANSPARENT)
        .hover(if selected {
            color_alpha(0xeaf9ff, 0.025)
        } else {
            color_alpha(0xffffff, 0.035)
        })
        .child(if target == Section::Terminal {
            icon(&TERMINAL_TAB_ICON, 13.5)
                .color(color(if selected { FOREGROUND } else { MUTED }))
                .a11y_hidden()
        } else {
            icon(&MESSAGES_ICON, 13.5)
                .color(color(if selected { FOREGROUND } else { MUTED }))
                .a11y_hidden()
        })
        .child(label(
            title,
            11.5,
            450.0,
            if selected { FOREGROUND } else { MUTED },
        ))
        .children(count.map(|n| {
            text(n.to_string())
                .font(TextStyle::new(10.5, 500.0).mono().features("'tnum' 1"))
                .color(color(if selected { ACCENT_BRIGHT } else { SUBTLE }))
                .offset(0.0, TOPBAR_TEXT_OPTICAL_Y_MD)
        }))
        .on_press_tx(move |state: &mut State, tx| state.set_section(target, tx))
}

fn workspace(state: &State, workspace_avail: f32) -> El {
    let compact = state.window_width < 1080.0;
    let mut body = col()
        .key("workspace")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .px(8.0)
        .py(if compact { 6.0 } else { 8.0 })
        .gap(8.0);
    if let Some(CloseTarget::Project(index)) = state.closing
        && let Some(project) = state.catalog.projects.get(index)
    {
        body = body.child(project_close_confirmation(state, project));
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
            Section::Terminal => terminals(state, workspace_avail),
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

fn project_close_confirmation(state: &State, project: &Project) -> El {
    let prompt = format!("关闭「{}」并结束该项目的所有终端？", project.name());
    row()
        .w_full()
        .center_y()
        .padding(10.0)
        .gap(10.0)
        .radius(10.0)
        .continuous_corners()
        .fill(color_alpha(DANGER, 0.09))
        .border(1.0, color_alpha(DANGER, 0.32))
        .child(
            label(prompt, 12.0, 540.0, DANGER)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(
            button("end-confirm", "关闭项目", false, State::confirm_close)
                .fill(color(CLOSE_FILL))
                .hover(color(CLOSE_HOVER))
                .border(1.0, color_alpha(DANGER, 0.42))
                .disabled(state.catalog_busy),
        )
        .child(button("end-cancel", "取消", false, |state, _| {
            state.closing = None
        }))
}

fn terminal_close_popover(session: &Session, sidebar_collapsed: bool) -> El {
    let title = format!(
        "关闭 {}？",
        session_title(session_agent(session), session.id, session.title())
    );
    let anchor = if sidebar_collapsed {
        format!("rail-session-{}", session.id)
    } else {
        format!("close-terminal-{}", session.id)
    };
    let dismiss = |state: &mut State, tx: &mut Tx| {
        state.closing = None;
        tx.instant();
    };
    let border = color(LINE_STRONG);
    let fill = color(MODAL_BG);
    let tail = [[9.0, 1.0], [1.0, 7.0], [9.0, 13.0]];
    col()
        .key("terminal-close-popover")
        .role("alertdialog")
        .label(title.clone())
        .anchored(&anchor, Side::Right, Align::Center, 12.0)
        .modal_tx(true, dismiss)
        .w(256.0)
        .padding(14.0)
        .gap(10.0)
        .radius(14.0)
        .continuous_corners()
        .fill(fill)
        .border(1.0, border)
        .shadow(8.0, 24.0, color_alpha(0x000000, 0.60))
        .child(
            col()
                .gap(4.0)
                .child(label(title, 14.0, 640.0, FOREGROUND).wrap())
                .child(label("会话中仍在运行的进程将结束。", 12.0, 400.0, MUTED)),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(button("terminal-close-cancel", "取消", false, dismiss).autofocus())
                .child(
                    button(
                        "terminal-close-confirm",
                        "关闭终端",
                        false,
                        State::confirm_close,
                    )
                    .fill(color(CLOSE_FILL))
                    .hover(color(CLOSE_HOVER))
                    .border(1.0, color_alpha(DANGER, 0.42)),
                ),
        )
        .child(
            canvas(Shape::new().fill(tail, fill).stroke(tail, 1.0, border))
                .key("terminal-close-tail")
                .size(10.0, 14.0)
                .anchored(anchor, Side::Right, Align::Center, 4.0)
                .a11y_hidden(),
        )
}

fn dashed_circle(
    size: f32,
    radius: f32,
    segments: usize,
    duty: f32,
    width: f32,
    tone: Color,
) -> El {
    let center = size * 0.5;
    let step = TAU / segments as f32;
    let dash = step * duty;
    let r_ctrl = radius / (dash * 0.5).cos();
    let mut path = Path::new();
    for i in 0..segments {
        let a0 = i as f32 * step;
        let a1 = a0 + dash;
        let am = a0 + dash * 0.5;
        let p0 = [center + radius * a0.cos(), center + radius * a0.sin()];
        let p1 = [center + radius * a1.cos(), center + radius * a1.sin()];
        let ctrl = [center + r_ctrl * am.cos(), center + r_ctrl * am.sin()];
        path = path.move_to(p0).quad_to(ctrl, p1);
    }
    canvas(Shape::new().stroke_path(&path, width, LineCap::Round, tone))
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .size(size, size)
}

fn launcher_accent_color(target: LauncherHover) -> u32 {
    match target {
        LauncherHover::Agent(Agent::Antigravity) => 0x5b9bff,
        LauncherHover::Agent(Agent::Codex) => 0xe6eef8,
        LauncherHover::Agent(Agent::Claude) => 0xd97757,
        LauncherHover::Agent(Agent::OpenCode) => 0xcbd5e1,
        LauncherHover::Agent(Agent::Kimi) => 0x3694ff,
        LauncherHover::Shell => ACCENT_BRIGHT,
    }
}

const LAUNCHER_WHEEL_SIZE: f32 = 284.0;
const PROJECT_ADD_BTN_HEIGHT: f32 = 24.0;

fn terminal_launcher_overlay(state: &State, launcher: &TerminalLauncher) -> El {
    let project_name = state
        .catalog
        .projects
        .get(launcher.project)
        .map(Project::name)
        .unwrap_or_else(|| "当前项目".into());
    let anchor_key = launcher.anchor_key.clone();
    let label = match launcher.selected_agent {
        Some(agent) => format!("选择 {} 启动账号", agent.label()),
        None => format!("在 {project_name} 新建终端"),
    };
    let (anchor_side, anchor_gap) = if anchor_key == "rail-new-terminal" {
        (Side::Right, 10.0)
    } else {
        let gap = match launcher.selected_agent {
            None => -(LAUNCHER_WHEEL_SIZE * 0.5 + PROJECT_ADD_BTN_HEIGHT * 0.5),
            Some(_) => -(120.0 + PROJECT_ADD_BTN_HEIGHT * 0.5),
        };
        (Side::Bottom, gap)
    };
    let body = match launcher.selected_agent {
        Some(agent) => terminal_launcher_account_card(state, launcher, agent, &project_name),
        None => terminal_launcher_wheel(state, launcher, &project_name),
    };
    col()
        .key("terminal-launcher-overlay")
        .role("dialog")
        .label(label)
        .anchored(anchor_key, anchor_side, Align::Center, anchor_gap)
        .anchored_round()
        .raise()
        .modal_tx(true, State::close_terminal_launcher)
        .on_hover_change(State::set_launcher_pointer_inside)
        .hover_delays(Duration::ZERO, LAUNCHER_LEAVE_DELAY)
        .motion_intent(MotionIntent::OVERSHOOT)
        .transition(
            Transition::scale(0.52)
                .allow_small_scale()
                .combined(Transition::opacity())
                .springs(LAUNCHER_WHEEL_SPRINGS),
        )
        .center()
        .child(body)
}

fn terminal_launcher_wheel(state: &State, launcher: &TerminalLauncher, project_name: &str) -> El {
    const WHEEL_SIZE: f32 = LAUNCHER_WHEEL_SIZE;
    const WHEEL_CENTER: f32 = WHEEL_SIZE * 0.5;
    const ORBIT_RADIUS: f32 = 96.0;
    const HUB_SIZE: f32 = 108.0;
    const NODE_SIZE: f32 = 50.0;

    let total = launcher.agents.len() + 1;
    let slot_geometry = |index: usize| {
        let angle = -FRAC_PI_2 + (index as f32) * TAU / (total as f32);
        let dx = ORBIT_RADIUS * angle.cos();
        let dy = ORBIT_RADIUS * angle.sin();
        let left = WHEEL_CENTER + dx - NODE_SIZE * 0.5;
        let top = WHEEL_CENTER + dy - NODE_SIZE * 0.5;
        let norm = [0.5 + dx / WHEEL_SIZE, 0.5 + dy / WHEEL_SIZE];
        (left, top, dx, dy, norm)
    };

    let hovered_glow = launcher.hovered.map(|target| {
        let slot_index = match target {
            LauncherHover::Agent(agent) => launcher
                .agents
                .iter()
                .position(|&candidate| candidate == agent),
            LauncherHover::Shell => Some(launcher.agents.len()),
        };
        let norm = slot_index.map_or([0.5, 0.5], |idx| slot_geometry(idx).4);
        (launcher_accent_color(target), norm)
    });

    let agent_nodes = launcher.agents.iter().enumerate().map(|(index, &agent)| {
        let (left, top, dx, dy, _) = slot_geometry(index);
        let target = LauncherHover::Agent(agent);
        let is_hovered = launcher.hovered == Some(target);
        let brand = launcher_accent_color(target);
        let account_count = launcher.accounts_for(agent).len();
        let multi = account_count > 1;
        let help = if multi {
            format!(
                "{}（{} 个本地账号，点击选择）",
                agent.label(),
                account_count
            )
        } else {
            format!("启动 {}", agent.label())
        };
        let petal_transition = Transition::offset(-dx * 0.72, -dy * 0.72)
            .combined(Transition::scale(0.5).allow_small_scale())
            .combined(Transition::opacity())
            .springs(LAUNCHER_PETAL_SPRINGS);
        let mut node = el()
            .key(format!("launcher-agent-{}", agent.history_key()))
            .role("button")
            .label(agent.label())
            .help(help)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .absolute(left, top)
            .size(NODE_SIZE, NODE_SIZE)
            .center()
            .radius(NODE_SIZE * 0.5)
            .motion(LAUNCHER_COLOR_SPRING)
            .scale(if is_hovered { 1.07 } else { 1.0 })
            .scale_motion(Spring::new(0.22, 0.72))
            .fill(if is_hovered {
                color(HOVER)
            } else {
                color(RAISED)
            })
            .hover(color(HOVER))
            .border(
                if is_hovered { 1.5 } else { 1.0 },
                if is_hovered {
                    color_alpha(brand, 0.88)
                } else if multi {
                    color_alpha(ACCOUNT_TONE, 0.40)
                } else {
                    color(LINE_STRONG)
                },
            )
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.0,
                blur: if is_hovered { 16.0 } else { 8.0 },
                spread: if is_hovered { 1.0 } else { 0.0 },
                color: if is_hovered {
                    color_alpha(brand, 0.36)
                } else {
                    Color::TRANSPARENT
                },
                inset: false,
            })
            .shadow(4.0, 14.0, color_alpha(0x000000, 0.45))
            .motion_intent(MotionIntent::OVERSHOOT)
            .transition(petal_transition)
            .enter_delay(index as f32 * 0.022)
            .child(session_icon(state, Some(agent), 24.0))
            .on_hover_change(move |state: &mut State, inside, _| {
                state.set_launcher_hover(target, inside);
            })
            .on_press_tx(move |state: &mut State, tx| state.select_launcher_agent(agent, tx));
        if multi {
            node = node.child(
                el().key(format!("launcher-agent-multi-{}", agent.history_key()))
                    .a11y_hidden()
                    .absolute(NODE_SIZE - 17.0, NODE_SIZE - 17.0)
                    .size(18.0, 18.0)
                    .center()
                    .radius(9.0)
                    .fill(color(ACCOUNT_BG))
                    .border(1.0, color_alpha(ACCOUNT_TONE, 0.75))
                    .child(
                        text(account_count.to_string())
                            .font(TextStyle::new(9.5, 700.0).mono())
                            .color(color(ACCOUNT_TONE)),
                    ),
            );
        }
        node
    });

    let shell_index = launcher.agents.len();
    let (shell_left, shell_top, shell_dx, shell_dy, _) = slot_geometry(shell_index);
    let shell_hovered = launcher.hovered == Some(LauncherHover::Shell);
    let shell_brand = launcher_accent_color(LauncherHover::Shell);
    let shell_transition = Transition::offset(-shell_dx * 0.72, -shell_dy * 0.72)
        .combined(Transition::scale(0.5).allow_small_scale())
        .combined(Transition::opacity())
        .springs(LAUNCHER_PETAL_SPRINGS);
    let shell_node = el()
        .key("launcher-shell")
        .role("button")
        .label("PowerShell 终端")
        .help("启动普通 PowerShell 终端")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .absolute(shell_left, shell_top)
        .size(NODE_SIZE, NODE_SIZE)
        .center()
        .radius(NODE_SIZE * 0.5)
        .motion(LAUNCHER_COLOR_SPRING)
        .scale(if shell_hovered { 1.07 } else { 1.0 })
        .scale_motion(Spring::new(0.22, 0.72))
        .fill(if shell_hovered {
            color(HOVER)
        } else {
            color_alpha(CANVAS, 0.94)
        })
        .hover(color(HOVER))
        .box_shadow(Shadow {
            x: 0.0,
            y: 0.0,
            blur: if shell_hovered { 16.0 } else { 8.0 },
            spread: if shell_hovered { 1.0 } else { 0.0 },
            color: if shell_hovered {
                color_alpha(shell_brand, 0.34)
            } else {
                Color::TRANSPARENT
            },
            inset: false,
        })
        .shadow(4.0, 14.0, color_alpha(0x000000, 0.45))
        .motion_intent(MotionIntent::OVERSHOOT)
        .transition(shell_transition)
        .enter_delay(shell_index as f32 * 0.022)
        .child(dashed_circle(
            NODE_SIZE,
            NODE_SIZE * 0.5 - 1.5,
            14,
            0.52,
            1.2,
            if shell_hovered {
                color_alpha(shell_brand, 0.72)
            } else {
                color_alpha(0xffffff, 0.24)
            },
        ))
        .child(terminal_mark(if shell_hovered {
            FOREGROUND
        } else {
            SECONDARY
        }))
        .on_hover_change(|state: &mut State, inside, _| {
            state.set_launcher_hover(LauncherHover::Shell, inside);
        })
        .on_press_tx(State::launch_launcher_shell);

    let hub_offset = (WHEEL_SIZE - HUB_SIZE) * 0.5;
    let hub_rim = hovered_glow.map_or_else(
        || color_alpha(0xffffff, 0.12),
        |(tone, _)| color_alpha(tone, 0.36),
    );
    let hub = col()
        .key("launcher-hub")
        .absolute(hub_offset, hub_offset)
        .size(HUB_SIZE, HUB_SIZE)
        .px(10.0)
        .gap(7.0)
        .center()
        .radius(HUB_SIZE * 0.5)
        .motion(LAUNCHER_COLOR_SPRING)
        .fill(color_alpha(CANVAS, 0.96))
        .border(1.0, hub_rim)
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 8.0,
            spread: 0.0,
            color: color_alpha(0x000000, 0.55),
            inset: true,
        })
        .transition(
            Transition::scale(0.62)
                .allow_small_scale()
                .combined(Transition::opacity())
                .springs(LAUNCHER_WHEEL_SPRINGS),
        )
        .child(
            label(project_name, 12.5, 620.0, FOREGROUND)
                .max_w(HUB_SIZE - 22.0)
                .truncate()
                .help_when_truncated(project_name.to_owned()),
        )
        .child(
            el().key("launcher-close")
                .role("button")
                .label("关闭新建终端菜单")
                .help("关闭（Esc）")
                .focusable(true)
                .autofocus()
                .cursor(Cursor::Pointer)
                .size(26.0, 26.0)
                .center()
                .radius(13.0)
                .fill(color(RAISED))
                .hover(color(HOVER))
                .border(1.0, color(LINE_STRONG))
                .child(
                    icon(&LAUNCHER_CLOSE_ICON, 12.0)
                        .color(color(SECONDARY))
                        .a11y_hidden(),
                )
                .on_press_tx(State::close_terminal_launcher),
        );

    let (summary, summary_tone, summary_border) = match launcher.hovered {
        Some(LauncherHover::Agent(agent)) => {
            let tone = launcher_accent_color(LauncherHover::Agent(agent));
            let count = launcher.accounts_for(agent).len();
            let text = if count > 1 {
                format!("{} · {} 个本地账号", agent.label(), count)
            } else {
                format!("{} · 点击启动", agent.label())
            };
            (text, FOREGROUND, color_alpha(tone, 0.45))
        }
        Some(LauncherHover::Shell) => (
            "PowerShell 终端 · 点击启动".to_owned(),
            FOREGROUND,
            color_alpha(shell_brand, 0.45),
        ),
        None if launcher.agents.is_empty() => (
            "未检测到已安装的 Agent CLI · 点击 >_ 启动 PowerShell".to_owned(),
            MUTED,
            color(LINE),
        ),
        None => (
            format!("已检测到 {} 个 Agent CLI · 移出关闭", launcher.agents.len()),
            MUTED,
            color(LINE),
        ),
    };

    let (
        border_width,
        border_top,
        border_bottom,
        halo_inner,
        halo_outer,
        halo_inset,
        orbit_color,
        scatter_center,
        scatter_stops,
    ) = match hovered_glow {
        Some((tone, norm)) => (
            1.75,
            color_alpha(tone, 0.88),
            color_alpha(tone, 0.42),
            color_alpha(tone, 0.44),
            color_alpha(tone, 0.24),
            color_alpha(tone, 0.28),
            color_alpha(tone, 0.36),
            norm,
            [
                (0.0, color_alpha(tone, 0.26)),
                (0.48, color_alpha(tone, 0.10)),
                (1.0, Color::TRANSPARENT),
            ],
        ),
        None => (
            1.0,
            color_alpha(0xffffff, 0.18),
            color_alpha(LINE_STRONG, 0.55),
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            color_alpha(0xffffff, 0.14),
            [0.5, 0.5],
            [
                (0.0, Color::TRANSPARENT),
                (0.48, Color::TRANSPARENT),
                (1.0, Color::TRANSPARENT),
            ],
        ),
    };

    col()
        .key("terminal-launcher-dialog")
        .center()
        .gap(10.0)
        .child(
            el().key("terminal-launcher-wheel")
                .size(WHEEL_SIZE, WHEEL_SIZE)
                .radius(WHEEL_SIZE * 0.5)
                .motion(LAUNCHER_COLOR_SPRING)
                .backdrop_blur(14.0)
                .fill(color_alpha(MODAL_BG, 0.95))
                .radial_gradient(scatter_center, WHEEL_SIZE * 0.68, scatter_stops)
                .border_gradient(border_width, border_top, border_bottom)
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 0.0,
                    blur: 18.0,
                    spread: 1.5,
                    color: halo_inner,
                    inset: false,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 0.0,
                    blur: 44.0,
                    spread: 5.0,
                    color: halo_outer,
                    inset: false,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 0.0,
                    blur: 24.0,
                    spread: 0.0,
                    color: halo_inset,
                    inset: true,
                })
                .box_shadow(Shadow {
                    x: 0.0,
                    y: 14.0,
                    blur: 36.0,
                    spread: 0.0,
                    color: color_alpha(0x000000, 0.68),
                    inset: false,
                })
                .child(dashed_circle(
                    WHEEL_SIZE,
                    ORBIT_RADIUS,
                    36,
                    0.48,
                    1.15,
                    orbit_color,
                ))
                .child(hub)
                .children(agent_nodes)
                .child(shell_node),
        )
        .child(
            row()
                .key("launcher-summary")
                .h(24.0)
                .px(11.0)
                .center()
                .radius(12.0)
                .motion(LAUNCHER_COLOR_SPRING)
                .fill(color_alpha(MODAL_BG, 0.94))
                .border(1.0, summary_border)
                .shadow(4.0, 14.0, color_alpha(0x000000, 0.42))
                .child(label(summary, 11.0, 480.0, summary_tone)),
        )
}

fn terminal_launcher_account_card(
    state: &State,
    launcher: &TerminalLauncher,
    agent: Agent,
    project_name: &str,
) -> El {
    let accounts = launcher.accounts_for(agent);
    let brand = launcher_accent_color(LauncherHover::Agent(agent));
    col()
        .key("terminal-launcher-accounts")
        .w(340.0)
        .padding(16.0)
        .gap(12.0)
        .radius(14.0)
        .continuous_corners()
        .motion(LAUNCHER_COLOR_SPRING)
        .backdrop_blur(14.0)
        .fill(color_alpha(MODAL_BG, 0.96))
        .radial_gradient(
            [0.2, 0.0],
            220.0,
            [
                (0.0, color_alpha(brand, 0.14)),
                (0.6, color_alpha(brand, 0.04)),
                (1.0, Color::TRANSPARENT),
            ],
        )
        .border_gradient(1.5, color_alpha(brand, 0.62), color_alpha(brand, 0.24))
        .box_shadow(Shadow {
            x: 0.0,
            y: 0.0,
            blur: 22.0,
            spread: 1.0,
            color: color_alpha(brand, 0.22),
            inset: false,
        })
        .box_shadow(Shadow {
            x: 0.0,
            y: 16.0,
            blur: 40.0,
            spread: 0.0,
            color: color_alpha(0x000000, 0.68),
            inset: false,
        })
        .transition(
            Transition::scale(0.92)
                .combined(Transition::opacity())
                .springs(LAUNCHER_WHEEL_SPRINGS),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    el().key("launcher-back")
                        .role("button")
                        .label("返回选择 Agent")
                        .help("返回")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(26.0, 26.0)
                        .center()
                        .radius(6.0)
                        .fill(color(RAISED))
                        .hover(color(HOVER))
                        .border(1.0, color(LINE))
                        .child(
                            icon(&LAUNCHER_BACK_ICON, 13.0)
                                .color(color(SECONDARY))
                                .a11y_hidden(),
                        )
                        .on_press(State::back_to_launcher_agents),
                )
                .child(
                    el().size(24.0, 24.0)
                        .center()
                        .radius(6.0)
                        .fill(color(CANVAS))
                        .border(1.0, color(LINE))
                        .a11y_hidden()
                        .child(session_icon(state, Some(agent), 15.0)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(label(
                            format!("{} · 选择账号", agent.label()),
                            13.0,
                            640.0,
                            FOREGROUND,
                        ))
                        .child(
                            label(project_name, 11.0, 450.0, MUTED)
                                .truncate()
                                .help_when_truncated(project_name.to_owned()),
                        ),
                )
                .child(
                    el().key("launcher-close")
                        .role("button")
                        .label("关闭新建终端菜单")
                        .help("关闭（Esc）")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(26.0, 26.0)
                        .center()
                        .radius(6.0)
                        .fill(color(RAISED))
                        .hover(color(HOVER))
                        .border(1.0, color(LINE))
                        .child(
                            icon(&LAUNCHER_CLOSE_ICON, 12.0)
                                .color(color(SECONDARY))
                                .a11y_hidden(),
                        )
                        .on_press_tx(State::close_terminal_launcher),
                ),
        )
        .child(
            col()
                .w_full()
                .max_h(360.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .gap(6.0)
                        .children(accounts.iter().enumerate().map(|(idx, account)| {
                            terminal_launcher_account_row(agent, account, idx == 0)
                        })),
                ),
        )
}

fn terminal_launcher_account_row(agent: Agent, account: &AgentAccount, autofocus: bool) -> El {
    let config_dir = account.config_dir.clone();
    let full_path_help = account
        .config_dir
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| format!("使用默认配置目录 ({})", account.path_hint));
    let path_hint = account.path_hint.clone();
    let is_named = account.badge.is_some();
    let badge_text = account.badge.clone().unwrap_or_else(|| "默".into());
    let badge_style = if is_named && badge_text.is_ascii() {
        TextStyle::new(11.0, 680.0).mono()
    } else {
        TextStyle::new(11.0, 600.0)
    };
    let mut item = row()
        .key(format!("launcher-account-{}", account.id))
        .role("button")
        .label(format!("使用 {} 启动 {}", account.label, agent.label()))
        .help(full_path_help)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(46.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .continuous_corners()
        .fill(color(RAISED))
        .hover(color(HOVER))
        .border(1.0, color(LINE))
        .child(
            el().size(26.0, 26.0)
                .center()
                .radius(7.0)
                .fill(if is_named {
                    color(ACCOUNT_BG)
                } else {
                    color(CANVAS)
                })
                .border(
                    1.0,
                    if is_named {
                        color_alpha(ACCOUNT_TONE, 0.50)
                    } else {
                        color(LINE_STRONG)
                    },
                )
                .a11y_hidden()
                .child(text(badge_text).font(badge_style).color(if is_named {
                    color(ACCOUNT_TONE)
                } else {
                    color(SECONDARY)
                })),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(label(account.label.clone(), 12.5, 560.0, FOREGROUND).truncate())
                .child(
                    text(path_hint)
                        .font(TextStyle::new(10.5, 400.0).mono())
                        .color(color(MUTED))
                        .min_w(0.0)
                        .truncate_middle(),
                ),
        )
        .child(if let Some(tag) = &account.tag {
            row()
                .shrink()
                .min_w(0.0)
                .max_w(116.0)
                .h(18.0)
                .px(6.0)
                .gap(4.0)
                .center_y()
                .radius(4.0)
                .fill(color_alpha(ACCOUNT_TONE, 0.13))
                .border(1.0, color_alpha(ACCOUNT_TONE, 0.30))
                .child(
                    el().size(4.5, 4.5)
                        .radius(2.25)
                        .fill(color(ACCOUNT_TONE))
                        .a11y_hidden(),
                )
                .child(
                    text(tag.clone())
                        .font(TextStyle::new(10.0, 550.0).mono())
                        .color(color(ACCOUNT_TONE))
                        .min_w(0.0)
                        .truncate(),
                )
        } else {
            row()
                .h(18.0)
                .px(6.0)
                .center()
                .radius(4.0)
                .fill(color_alpha(0xffffff, 0.04))
                .border(1.0, color(LINE))
                .child(
                    text("default")
                        .font(TextStyle::new(10.0, 500.0).mono())
                        .color(color(SUBTLE)),
                )
        })
        .on_press_tx(move |state: &mut State, tx| {
            state.launch_launcher_account(agent, config_dir.clone(), tx);
        });
    if autofocus {
        item = item.autofocus();
    }
    item
}

fn quit_workbench_confirmation(state: &State) -> El {
    let active = state.active_session_count();
    let detail = if active > 0 {
        format!(
            "当前仍有 {active} 个运行中的终端。最小化到托盘可保持后台运行，完全退出将关闭 {APP_NAME} 及所有终端。"
        )
    } else {
        format!("最小化到托盘可随时从系统托盘图标唤回，完全退出将关闭 {APP_NAME}。")
    };
    let title = format!("退出 {APP_NAME}？");
    let dismiss = |state: &mut State, tx: &mut Tx| {
        state.quit_dialog = false;
        tx.instant();
    };
    col()
        .key("quit-workbench-overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(color_alpha(0x050608, 0.72))
        .child(
            col()
                .key("quit-workbench-dialog")
                .role("alertdialog")
                .label(title.clone())
                .modal_tx(false, dismiss)
                .w(420.0)
                .padding(20.0)
                .gap(14.0)
                .radius(14.0)
                .continuous_corners()
                .backdrop_blur(12.0)
                .fill(color_alpha(MODAL_BG, 0.96))
                .border_gradient(
                    1.0,
                    color_alpha(0xffffff, 0.16),
                    color_alpha(LINE_STRONG, 0.50),
                )
                .shadow(14.0, 36.0, color_alpha(0x000000, 0.65))
                .child(label(title, 16.0, 640.0, FOREGROUND).wrap())
                .child(label(detail, 13.0, 400.0, MUTED).wrap_anywhere())
                .child(
                    row()
                        .w_full()
                        .justify_end()
                        .gap(8.0)
                        .child(
                            button(
                                "quit-minimize-tray",
                                "最小化到托盘",
                                true,
                                |state, tx| {
                                    state.minimize_to_tray(tx);
                                },
                            )
                            .autofocus(),
                        )
                        .child(
                            button("quit-confirm-exit", "完全退出", false, |state, tx| {
                                state.flush_desk();
                                state.quit_dialog = false;
                                tx.quit();
                            })
                            .fill(color(CLOSE_FILL))
                            .hover(color(CLOSE_HOVER))
                            .border(1.0, color_alpha(DANGER, 0.42)),
                        ),
                ),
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
        .fill(color_alpha(0x050608, 0.72))
        .child(
            col()
                .key(format!("{key}-dialog"))
                .role("alertdialog")
                .label(title.clone())
                .modal_tx(false, dismiss)
                .w(400.0)
                .padding(20.0)
                .gap(14.0)
                .radius(14.0)
                .continuous_corners()
                .backdrop_blur(12.0)
                .fill(color_alpha(MODAL_BG, 0.96))
                .border_gradient(
                    1.0,
                    color_alpha(0xffffff, 0.16),
                    color_alpha(LINE_STRONG, 0.50),
                )
                .shadow(14.0, 36.0, color_alpha(0x000000, 0.65))
                .child(label(title, 16.0, 640.0, FOREGROUND).wrap())
                .child(label(detail, 13.0, 400.0, MUTED).wrap_anywhere())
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
                                .border(1.0, color_alpha(DANGER, 0.42)),
                        ),
                ),
        )
}

fn dialog_overlay(
    key: &str,
    title: &str,
    width: f32,
    dismiss: fn(&mut State, &mut Tx),
    contents: El,
) -> El {
    dialog_frame(key, title, width, contents.modal_tx(false, dismiss))
}

fn dialog_frame(key: &str, title: &str, width: f32, contents: El) -> El {
    col()
        .key(format!("{key}-overlay"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(color_alpha(0x050608, 0.72))
        .child(
            contents
                .key(format!("{key}-dialog"))
                .role("dialog")
                .label(title)
                .w(width)
                .padding(20.0)
                .gap(14.0)
                .radius(14.0)
                .continuous_corners()
                .backdrop_blur(12.0)
                .fill(color_alpha(MODAL_BG, 0.96))
                .border_gradient(
                    1.0,
                    color_alpha(0xffffff, 0.16),
                    color_alpha(LINE_STRONG, 0.50),
                )
                .shadow(14.0, 36.0, color_alpha(0x000000, 0.65)),
        )
}

fn quota_dialog(quota: &crate::quota::QuotaLabel) -> El {
    let close = |s: &mut State, tx: &mut Tx| {
        s.quota_details = None;
        if let Some(session) = s.selected_session() {
            tx.focus_when_shown(crate::terminal_view::terminal_key(session.id), false);
        }
        tx.instant();
    };
    dialog_frame(
        "quota",
        quota.scope,
        360.,
        col()
            .modal_tx(true, close)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(label(quota.scope, 15., 600., FOREGROUND).grow(1.))
                    .child(
                        el().key("close-quota")
                            .role("button")
                            .label("关闭")
                            .focusable(true)
                            .cursor(Cursor::Pointer)
                            .size(26., 26.)
                            .center()
                            .radius(6.)
                            .hover(color(HOVER))
                            .child(
                                icon(&LAUNCHER_CLOSE_ICON, 13.)
                                    .color(color(MUTED))
                                    .a11y_hidden(),
                            )
                            .on_press_tx(close),
                    ),
            )
            .children(quota.periods.iter().flatten().map(|p| {
                let pct = p
                    .remaining
                    .map_or(0.0, |n| f32::from(n).clamp(0.0, 100.0) / 100.0);
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        row()
                            .w_full()
                            .center_y()
                            .justify_between()
                            .child(
                                text(p.summary())
                                    .font(TextStyle::new(13., 550.).mono().features("'tnum' 1"))
                                    .color(color(FOREGROUND)),
                            )
                            .child(
                                text(p.detail())
                                    .font(TextStyle::new(11.5, 400.).features("'tnum' 1"))
                                    .color(color(MUTED)),
                            ),
                    )
                    .child(
                        el().w_full()
                            .h(4.0)
                            .radius(2.0)
                            .fill(color_alpha(0xffffff, 0.06))
                            .a11y_hidden()
                            .children((pct > 0.0).then(|| {
                                el().h_full()
                                    .w_frac(pct)
                                    .radius(2.0)
                                    .fill(color(quota_bar_tone(p.remaining)))
                            })),
                    )
            }))
            .child(el().w_full().h(1.).fill(color(LINE)))
            .child(label(&quota.update, 11.5, 400., MUTED).w_full()),
    )
}

fn settings_dialog(state: &State) -> El {
    if state.remote.panel {
        return mobile::panel(state);
    }
    let close = |state: &mut State, tx: &mut Tx| {
        state.settings_open = false;
        if state.section == Section::Terminal
            && let Some(session) = state.selected_session()
        {
            tx.focus_when_shown(crate::terminal_view::terminal_key(session.id), false);
        } else {
            tx.focus_when_shown("open-settings", false);
        }
        tx.instant();
    };
    let features = [
        (
            "项目与终端",
            "点击项目旁的「＋」，启动 Agent 或 PowerShell 终端。",
        ),
        (
            "任务状态",
            "底栏「待办」汇总待确认会话、异常与高优先级审查意见，可查看工作区变更。",
        ),
        ("提示词足迹", "点击终端右侧的提示词摘要，回看当时的输出。"),
        (
            "交接与审查",
            "右键空闲的 Agent 会话，将任务交给新会话或发起审查。",
        ),
        (
            "会话历史",
            "从顶栏打开「会话历史」，按 Agent 筛选并续接历史会话。",
        ),
    ];
    let content = col()
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .children(
                    state
                        .agent_icons
                        .as_ref()
                        .map(|icons| icons.workbench().size(38.0, 38.0)),
                )
                .child(
                    col()
                        .gap(3.0)
                        .grow(1.0)
                        .child(label(APP_NAME, 18.0, 660.0, FOREGROUND))
                        .child(label("Windows x64 多 Agent 工作台", 12.0, 400.0, MUTED)),
                )
                .child(label("当前版本", 12.0, 400.0, MUTED))
                .child(
                    text(concat!("v", env!("CARGO_PKG_VERSION")))
                        .key("settings-version")
                        .font(TextStyle::new(12.0, 560.0).mono())
                        .color(color(ACCENT_BRIGHT))
                        .px(8.0)
                        .py(4.0)
                        .radius(5.0)
                        .fill(color_alpha(ACCENT, 0.10)),
                ),
        )
        .child(el().w_full().h(1.0).fill(color(LINE)))
        .child(label("功能介绍", 14.0, 600.0, FOREGROUND))
        .children(features.into_iter().map(|(name, detail)| {
            row()
                .w_full()
                .gap(12.0)
                .child(label(name, 12.5, 500.0, FOREGROUND).w(76.0))
                .child(
                    label(detail, 12.5, 400.0, SECONDARY)
                        .w(0.0)
                        .grow(1.0)
                        .wrap(),
                )
        }))
        .child(el().w_full().h(1.0).fill(color(LINE)))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(14.0)
                .children(
                    [Status::Working, Status::Done, Status::Blocked]
                        .map(|status| status_chip(status, status_label(status), 450.0)),
                )
                .child(el().grow(1.0))
                .child(button(
                    "settings-mobile",
                    mobile::caption(state),
                    false,
                    |s, tx| {
                        s.remote.open_panel();
                        tx.instant();
                    },
                ))
                .child(button("settings-close", "关闭", true, close).autofocus()),
        );
    dialog_overlay("settings", "工作台设置", 520.0, close, content)
}

fn terminal_rename_dialog(rename: &TerminalRename, session: &Session) -> El {
    let title = "重命名终端";
    let default_name = session_title(
        session_agent(session),
        rename.id,
        session.auto_name.as_deref(),
    );
    let content = col()
        .child(label(title, 16.0, 640.0, FOREGROUND))
        .child(
            col()
                .gap(6.0)
                .child(label("终端名称", 12.0, 400.0, MUTED))
                .child(
                    row()
                        .w_full()
                        .h(34.0)
                        .px(10.0)
                        .center_y()
                        .radius(7.0)
                        .fill(color(CANVAS))
                        .border(1.0, color(LINE_STRONG))
                        .child(
                            text_input(&rename.name, TextStyle::new(12.5, 400.0))
                                .key("terminal-rename-name")
                                .label("终端名称")
                                .grow(1.0)
                                .min_w(0.0)
                                .py(4.0)
                                .color(color(FOREGROUND))
                                .placeholder(default_name, color(SUBTLE))
                                .autofocus()
                                .on_edit(|state: &mut State| {
                                    &mut state
                                        .terminal_rename
                                        .as_mut()
                                        .expect("rename dialog is open")
                                        .name
                                })
                                .on_submit(State::confirm_terminal_rename),
                        ),
                )
                .child(label("留空使用默认名称", 11.0, 400.0, MUTED)),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(button(
                    "terminal-rename-cancel",
                    "取消",
                    false,
                    State::dismiss_terminal_rename,
                ))
                .child(button(
                    "terminal-rename-confirm",
                    "保存",
                    true,
                    State::confirm_terminal_rename,
                )),
        );
    dialog_overlay(
        "terminal-rename",
        title,
        380.0,
        State::dismiss_terminal_rename,
        content,
    )
}

fn handover_dialog(state: &State, dialog: &HandoverDialog) -> El {
    let (key, title, description, target_label, goal_label, goal_placeholder) = match dialog
        .workflow
    {
        SessionWorkflow::Handover => (
            "handover",
            "交接至新会话",
            "自动向当前会话提炼「目标 / 已验证决策 / 精确路径」并叠加客观 Git 变更生成交接文档，完成后自动打开新会话并仅投递 1 行读取引导（终端不刷屏，顶部可随时打开交接文档）。",
            "目标 Agent（默认沿用当前，也可跨 Agent 接棒）",
            "下一阶段目标",
            "例如：进入编码阶段，或补齐跨平台回归测试",
        ),
        SessionWorkflow::Review => (
            "review",
            "发起审查",
            "由另一种 Agent 在原工作目录独立核对产物，报告问题和验证缺口。",
            "审查 Agent",
            "审查重点",
            "核对验收要求或检查边界条件",
        ),
    };
    let source = format!(
        "来源「{} · {}」",
        dialog.source_agent.label(),
        dialog.source_session_id
    );
    let content = col()
        .child(
            col()
                .gap(4.0)
                .child(label(title, 16.0, 640.0, FOREGROUND))
                .child(
                    label(source.clone(), 12.0, 400.0, MUTED)
                        .truncate()
                        .help_when_truncated(source),
                ),
        )
        .child(
            col()
                .w_full()
                .padding(11.0)
                .radius(8.0)
                .fill(color_alpha(ACCENT, 0.025))
                .border(1.0, color_alpha(ACCENT, 0.18))
                .child(label(description, 12.0, 400.0, MUTED).wrap()),
        )
        .child(
            col()
                .gap(7.0)
                .child(label(target_label, 12.0, 400.0, MUTED).wrap())
                .child(
                    row()
                        .w_full()
                        .gap(4.0)
                        .children(dialog.targets.iter().copied().map(|agent| {
                            handover_target_button(state, agent, dialog.target_agent == agent)
                        })),
                ),
        )
        .children(
            (dialog.target_agent == Agent::Codex && dialog.codex_accounts.len() > 1)
                .then(|| handover_codex_accounts(dialog)),
        )
        .child(
            col()
                .gap(7.0)
                .child(label(format!("{goal_label}（选填）"), 12.0, 400.0, MUTED))
                .child(
                    row()
                        .w_full()
                        .h(34.0)
                        .px(10.0)
                        .center_y()
                        .radius(7.0)
                        .fill(color(CANVAS))
                        .border(1.0, color(LINE_STRONG))
                        .child(
                            text_input(&dialog.next_goal, TextStyle::new(12.5, 400.0))
                                .key(format!("{key}-next-goal"))
                                .label(goal_label)
                                .grow(1.0)
                                .min_w(0.0)
                                .py(4.0)
                                .color(color(FOREGROUND))
                                .placeholder(goal_placeholder, color(SUBTLE))
                                .on_edit(|state: &mut State| {
                                    &mut state
                                        .handover_dialog
                                        .as_mut()
                                        .expect("handover dialog is open")
                                        .next_goal
                                }),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(button(
                    format!("{key}-dialog-cancel"),
                    "取消",
                    false,
                    dismiss_handover_dialog,
                ))
                .child(button(
                    format!("{key}-confirm"),
                    title,
                    true,
                    State::confirm_handover,
                )),
        );
    dialog_overlay(
        key,
        title,
        (state.window_width - 32.0).clamp(0.0, 520.0),
        dismiss_handover_dialog,
        content,
    )
}

fn handover_codex_accounts(dialog: &HandoverDialog) -> El {
    let title = if dialog.source_agent == Agent::Codex {
        "目标 Codex 账号（默认沿用当前账号）"
    } else {
        "目标 Codex 账号"
    };
    col()
        .w_full()
        .gap(7.0)
        .child(label(title, 12.0, 400.0, MUTED).wrap())
        .child(
            col()
                .key("handover-codex-accounts")
                .w_full()
                .max_h(144.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(12.0)
                .child(
                    col()
                        .w_full()
                        .gap(6.0)
                        .children(dialog.codex_accounts.chunks(2).map(|accounts| {
                            row()
                                .w_full()
                                .gap(6.0)
                                .children(accounts.iter().map(|account| {
                                    let home = account.config_dir.as_deref();
                                    let selected =
                                        same_codex_home(dialog.target_codex_home.as_deref(), home);
                                    let current = dialog.source_agent == Agent::Codex
                                        && same_codex_home(
                                            dialog.source_codex_home.as_deref(),
                                            home,
                                        );
                                    handover_codex_account_button(account, selected, current)
                                }))
                                .children((accounts.len() == 1).then(|| el().grow(1.0)))
                        })),
                ),
        )
}

fn handover_codex_account_button(account: &AgentAccount, selected: bool, current: bool) -> El {
    let config_dir = account.config_dir.clone();
    let (fill, border, accent) = if selected {
        (
            color_alpha(ACCENT, 0.08),
            color_alpha(ACCENT, 0.52),
            ACCENT_BRIGHT,
        )
    } else {
        (color(CANVAS), color(LINE), SECONDARY)
    };
    row()
        .key(format!("handover-codex-account-{}", account.id))
        .role("radio")
        .label(if current {
            format!("{}（当前）", account.label)
        } else {
            account.label.clone()
        })
        .help(account.path_hint.clone())
        .focusable(true)
        .focus_selected(selected)
        .grow(1.0)
        .min_w(0.0)
        .h(44.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(7.0)
        .cursor(Cursor::Pointer)
        .fill(fill)
        .border(1.0, border)
        .hover(if selected {
            color_alpha(ACCENT, 0.20)
        } else {
            color(HOVER)
        })
        .child(
            el().size(24.0, 24.0)
                .center()
                .radius(5.0)
                .fill(color_alpha(accent, 0.10))
                .a11y_hidden()
                .child(label(
                    account.badge.as_deref().unwrap_or("默"),
                    11.0,
                    600.0,
                    accent,
                )),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(label(account.label.clone(), 12.0, 560.0, accent).truncate())
                .child(
                    text(account.path_hint.clone())
                        .font(TextStyle::new(10.5, 400.0).mono())
                        .color(color(MUTED))
                        .truncate_middle(),
                ),
        )
        .children(current.then(|| label("当前", 10.5, 500.0, MUTED)))
        .on_press_tx(move |state: &mut State, tx| {
            state.set_handover_codex_home(config_dir.clone());
            tx.instant();
        })
}

fn handover_target_button(state: &State, agent: Agent, selected: bool) -> El {
    let (fill, border) = if selected {
        (color_alpha(ACCENT, 0.065), color_alpha(ACCENT, 0.42))
    } else {
        (color(CANVAS), color(LINE))
    };
    let width = match agent {
        Agent::Antigravity => 98.0,
        Agent::Codex => 74.0,
        Agent::Claude => 108.0,
        Agent::OpenCode => 88.0,
        Agent::Kimi => 86.0,
    };
    row()
        .key(format!("handover-target-{}", agent.history_key()))
        .role("radio")
        .label(agent.label())
        .focusable(true)
        .focus_selected(selected)
        .size(width, 34.0)
        .px(4.0)
        .gap(4.0)
        .center()
        .radius(7.0)
        .cursor(Cursor::Pointer)
        .fill(fill)
        .border(1.0, border)
        .hover(if selected {
            color_alpha(ACCENT, 0.20)
        } else {
            color(HOVER)
        })
        .child(
            el().size(15.0, 15.0).children(
                state
                    .agent_icons
                    .as_ref()
                    .map(|icons| icons.view(agent, 15.0)),
            ),
        )
        .child(
            label(
                agent.label(),
                11.5,
                if selected { 600.0 } else { 450.0 },
                if selected { ACCENT_BRIGHT } else { SECONDARY },
            )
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
        .child(label(doc.title.clone(), 16.0, 640.0, FOREGROUND))
        .children(
            (!doc.path.as_os_str().is_empty()).then(|| path_label(doc.path.display().to_string())),
        )
        .child(
            col()
                .key("handover-document-text")
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .padding(12.0)
                .radius(8.0)
                .fill(color(CANVAS))
                .border(1.0, color(LINE))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    label(doc.content.clone(), 12.5, 400.0, SECONDARY)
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
                .child(button("handover-close-document", "关闭", true, close)),
        );
    dialog_overlay(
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
            .help(format!(
                "{} 的{}",
                fallback.project_root.display(),
                fallback.workflow.summary_label()
            )),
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

fn watch_priority(status: Option<Status>) -> u8 {
    match status {
        Some(Status::Blocked) => 0,
        Some(Status::Working) => 1,
        Some(Status::Done) => 2,
        Some(Status::Ready) => 3,
        None => 4,
    }
}

fn collect_watch_sessions(state: &State, current_id: u64, current_project: usize) -> Vec<&Session> {
    let mut others = state
        .sessions
        .iter()
        .filter(|session| session.id != current_id && session.process.is_some())
        .collect::<Vec<_>>();
    others.sort_by(|a, b| {
        watch_priority(session_status(a))
            .cmp(&watch_priority(session_status(b)))
            .then_with(|| (b.project == current_project).cmp(&(a.project == current_project)))
            .then_with(|| b.id.cmp(&a.id))
    });
    others
}

fn terminals(state: &State, workspace_avail: f32) -> El {
    let body = col().key("terminals").grow(1.0).w_full().min_h(0.0);
    let Some(selected) = state.selected_session() else {
        return body.child(empty_panel("暂无运行中的终端", ""));
    };
    let id = selected.id;
    let external = state.selected_session_external_target();
    let prompt_count = selected.display.prompt_count();
    let has_outline_data = prompt_count > 0 || selected.display.is_viewing_context();
    let other_sessions = collect_watch_sessions(state, id, selected.project);
    let other_count = other_sessions.len();
    let compact = workspace_avail < WATCH_INLINE_MIN;
    let show_watch = other_count > 0
        && if compact {
            state.watch_popup
        } else {
            state.parallel_watch_open
        };
    let show_outline = has_outline_data
        && state
            .outline_open
            .unwrap_or(!show_watch && state.outline_visible());
    let watch_width = if compact {
        (workspace_avail * 0.45).clamp(255.0, 318.0)
    } else {
        (workspace_avail * 0.26).clamp(242.0, 312.0)
    };
    let body = body.on_layout(move |state: &mut State, [_, _, w, _]| {
        state.compact_workspace = w < WATCH_INLINE_MIN;
        if !state.compact_workspace || other_count == 0 {
            state.watch_popup = false;
        }
    });
    let main_width = if show_watch && !compact {
        workspace_avail - watch_width - PARALLEL_WATCH_GAP
    } else {
        workspace_avail
    };
    let dense = main_width < 560.0 || (selected.workflow_doc.is_some() && main_width < 665.0);
    let previous = state
        .previous_session
        .filter(|&old| old != id && state.sessions.iter().any(|s| s.id == old));
    let trail_layout = if state.sidebar_collapsed
        || compact
        || (show_watch && workspace_avail < TRAIL_SIDE_MIN_WORKSPACE)
    {
        TrailLayout::Bottom
    } else {
        TrailLayout::Side
    };
    let has_side_panel =
        (show_watch && !compact) || (show_outline && trail_layout == TrailLayout::Side);
    let main_terminal = col()
        .key("terminal-main-card")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .fill(color(CANVAS))
        .border(1.0, color(LINE))
        .children(external.map(|target| external_project_banner(state, target)))
        .child(
            row()
                .key("terminal-actions")
                .w_full()
                .h(38.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .fill(color(0x0e1014))
                .border_sides([0.0, 0.0, 1.0, 0.0], color(LINE))
                .children(previous.map(|old| {
                    row()
                        .key("return-session")
                        .role("button")
                        .focusable(true)
                        .label(format!("返回会话 #{old}"))
                        .help(format!("返回会话 #{old}"))
                        .cursor(Cursor::Pointer)
                        .h(26.0)
                        .px(5.0)
                        .gap(4.0)
                        .radius(6.0)
                        .center_y()
                        .hover(color(HOVER))
                        .child(icon(&LAUNCHER_BACK_ICON, 14.0).color(color(MUTED)))
                        .children(
                            (!dense).then(|| label(format!("返回 #{old}"), 11.5, 420.0, SECONDARY)),
                        )
                        .on_press_tx(move |s: &mut State, tx| s.select_session(old, tx))
                }))
                .children(
                    (!dense
                        && previous.is_none()
                        && selected.workflow_doc.is_none()
                        && !selected.display.is_replaying())
                    .then(|| {
                        row()
                            .center_y()
                            .gap(6.0)
                            .child(terminal_mark(MUTED))
                            .child(label("PowerShell", 11.5, 400.0, MUTED))
                    }),
                )
                .child(el().grow(1.0).min_w(0.0))
                .children(selected.workflow_doc.as_ref().map(|(workflow, _)| {
                    button(
                        "handover-open-document",
                        workflow.document_label(),
                        false,
                        move |state, _| state.open_workflow_doc(id),
                    )
                    .h(26.0)
                    .px(9.0)
                }))
                .children((selected.display.is_replaying() && !show_outline).then(|| {
                    button("toolbar-return-live", "返回实时", true, move |s, tx| {
                        s.scroll(id, 0);
                        tx.focus(crate::terminal_view::terminal_key(id), false);
                        tx.instant();
                    })
                    .h(26.0)
                    .px(9.0)
                    .help("退出回看模式并返回实时终端输出（Esc）")
                }))
                .children((other_count > 0 || show_watch).then(|| {
                    row()
                        .key("toggle-parallel-watch")
                        .role("button")
                        .label("切换并行监看")
                        .help("在右侧实时监看其他活跃终端输出，点击卡片切换")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .h(26.0)
                        .px(8.0)
                        .gap(5.0)
                        .center_y()
                        .radius(6.0)
                        .continuous_corners()
                        .fill(if show_watch {
                            color_alpha(ACCENT, 0.065)
                        } else {
                            color(RAISED)
                        })
                        .hover(if show_watch {
                            color_alpha(ACCENT, 0.115)
                        } else {
                            color(HOVER)
                        })
                        .border(
                            1.0,
                            if show_watch {
                                color_alpha(ACCENT, 0.36)
                            } else {
                                color(LINE)
                            },
                        )
                        .child(
                            icon(&PARALLEL_WATCH_ICON, 13.5)
                                .color(color(if show_watch { ACCENT_BRIGHT } else { MUTED }))
                                .a11y_hidden(),
                        )
                        .child(label(
                            "并行监看",
                            11.5,
                            400.0,
                            if show_watch { ACCENT_BRIGHT } else { SECONDARY },
                        ))
                        .children(
                            (!dense)
                                .then(|| count_chip(other_count.to_string(), show_watch, 500.0)),
                        )
                        .on_press(State::toggle_parallel_watch)
                }))
                .children(has_outline_data.then(|| {
                    row()
                        .key("toggle-command-outline")
                        .role("button")
                        .label("切换提示词足迹")
                        .help("展开或收起当前终端已提交的提示词")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .h(26.0)
                        .px(8.0)
                        .gap(5.0)
                        .center_y()
                        .radius(6.0)
                        .continuous_corners()
                        .fill(if show_outline {
                            color_alpha(ACCENT, 0.065)
                        } else {
                            color(RAISED)
                        })
                        .hover(if show_outline {
                            color_alpha(ACCENT, 0.115)
                        } else {
                            color(HOVER)
                        })
                        .border(
                            1.0,
                            if show_outline {
                                color_alpha(ACCENT, 0.36)
                            } else {
                                color(LINE)
                            },
                        )
                        .children((!dense).then(|| {
                            icon(&TRAIL_ICON, 14.0)
                                .color(color(if show_outline { ACCENT_BRIGHT } else { MUTED }))
                                .a11y_hidden()
                        }))
                        .child(label(
                            "提示词足迹",
                            11.5,
                            400.0,
                            if show_outline {
                                ACCENT_BRIGHT
                            } else {
                                SECONDARY
                            },
                        ))
                        .children(
                            (!dense)
                                .then(|| count_chip(prompt_count.to_string(), show_outline, 500.0)),
                        )
                        .on_press(move |s: &mut State| {
                            s.outline_open = Some(!show_outline);
                        })
                }))
                .child(terminal_copy_button(selected, dense)),
        )
        .child(terminal_view_with_trail_layout(
            &selected.display,
            (id, show_outline, trail_layout),
            move |state: &mut State, bytes| state.input(id, bytes),
            move |state: &mut State, cols, rows| {
                // The parent's layout has the measured width before the next view pass.
                // Never shrink the PTY for a side panel that is about to disappear.
                if !has_side_panel || !state.compact_workspace {
                    state.resize(id, cols, rows);
                }
            },
            move |state: &mut State, lines| state.scroll(id, lines),
            move |state: &mut State| state.terminal_display_mut(id),
            move |state: &mut State, link, tx| state.open_terminal_link(id, link, tx),
        ));
    let strip = compact
        && workspace_avail >= 505.0
        && !state.pending_strip_hidden
        && !selected.display.is_replaying()
        && other_sessions
            .iter()
            .any(|s| session_status(s) == Some(Status::Blocked));
    let main_terminal =
        main_terminal.children(strip.then(|| pending_strip(state, &other_sessions)));
    if show_watch && compact {
        body.child(main_terminal).child(
            col().absolute(0.0, 0.0).w_full().h_full().pt(39.0).child(
                parallel_watch_panel(state, &other_sessions, watch_width)
                    .self_end()
                    .shadow(12.0, 30.0, color_alpha(0, 0.65))
                    .modal_tx(true, |s: &mut State, tx| {
                        s.watch_popup = false;
                        tx.focus_when_shown("toggle-parallel-watch", false);
                    }),
            ),
        )
    } else if show_watch {
        body.child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(PARALLEL_WATCH_GAP)
                .child(main_terminal)
                .child(parallel_watch_panel(state, &other_sessions, watch_width)),
        )
    } else {
        body.child(main_terminal)
    }
}

fn approval_summary(line: &str) -> &str {
    let prompt = line.trim_start_matches(['◆', '◇', '›', ' ']);
    [
        "是否允许执行 ",
        "是否允许运行 ",
        "Allow running ",
        "Allow executing ",
    ]
    .into_iter()
    .find_map(|prefix| prompt.strip_prefix(prefix))
    .and_then(|text| text.strip_suffix(['？', '?']))
    .map(str::trim)
    .filter(|command| !command.is_empty())
    .unwrap_or(line)
}

fn latest_preview(session: &Session) -> &str {
    let last = session
        .display
        .watch_preview()
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_else(|| session_status_label(session_status(session)));
    if session_status(session) == Some(Status::Blocked) {
        approval_summary(last)
    } else {
        last
    }
}

fn pending_strip(state: &State, sessions: &[&Session]) -> El {
    let items = sessions
        .iter()
        .filter(|s| session_status(s) == Some(Status::Blocked))
        .take(2)
        .map(|s| {
            let id = s.id;
            let agent = session_agent(s);
            let name = agent.map_or("PowerShell", Agent::label);
            let snippet = latest_preview(s);
            let hint = format!(
                "切换到 {} · {name} #{id}\n{}",
                session_project_name(state, s),
                s.display.watch_preview()
            );
            row()
                .key(format!("pending-strip-{id}"))
                .role("button")
                .label(hint.clone())
                .help(hint)
                .cursor(Cursor::Pointer)
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .h(28.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .fill(color(CONFIRM_FILL))
                .hover(color(0x35271c))
                .border(1.0, color(0x513c28))
                .child(session_icon(state, agent, 15.0))
                .child(label(name, 11.5, 450.0, SECONDARY))
                .child(
                    text(snippet.to_owned())
                        .font(TextStyle::new(11.5, 400.0).mono())
                        .color(color(CONFIRM))
                        .min_w(0.0)
                        .grow(1.0)
                        .truncate(),
                )
                .child(icon(&ARROW_RIGHT_ICON, 12.0).color(color(MUTED)))
                .on_press_tx(move |s: &mut State, tx| s.select_session(id, tx))
        });
    row()
        .key("pending-strip")
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .fill(color(SIDEBAR))
        .border_sides([1.0, 0.0, 0.0, 0.0], color(LINE))
        .child(
            row()
                .key("strip-open-queue")
                .role("button")
                .label("查看待确认队列")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.0)
                .center_y()
                .child(sidebar_status_chip(Some(Status::Blocked), false))
                .on_press(State::open_pending_queue),
        )
        .children(items)
        .child(
            el().key("hide-pending-strip")
                .role("button")
                .label("收起待确认摘要")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(24.0, 24.0)
                .center()
                .radius(5.0)
                .hover(color(HOVER))
                .child(icon(&LAUNCHER_CLOSE_ICON, 12.0).color(color(MUTED)))
                .on_press(|s: &mut State| s.pending_strip_hidden = true),
        )
}

fn parallel_watch_panel(state: &State, sessions: &[&Session], width: f32) -> El {
    let mut cards = col().w_full().gap(6.0);
    for group in sessions.chunk_by(|a, b| session_status(a) == session_status(b)) {
        let status = session_status(group[0]);
        cards = cards
            .child(
                row()
                    .w_full()
                    .h(23.0)
                    .center_y()
                    .justify_between()
                    .key(format!("watch-group-{}", watch_priority(status)))
                    .child(sidebar_status_chip(status, false))
                    .child(
                        text(group.len().to_string())
                            .font(TextStyle::new(11.0, 400.0).mono())
                            .color(color(MUTED)),
                    ),
            )
            .children(group.iter().map(|s| watch_card(state, s)));
    }
    col()
        .key("parallel-watch-panel")
        .w(width)
        .min_w(width)
        .h_full()
        .min_h(0.0)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .fill(color(0x101217))
        .border(1.0, color(LINE))
        .child(
            row()
                .w_full()
                .h(38.0)
                .px(11.0)
                .gap(7.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], color(LINE))
                .child(
                    icon(&PARALLEL_WATCH_ICON, 15.0)
                        .color(color(SECONDARY))
                        .a11y_hidden(),
                )
                .child(label("并行监看", 12.5, 600.0, FOREGROUND))
                .child(count_chip(sessions.len().to_string(), false, 500.0))
                .child(el().grow(1.0))
                .child(
                    el().key("close-parallel-watch")
                        .role("button")
                        .label("关闭并行监看")
                        .help("关闭并行监看面板")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(24.0, 24.0)
                        .center()
                        .radius(5.0)
                        .hover(color(HOVER))
                        .child(
                            icon(&LAUNCHER_CLOSE_ICON, 12.0)
                                .color(color(MUTED))
                                .a11y_hidden(),
                        )
                        .on_press_tx(|s: &mut State, tx| {
                            s.toggle_parallel_watch();
                            tx.focus_when_shown("toggle-parallel-watch", false);
                        }),
                ),
        )
        .child(
            col()
                .key("parallel-watch-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(10.0)
                .py(6.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(cards),
        )
        .child(
            row()
                .w_full()
                .h(36.0)
                .px(11.0)
                .center_y()
                .justify_between()
                .border_sides([1.0, 0.0, 0.0, 0.0], color(LINE))
                .child(inbox::entry(state, "watch-inbox"))
                .children(
                    sessions
                        .iter()
                        .any(|s| session_status(s) == Some(Status::Blocked))
                        .then(|| {
                            row()
                                .key("watch-open-queue")
                                .role("button")
                                .label("打开待确认队列")
                                .cursor(Cursor::Pointer)
                                .focusable(true)
                                .center_y()
                                .h(26.0)
                                .px(6.0)
                                .radius(5.0)
                                .hover(color(HOVER))
                                .child(label("待确认队列", 11.0, 450.0, CONFIRM))
                                .on_press(State::open_pending_queue)
                        }),
                ),
        )
}

fn watch_card(state: &State, session: &Session) -> El {
    let id = session.id;
    let agent = session_agent(session);
    let status = session_status(session);
    let blocked = status == Some(Status::Blocked);
    let name = session
        .title()
        .unwrap_or_else(|| agent.map_or("PowerShell", Agent::label));
    let project = session_project_name(state, session);
    let preview = session.display.watch_preview();
    let last = latest_preview(session);
    let before = preview
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .nth(1);
    let description = format!(
        "{project} · {name} #{id} · {}",
        session_status_label(status)
    );
    col()
        .key(format!("watch-card-{id}"))
        .role("button")
        .label(format!("切换到 {description}"))
        .help(format!("{description}\n{preview}"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .min_w(0.0)
        .px(10.0)
        .py(9.0)
        .gap(6.0)
        .radius(8.0)
        .continuous_corners()
        .fill(color(if blocked { 0x221d19 } else { 0x16191f }))
        .hover(color(if blocked { 0x32271e } else { HOVER }))
        .border(1.0, color(if blocked { 0x573f29 } else { 0x292d36 }))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    el().size(21.0, 21.0)
                        .center()
                        .radius(6.0)
                        .fill(color(CANVAS))
                        .border(1.0, color(LINE))
                        .child(session_icon(state, agent, 15.0)),
                )
                .child(
                    label(name, 12.5, 580.0, FOREGROUND)
                        .min_w(0.0)
                        .shrink()
                        .truncate(),
                )
                .child(
                    text(format!("#{id}"))
                        .font(TextStyle::new(11.0, 400.0).mono())
                        .color(color(MUTED)),
                )
                .child(el().grow(1.0))
                .children(
                    session
                        .account()
                        .map(|a| account_tag_pill(format!("watch-account-{id}"), &a, 70.0, 450.0)),
                ),
        )
        .child(
            row().w_full().gap(5.0).center_y().child(
                label(project, 11.0, 420.0, MUTED)
                    .min_w(0.0)
                    .grow(1.0)
                    .truncate(),
            ),
        )
        .children(
            before
                .filter(|_| blocked)
                .map(|line| label(line, 11.5, 400.0, SECONDARY).w_full().truncate()),
        )
        .child(if blocked {
            row()
                .w_full()
                .h(28.0)
                .gap(5.0)
                .px(7.0)
                .center_y()
                .radius(5.0)
                .fill(color(0x121110))
                .child(terminal_mark(MUTED))
                .child(
                    text(last.to_owned())
                        .font(TextStyle::new(11.5, 400.0).mono())
                        .color(color(0xe9c89f))
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate_middle(),
                )
                .child(icon(&ARROW_RIGHT_ICON, 12.0).color(color(MUTED)))
        } else {
            label(last, 12.0, 400.0, SECONDARY).w_full().truncate()
        })
        .on_press_tx(move |s: &mut State, tx| s.select_session(id, tx))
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
        .fill(color_alpha(ACCENT, 0.08))
        .border_sides([0.0, 0.0, 1.0, 0.0], color_alpha(ACCENT, 0.20))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .child(
                    el().size(6.0, 6.0)
                        .radius(3.0)
                        .fill(color(ACCENT_BRIGHT))
                        .a11y_hidden(),
                )
                .child(
                    label(summary.clone(), 12.0, 520.0, FOREGROUND)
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
                true,
                move |s, tx| s.switch_session_to_external_project(session_id, tx),
            )
            .h(25.0)
            .px(9.0)
            .help(action_help)
            .disabled(state.catalog_busy),
        )
}

fn session_agent(session: &Session) -> Option<Agent> {
    session.agent.map(|(agent, _)| agent)
}

fn session_project_name(state: &State, session: &Session) -> String {
    state
        .catalog
        .projects
        .get(session.project)
        .map(Project::name)
        .unwrap_or_else(|| {
            let dir = session.working_dir();
            dir.file_name()
                .unwrap_or(dir.as_os_str())
                .to_string_lossy()
                .into_owned()
        })
}

fn session_title(agent: Option<Agent>, id: u64, custom_name: Option<&str>) -> String {
    match custom_name {
        Some(name) => name.to_owned(),
        None => format!("{} · {id}", agent.map_or("PowerShell", Agent::label)),
    }
}

fn session_icon(state: &State, agent: Option<Agent>, size: f32) -> El {
    agent
        .and_then(|agent| {
            state
                .agent_icons
                .as_ref()
                .map(|icons| icons.view(agent, size))
        })
        .unwrap_or_else(|| terminal_mark(MUTED))
        .a11y_hidden()
}

fn close_terminal_button(id: u64, name: &str, confirming: bool) -> El {
    el().key(format!("close-terminal-{id}"))
        .role("button")
        .label(format!("关闭 {name}"))
        .help("关闭会话")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .paint_order(2)
        .pin(None, Some(12.0), Some(6.0), None)
        .size(20.0, 20.0)
        .center()
        .radius(4.0)
        .continuous_corners()
        .fill(if confirming {
            color(CLOSE_FILL)
        } else {
            color(0x232832)
        })
        .hover(color(CLOSE_HOVER))
        .group_opacity(if confirming { 1.0 } else { 0.0 }, 1.0)
        .child(
            canvas(
                Shape::new()
                    .stroke([[3.0, 3.0], [8.0, 8.0]], 1.25, color(MUTED))
                    .stroke([[8.0, 3.0], [3.0, 8.0]], 1.25, color(MUTED)),
            )
            .size(11.0, 11.0)
            .a11y_hidden(),
        )
        .on_press_tx(move |state: &mut State, tx| {
            state.ask_close(id);
            tx.instant();
        })
}

fn terminal_copy_button(session: &Session, dense: bool) -> El {
    let id = session.id;
    let has_selection = session.display.has_selection();
    let copy_label = if has_selection {
        "复制选中文字"
    } else {
        "复制屏幕"
    };
    row()
        .key("copy-terminal")
        .role("button")
        .label(copy_label)
        .help(copy_label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(if dense { 30.0 } else { 112.0 })
        .h(26.0)
        .gap(6.0)
        .radius(6.0)
        .center()
        .fill(if has_selection {
            color_alpha(ACCENT, 0.12)
        } else {
            color(RAISED)
        })
        .border(
            1.0,
            color(if has_selection {
                ACCENT_LINE
            } else {
                LINE_STRONG
            }),
        )
        .hover(color(HOVER))
        .child(icon(&COPY_ICON, 14.0).color(color(if has_selection {
            ACCENT_BRIGHT
        } else {
            MUTED
        })))
        .children((!dense).then(|| {
            label(
                copy_label,
                11.5,
                450.0,
                if has_selection {
                    ACCENT_BRIGHT
                } else {
                    SECONDARY
                },
            )
        }))
        .on_press_tx(move |s: &mut State, tx| {
            if let Some(display) = s.terminal_display_mut(id) {
                tx.copy(display.selected_text().unwrap_or_else(|| display.text()));
            }
        })
}

fn history_filter_pill(key: &str, title: &str, active: bool, target: Option<String>) -> El {
    row()
        .key(key)
        .role("button")
        .label(format!("筛选 {title}"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(24.0)
        .px(8.0)
        .center()
        .radius(6.0)
        .continuous_corners()
        .fill(if active {
            color_alpha(ACCENT, 0.06)
        } else {
            Color::TRANSPARENT
        })
        .hover(if active {
            color_alpha(ACCENT, 0.10)
        } else {
            color_alpha(0xffffff, 0.03)
        })
        .border(
            1.0,
            if active {
                color_alpha(ACCENT, 0.34)
            } else {
                Color::TRANSPARENT
            },
        )
        .child(label(
            title,
            11.5,
            if active { 560.0 } else { 450.0 },
            if active { ACCENT_BRIGHT } else { MUTED },
        ))
        .on_press(move |state: &mut State| {
            state.history_agent_filter = target.clone();
            state.select_history_page(0);
        })
}

fn history(state: &State) -> El {
    let recording = state.selected_recording_status();
    let count = if state.history_delete_busy {
        "正在删除会话历史…".to_owned()
    } else if state.history_fork_busy {
        "正在核验目标 Codex 账号…".to_owned()
    } else if state.history_search.pending() {
        "正在搜索对话…".to_owned()
    } else {
        let base = match &state.history {
            History::Ready(snapshot) => {
                let matched = snapshot
                    .conversations
                    .iter()
                    .enumerate()
                    .filter(|(index, conv)| state.matches_history(*index, conv))
                    .count();
                if snapshot.limited {
                    format!("近期记录 · {matched} 个会话")
                } else {
                    format!("{matched} 个会话")
                }
            }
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
    let filter_pills: Vec<El> = match &state.history {
        History::Ready(snapshot) if !snapshot.conversations.is_empty() => {
            let mut present = Vec::new();
            for conv in &snapshot.conversations {
                if !present
                    .iter()
                    .any(|existing: &String| existing == &conv.agent)
                {
                    present.push(conv.agent.clone());
                }
            }
            if present.len() > 1 || state.history_agent_filter.is_some() {
                let mut pills = Vec::with_capacity(present.len() + 1);
                pills.push(history_filter_pill(
                    "history-filter-all",
                    "全部",
                    state.history_agent_filter.is_none(),
                    None,
                ));
                for agent_id in present {
                    let title = history_agent(&agent_id).0.to_owned();
                    let active = state.history_agent_filter.as_deref() == Some(agent_id.as_str());
                    let key = format!("history-filter-{agent_id}");
                    pills.push(history_filter_pill(&key, &title, active, Some(agent_id)));
                }
                pills
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    col()
        .key("history")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(10.0)
        .continuous_corners()
        .clip_rounded(10.0)
        .fill(color(CANVAS))
        .border(1.0, color(LINE))
        .child(
            row()
                .w_full()
                .h(38.0)
                .px(12.0)
                .gap(8.0)
                .center_y()
                .fill(color(SIDEBAR))
                .border_sides([0.0, 0.0, 1.0, 0.0], color(LINE))
                .child(
                    label(
                        if count.is_empty() {
                            "会话历史".to_owned()
                        } else {
                            count
                        },
                        12.0,
                        580.0,
                        SECONDARY,
                    )
                    .min_w(0.0)
                    .shrink()
                    .truncate(),
                )
                .child(if filter_pills.is_empty() {
                    el().grow(1.0).min_w(0.0)
                } else {
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(6.0)
                        .center_y()
                        .child(
                            el().w(1.0)
                                .h(12.0)
                                .fill(color_alpha(0xffffff, 0.11))
                                .a11y_hidden(),
                        )
                        .child(
                            row()
                                .grow(1.0)
                                .min_w(0.0)
                                .scroll_x()
                                .child(row().gap(4.0).center_y().children(filter_pills)),
                        )
                })
                .child(
                    button("refresh-history", "刷新", false, |s, _| {
                        s.refresh_history()
                    })
                    .h(26.0)
                    .px(9.0),
                ),
        )
        .children(recording_error.map(|error| {
            row()
                .key("history-recording-error")
                .w_full()
                .px(16.0)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .fill(color_alpha(DANGER, 0.10))
                .border_sides([0.0, 0.0, 1.0, 0.0], color_alpha(DANGER, 0.24))
                .child(
                    label(
                        format!("项目对话采集未就绪：{error}（修复后点击「刷新」重试）"),
                        12.0,
                        450.0,
                        DANGER,
                    )
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
                )
        }))
        .child(match &state.history {
            History::Empty => empty_panel("暂无会话历史", empty_detail),
            History::Loading => empty_panel("正在读取对话", ""),
            History::Error(error) => empty_panel("无法读取项目会话历史", error),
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
    let filtered = conversations
        .iter()
        .enumerate()
        .filter(|(i, conv)| state.matches_history(*i, conv));
    let count = filtered.clone().count();
    let offset = state.history_page * HISTORY_PAGE;
    let rows = filtered
        .skip(offset)
        .take(HISTORY_PAGE)
        .map(|(index, conversation)| conversation_row(state, index, conversation));
    let list = col()
        .w_frac(0.30)
        .min_w(168.0)
        .max_w(300.0)
        .h_full()
        .min_h(0.0)
        .gap(8.0)
        .padding(8.0)
        .fill(color(SIDEBAR))
        .border_sides([0.0, 1.0, 0.0, 0.0], color(LINE))
        .child(
            row()
                .w_full()
                .h(31.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(7.0)
                .fill(color(CANVAS))
                .border(1.0, color(LINE_STRONG))
                .child(icon(&LOCATE_ICON, 14.0).color(color(MUTED)).a11y_hidden())
                .child(
                    text_input(&state.history_search.query, TextStyle::new(12.0, 400.0))
                        .key("history-search")
                        .label("搜索会话历史")
                        .help("搜索会话编号、标题和消息正文")
                        .placeholder("搜索会话历史", color(MUTED))
                        .grow(1.0)
                        .min_w(0.0)
                        .color(color(FOREGROUND))
                        .on_edit(|s: &mut State| &mut s.history_search.query)
                        .on_input_change(|s: &mut State, _| s.update_history_search())
                        .on_input_key(|s: &mut State, e, _| {
                            if e.key != rune::Key::Escape || s.history_search.query.text.is_empty()
                            {
                                return false;
                            }
                            s.history_search.query = Default::default();
                            s.update_history_search();
                            true
                        }),
                )
                .children((!state.history_search.query.text.is_empty()).then(|| {
                    button("clear-history-query", "×", false, |s, tx| {
                        s.history_search.query = Default::default();
                        s.update_history_search();
                        tx.focus("history-search", true);
                    })
                    .h(20.0)
                    .px(5.0)
                    .label("清除对话搜索")
                })),
        )
        .children(
            state
                .history_search
                .hits
                .as_ref()
                .filter(|h| h.unreadable > 0)
                .map(|hits| {
                    label(
                        format!("{} 个会话的正文未能读取，请刷新重试", hits.unreadable),
                        11.0,
                        450.0,
                        CONFIRM,
                    )
                    .w_full()
                    .wrap_anywhere()
                }),
        )
        .children((count == 0 && !state.history_search.pending()).then(|| {
            button("reset-history-filters", "清除筛选", false, |s, _| {
                s.history_agent_filter = None;
                s.history_search.query = Default::default();
                s.update_history_search();
            })
        }))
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
            count.div_ceil(HISTORY_PAGE),
            State::select_history_page,
        ));
    row().w_full().grow(1.0).min_h(0.0).child(list).child(
        match state
            .conversation
            .and_then(|index| Some((index, conversations.get(index)?)))
        {
            Some((index, conversation)) => {
                if let Some(error) = state.history_message_error.as_deref() {
                    empty_panel("无法读取对话正文", error)
                } else if !conversation.messages_loaded() {
                    empty_panel("正在读取对话正文", "")
                } else if let Some((message_index, page)) = state.message_detail
                    && let Some(message) = conversation.messages.get(message_index)
                {
                    message_detail(index, message_index, message, page)
                } else {
                    conversation_detail(state, index, conversation, snapshot.limited)
                }
            }
            None if state.history_search.pending() => empty_panel("正在搜索对话…", ""),
            None if count == 0 => empty_panel("没有匹配的对话", "可修改关键词或清除筛选"),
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
        .h(54.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .hover_group()
        .radius(8.0)
        .continuous_corners();
    let item = if selected {
        item.fill(color_alpha(ACCENT, 0.05))
            .hover(color_alpha(ACCENT, 0.085))
            .border(1.0, color_alpha(ACCENT, 0.28))
    } else {
        item.fill(Color::TRANSPARENT)
            .hover(color_alpha(0xffffff, 0.025))
    };
    let menu_btn = button(menu_key.clone(), "⋯", false, move |s, tx| {
        if s.project == project {
            conversation_menu(s, index, menu_key.clone().into(), tx);
        }
    })
    .h(24.0)
    .px(7.0)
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
                state.agent_icons.as_ref().map(|icons| {
                    el().size(22.0, 22.0)
                        .center()
                        .radius(6.0)
                        .fill(color(CANVAS))
                        .border(1.0, color(LINE))
                        .a11y_hidden()
                        .child(icons.view(agent, 14.0))
                })
            }))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(
                        label(
                            title.clone(),
                            12.5,
                            if selected { 600.0 } else { 480.0 },
                            if selected { FOREGROUND } else { SECONDARY },
                        )
                        .truncate()
                        .help_when_truncated(title),
                    )
                    .child(
                        label(
                            conversation.message_count().map_or_else(
                                || name.to_owned(),
                                |count| format!("{name} · {count} 条消息"),
                            ),
                            11.0,
                            400.0,
                            SUBTLE,
                        )
                        .truncate(),
                    ),
            )
            .on_press(move |s: &mut State| {
                s.select_history_conversation(Some(index));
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
            accounts = state.launcher_fork_accounts();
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
        .item(PopupItem::new("delete-conversation", "删除会话历史…").enabled(deletion.is_some()));
    if state.conversation != Some(index) {
        state.select_history_conversation(Some(index));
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
            state.resume_dialog = Some(request);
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

fn meta_tag(content: impl Into<String>, tone: u32) -> El {
    let text_str = content.into();
    row()
        .h(20.0)
        .px(6.0)
        .center_y()
        .radius(4.0)
        .fill(color_alpha(0xffffff, 0.04))
        .border(1.0, color(LINE))
        .child(
            text(text_str.clone())
                .font(TextStyle::new(11.0, 400.0).mono())
                .color(color(tone))
                .min_w(0.0)
                .truncate_middle()
                .help_when_truncated(text_str),
        )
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
            .and_then(|index| state.catalog.projects.get(index))
            .map(|project| project.path.as_path())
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
                .px(14.0)
                .py(12.0)
                .gap(7.0)
                .radius(9.0)
                .continuous_corners()
                .fill(if is_user {
                    color_alpha(ACCENT, 0.025)
                } else {
                    color(SIDEBAR)
                })
                .border(
                    1.0,
                    if is_user {
                        color_alpha(ACCENT, 0.20)
                    } else {
                        color(LINE)
                    },
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .justify_between()
                        .child(label(
                            role,
                            11.5,
                            600.0,
                            if is_user { ACCENT_BRIGHT } else { MUTED },
                        ))
                        .child(el().grow(1.0))
                        .child(
                            el().key(format!("copy-message-{}", message.seq))
                                .role("button")
                                .label("复制消息")
                                .help("复制完整消息")
                                .cursor(Cursor::Pointer)
                                .focusable(true)
                                .size(24.0, 22.0)
                                .center()
                                .radius(5.0)
                                .hover(color(HOVER))
                                .child(icon(&COPY_ICON, 14.0).color(color(MUTED)).a11y_hidden())
                                .on_press_tx(move |s: &mut State, tx| {
                                    if let History::Ready(snapshot) = &s.history
                                        && let Some(message) = snapshot
                                            .conversations
                                            .get(index)
                                            .and_then(|c| c.messages.get(message_index))
                                    {
                                        tx.copy(message.text.clone());
                                    }
                                }),
                        )
                        .children((preview.len() < message.text.len()).then(|| {
                            button(
                                format!("message-open-{}", message.seq),
                                "查看全文",
                                false,
                                move |s, _| s.message_detail = Some((message_index, 0)),
                            )
                            .h(22.0)
                            .px(7.0)
                        })),
                )
                .child(
                    label(preview, 13.0, 400.0, SECONDARY)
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
        .fill(color(CANVAS))
        .child(
            col()
                .w_full()
                .px(18.0)
                .py(14.0)
                .gap(7.0)
                .fill(color_alpha(SIDEBAR, 0.55))
                .border_sides([0.0, 0.0, 1.0, 0.0], color(LINE))
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(
                            label(title.clone(), 16.0, 640.0, FOREGROUND)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate()
                                .help_when_truncated(title),
                        )
                        .children(can_resume.then(|| {
                            button("resume-history", "续接历史会话", true, move |s, _| {
                                if let Some(request) =
                                    s.prepare_history_resume(index, &agent, &session_id)
                                {
                                    s.resume_dialog = Some(request);
                                }
                            })
                        })),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(meta_tag(name, SECONDARY))
                        .children(cwd.map(|cwd| {
                            meta_tag(cwd.display().to_string(), MUTED)
                                .min_w(0.0)
                                .shrink()
                        }))
                        .child(
                            meta_tag(format!("ID {}", conversation.session_id), MUTED)
                                .key("copy-session-id")
                                .role("button")
                                .focusable(true)
                                .cursor(Cursor::Pointer)
                                .label("复制会话 ID")
                                .help("复制会话 ID")
                                .hover(color(HOVER))
                                .on_press_tx({
                                    let id = conversation.session_id.clone();
                                    move |_: &mut State, tx| tx.copy(id.clone())
                                })
                                .min_w(0.0)
                                .shrink(),
                        ),
                )
                .children(
                    cwd_omitted
                        .then(|| label("近期记录缺少续接所需的工作目录", 11.5, 400.0, CONFIRM)),
                ),
        )
        .child(
            col()
                .key(format!("messages-{page}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(18.0)
                .py(14.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col().w_full().gap(10.0).children(messages).children(
                        conversation
                            .messages
                            .is_empty()
                            .then(|| label("该会话暂无可显示的消息", 13.0, 400.0, MUTED)),
                    ),
                ),
        )
        .child(row().px(18.0).pb(10.0).child(pager(
            "message-pages",
            page,
            conversation.messages.len().div_ceil(MESSAGE_PAGE),
            |s, page| s.message_page = page,
        )))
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
        .gap(10.0)
        .fill(color(CANVAS))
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
                    true,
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
                .padding(14.0)
                .radius(9.0)
                .fill(color(SIDEBAR))
                .border(1.0, color(LINE))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    label(
                        message_text_page(&message.text, page, MESSAGE_DETAIL_BYTES),
                        13.0,
                        400.0,
                        SECONDARY,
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

    #[test]
    fn working_pixels_keep_layout_and_respect_reduced_motion() {
        let mut runtime = rune::Runtime::new(
            false,
            |reduced, cx| {
                cx.reduced_motion(*reduced);
                el().center().child(agent_indicator(Status::Working))
            },
            (21.0, 21.0),
            rune::Env::new(true, 1.0),
        );
        let pose = |rt: &mut rune::Runtime<bool>| {
            rt.frame(0.2);
            let (rect, _) = rt.presented("task-working").unwrap();
            assert_eq!(rect, [5.0, 5.0, 11.0, 11.0]);
            let pixels: Vec<_> = rt
                .instances
                .iter()
                .filter(|p| p.rect[2..] == [3.0, 3.0])
                .map(|p| p.fill[3] > 0.5)
                .collect();
            assert_eq!(pixels.len(), 9);
            assert!(pixels.contains(&true) && pixels.contains(&false));
            pixels
        };
        assert_ne!(pose(&mut runtime), pose(&mut runtime));
        runtime.update(|reduced, _| *reduced = true);
        assert_eq!(pose(&mut runtime), pose(&mut runtime));
    }

    fn project_agent(id: u64, agent: Agent, status: Status) -> ProjectAgent {
        ProjectAgent {
            id,
            agent: Some(agent),
            name: None,
            can_rename: true,
            status: Some(status),
            from: None,
            generation: None,
            review_from: None,
            account: None,
        }
    }

    #[test]
    fn handover_order_sorts_newest_first_and_groups_handover_chains() {
        let ids = |agents: &[ProjectAgent]| {
            order_project_agents(agents)
                .iter()
                .map(|node| node.id)
                .collect::<Vec<_>>()
        };

        // Standalone sessions strictly follow reverse creation order (newest at top).
        let plain = (1..=4)
            .map(|id| project_agent(id, Agent::Codex, Status::Ready))
            .collect::<Vec<_>>();
        assert_eq!(ids(&plain), [4, 3, 2, 1]);

        // Delayed handover pulls old and new sessions together at the newest session's position.
        let mut delayed = plain.clone();
        delayed[2].from = Some(1);
        assert_eq!(ids(&delayed[..3]), [3, 1, 2]);
        assert_eq!(ids(&delayed), [4, 3, 1, 2]);

        // Multi-hop chains and fan-out branches stay grouped and ordered by latest creation time.
        let mut agents = (1..=7)
            .map(|id| project_agent(id, Agent::Codex, Status::Ready))
            .collect::<Vec<_>>();
        agents[2].from = Some(1);
        agents[4].from = Some(3);
        agents[5].from = Some(1);
        agents[6].from = Some(99);
        assert_eq!(ids(&agents[..5]), [5, 3, 1, 4, 2]);
        assert_eq!(ids(&agents), [7, 6, 5, 3, 1, 4, 2]);

        // An earlier child extended more recently bubbles its sub-branch above sibling branches.
        let mut branch_extended = (1..=6)
            .map(|id| project_agent(id, Agent::Codex, Status::Ready))
            .collect::<Vec<_>>();
        branch_extended[2].from = Some(1);
        branch_extended[3].from = Some(1);
        branch_extended[5].from = Some(3);
        assert_eq!(ids(&branch_extended), [6, 3, 4, 1, 5, 2]);
    }

    #[test]
    fn handover_non_adjacent_rail_lanes_avoid_overlap_and_stay_outside_cards() {
        let lanes = allocate_handover_rail_lanes(&[(0, 1), (0, 3), (1, 4), (4, 6)]);
        assert_eq!(lanes.len(), 3);
        let lane_of = |t, s| {
            lanes
                .iter()
                .find(|&&(target, source, _)| target == t && source == s)
                .unwrap()
                .2
        };
        // Overlapping spans (0..3) and (1..4) must not share a lane.
        assert_ne!(lane_of(0, 3), lane_of(1, 4));
        // Disjoint span (4..6) can reuse lane 0.
        assert_eq!(lane_of(4, 6), 0);
        for &(_, _, lane) in &lanes {
            let rail = handover_rail_x(lane);
            assert!(rail > 0.0 && rail < AGENT_TREE_PL, "rail={rail}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn handover_menu_and_dialog_follow_the_clicked_agent() {
        let mut state = State::for_test();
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
            let review = rt.popup_menu().unwrap().find("review-agent").unwrap();
            assert_eq!(item.title(), "交接至新会话");
            assert_eq!(review.title(), "发起审查…");
            assert_eq!(review.is_enabled(), item.is_enabled());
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

    #[test]
    fn sidebar_rename_targets_the_clicked_agent_and_can_reset_or_cancel() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let source = state.add_session_for_test(0, cwd.clone(), None);
        state.set_handover_agent_for_test(source, Agent::Codex, Status::Ready);
        state.sessions[0].auto_name = Some("检查打包结果".into());
        let selected = state.add_session_for_test(0, cwd, None);
        state.set_handover_agent_for_test(selected, Agent::Claude, Status::Ready);
        state.select_session(selected, &mut Tx::default());

        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        let open = |runtime: &mut rune::Runtime<State>| {
            for _ in 0..4 {
                runtime.frame(1.0 / 60.0);
            }
            let ([x, y, w, h], _) = runtime.presented(&format!("agent-node-{source}")).unwrap();
            runtime.secondary_down(x + w * 0.5, y + h * 0.5);
            runtime.secondary_up(x + w * 0.5, y + h * 0.5);
            runtime.frame(1.0 / 60.0);
            runtime.resolve_popup(Some("rename-agent")).unwrap();
            for _ in 0..4 {
                runtime.frame(1.0 / 60.0);
            }
            assert_eq!(runtime.state.terminal_rename.as_ref().unwrap().id, source);
        };
        let key = |runtime: &mut rune::Runtime<State>, key| {
            runtime.key(rune::KeyEvent {
                key,
                mods: Default::default(),
            });
            runtime.frame(1.0 / 60.0);
        };

        open(&mut runtime);
        key(&mut runtime, rune::Key::Text("  发布检查  ".into()));
        key(&mut runtime, rune::Key::Enter);
        assert!(runtime.state.terminal_rename.is_none());
        assert_eq!(
            runtime.state.sessions[0].custom_name.as_deref(),
            Some("发布检查")
        );
        assert_eq!(runtime.state.selected_session().unwrap().id, selected);
        assert!(runtime.state.sessions[1].custom_name.is_none());

        let source_key = format!("select-agent-{source}");
        let assert_focus_restored_without_ring = |runtime: &rune::Runtime<State>| {
            let row = runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(&source_key))
                .unwrap();
            assert!(row.focused, "the renamed row should regain focus");
            assert!(!row.focus_visible, "restoring focus should not show a ring");
        };
        assert_focus_restored_without_ring(&runtime);

        open(&mut runtime);
        assert_eq!(
            runtime
                .state
                .terminal_rename
                .as_ref()
                .unwrap()
                .name
                .selected(),
            "发布检查"
        );
        key(&mut runtime, rune::Key::Text("放弃修改".into()));
        key(&mut runtime, rune::Key::Escape);
        assert!(runtime.state.terminal_rename.is_none());
        assert_eq!(
            runtime.state.sessions[0].custom_name.as_deref(),
            Some("发布检查")
        );
        assert_focus_restored_without_ring(&runtime);

        open(&mut runtime);
        key(&mut runtime, rune::Key::Backspace);
        key(&mut runtime, rune::Key::Enter);
        assert!(runtime.state.terminal_rename.is_none());
        assert!(runtime.state.sessions[0].custom_name.is_none());
        assert_eq!(runtime.state.sessions[0].title(), Some("检查打包结果"));
    }

    fn handover_accounts_fixture(names: &[&str]) -> Vec<AgentAccount> {
        let default = AgentAccount {
            id: "default".into(),
            label: "默认账号".into(),
            path_hint: "~/.codex".into(),
            tag: None,
            badge: None,
            config_dir: None,
        };
        std::iter::once(default)
            .chain(names.iter().map(|name| {
                let dir = format!(".codex-account-{name}");
                let home = std::path::PathBuf::from(r"C:\profiles").join(&dir);
                let account = SessionAccount::from_codex_home(&home);
                AgentAccount {
                    id: account.tag.clone(),
                    label: account.label,
                    path_hint: format!("~/{dir}"),
                    tag: Some(account.tag),
                    badge: Some(account.badge),
                    config_dir: Some(home),
                }
            }))
            .collect()
    }

    #[test]
    fn handover_codex_account_picker_fits_and_preserves_selection() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let id = state.add_session_for_test(0, cwd, None);
        state.set_handover_agent_for_test(id, Agent::Codex, Status::Ready);
        state.set_codex_home_for_test(
            id,
            Some(std::path::PathBuf::from(r"c:\PROFILES\.CODEX-ACCOUNT-B")),
        );
        let accounts = handover_accounts_fixture(&["a", "b", "c", "d", "long-workspace-profile"]);
        state.open_handover_dialog_with_accounts(id, || accounts.clone());
        assert_eq!(
            state.handover_dialog.as_ref().unwrap().codex_accounts,
            accounts
        );
        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        let ([dx, dy, dw, dh], _) = runtime.presented("handover-dialog").unwrap();
        let ([_, footer_y, _, _], _) = runtime.presented("handover-confirm").unwrap();
        let ([_, _, _, picker_h], _) = runtime.presented("handover-codex-accounts").unwrap();
        assert!(dy >= 0.0 && dy + dh <= 560.0 && picker_h > 100.0);
        for account in &accounts {
            let key = format!("handover-codex-account-{}", account.id);
            let ([x, y, w, h], _) = runtime.presented(&key).unwrap();
            assert!(
                x >= dx && x + w <= dx + dw && y >= dy && y + h < footer_y,
                "{key}"
            );
        }
        let click = |rt: &mut rune::Runtime<State>, key| {
            let ([x, y, w, h], _) = rt.presented(key).unwrap();
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
            rt.frame(1.0 / 60.0);
        };
        click(&mut runtime, "handover-codex-account-account-a");
        assert_eq!(
            runtime
                .state
                .handover_dialog
                .as_ref()
                .unwrap()
                .target_codex_home,
            accounts[1].config_dir
        );
        click(&mut runtime, "handover-target-agy");
        assert!(runtime.presented("handover-codex-accounts").is_none());
        click(&mut runtime, "handover-target-codex");
        assert!(runtime.presented("handover-codex-accounts").is_some());
        assert_eq!(
            runtime
                .state
                .handover_dialog
                .as_ref()
                .unwrap()
                .target_codex_home,
            accounts[1].config_dir
        );
        click(&mut runtime, "handover-codex-account-default");
        assert!(
            runtime
                .state
                .handover_dialog
                .as_ref()
                .unwrap()
                .target_codex_home
                .is_none()
        );

        runtime.update(|state, tx| {
            state.open_handover_dialog_with_accounts(id, || handover_accounts_fixture(&["a"]));
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.presented("handover-codex-account-source").is_some());
        let dialog = runtime.state.handover_dialog.as_ref().unwrap();
        assert_eq!(dialog.target_codex_home, dialog.source_codex_home);

        runtime.update(|state, tx| {
            state.open_handover_dialog_with_accounts(id, || {
                handover_accounts_fixture(&["a", "b", "c", "d", "e", "f", "g"])
            });
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
        let ([x, y, _, h], _) = runtime.presented("handover-codex-accounts").unwrap();
        assert_eq!(h, picker_h);
        runtime.wheel(x + 16.0, y + 16.0, -200.0);
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        let ([_, last_y, _, last_h], _) = runtime
            .presented("handover-codex-account-account-g")
            .unwrap();
        assert!(last_y >= y && last_y + last_h <= y + h + 1.0);
        click(&mut runtime, "handover-codex-account-account-g");
        assert_eq!(
            runtime
                .state
                .handover_dialog
                .as_ref()
                .unwrap()
                .target_codex_home
                .as_deref(),
            Some(std::path::Path::new(r"C:\profiles\.codex-account-g"))
        );

        runtime.update(|state, tx| {
            state.open_handover_dialog_with_accounts(id, || handover_accounts_fixture(&[]));
            tx.instant();
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.presented("handover-codex-accounts").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn handover_link_aligns_icon_centers_and_disappears_without_both_sessions() {
        let mut state = State::for_test();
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
        assert!(runtime.presented("project-handover-links-0").is_some());
        assert!(
            runtime
                .presented(&format!("select-agent-{target}"))
                .is_some()
        );
        runtime.update(|state, tx| {
            state.sessions.retain(|session| session.id != target);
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

    #[cfg(windows)]
    #[test]
    fn sidebar_orders_sessions_newest_first_and_pulls_delayed_handover_adjacent() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: cwd.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let s1 = state.add_session_for_test(0, cwd.clone(), None);
        let s2 = state.add_session_for_test(0, cwd.clone(), None);
        let s3 = state.add_session_for_test(0, cwd, None);
        state.set_handover_agent_for_test(s1, Agent::Codex, Status::Done);
        state.set_handover_agent_for_test(s2, Agent::Antigravity, Status::Working);
        state.set_handover_agent_for_test(s3, Agent::Claude, Status::Ready);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let y_of = |rt: &rune::Runtime<State>, id: u64| {
            rt.presented(&format!("agent-node-{id}")).unwrap().0[1]
        };
        // Without handover, sessions render strictly newest-first: s3 -> s2 -> s1.
        assert!(y_of(&runtime, s3) < y_of(&runtime, s2));
        assert!(y_of(&runtime, s2) < y_of(&runtime, s1));
        assert!(runtime.presented("project-handover-links-0").is_none());

        // After s1 hands over to s3, s3 and s1 are pulled adjacent at the top above s2.
        runtime.update(|state, tx| {
            state.sessions[2].handover_from = Some(s1);
            state.sessions[2].handover_generation = Some(2);
            tx.instant();
        });
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(y_of(&runtime, s3) < y_of(&runtime, s1));
        assert!(y_of(&runtime, s1) < y_of(&runtime, s2));
        assert!(
            (y_of(&runtime, s1) - y_of(&runtime, s3) - AGENT_ROW_HEIGHT - AGENT_ROW_GAP).abs()
                < 0.5
        );
        assert!(runtime.presented("project-handover-links-0").is_some());
        assert!(runtime.presented(&format!("handover-badge-{s1}")).is_some());
        assert!(runtime.presented(&format!("handover-badge-{s3}")).is_some());
    }

    #[test]
    fn long_history_message_opens_pages_and_copies_the_original_text() {
        let content = "界🦀\r\n".repeat(2_000);
        let joined = (0..content.len().div_ceil(MESSAGE_DETAIL_BYTES))
            .map(|page| message_text_page(&content, page, MESSAGE_DETAIL_BYTES))
            .collect::<String>();
        assert_eq!(joined, content);

        let cwd = std::env::temp_dir();
        let mut state = State::for_test();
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
                body: None,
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
                pinned: false,
                expanded: false,
                agents: vec![(1, Status::Ready)],
            },
            SidebarBranchMetrics {
                project_index: 1,
                pinned: false,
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
                pinned: false,
                expanded: true,
                agents: vec![(10, Status::Working), (11, Status::Blocked)],
            },
            SidebarBranchMetrics {
                project_index: 1,
                pinned: false,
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

        // Selecting project 1 accounts for project 0's expanded card height; idle expanded
        // branches omit the outer border beam so there is no double-nested frame.
        let (second, second_beam) = compute_sidebar_layout(&branches, Some(1), Some(12), 300.0);
        let second = second.unwrap();
        let project0_total = project0_card_h + PROJECT_BRANCH_PB;
        assert_eq!(second.x, AGENT_TREE_INSET);
        assert_eq!(second.y, project0_total + PROJECT_ROW_HEIGHT);
        assert!(!second.blocked);
        assert!(second_beam.is_none());
    }

    #[test]
    fn pinned_and_unpinned_groups_offset_pill_and_beam_accurately() {
        let branches = vec![
            SidebarBranchMetrics {
                project_index: 0,
                pinned: true,
                expanded: false,
                agents: vec![],
            },
            SidebarBranchMetrics {
                project_index: 1,
                pinned: false,
                expanded: true,
                agents: vec![(21, Status::Working)],
            },
        ];
        let (pill0, _) = compute_sidebar_layout(&branches, Some(0), None, 260.0);
        let pill0 = pill0.unwrap();
        assert_eq!(pill0.y, GROUP_HEADER_HEIGHT + PROJECT_PILL_INSET_Y);

        let (pill1, beam1) = compute_sidebar_layout(&branches, Some(1), Some(21), 260.0);
        let pill1 = pill1.unwrap();
        let beam1 = beam1.unwrap();
        let expected_y = GROUP_HEADER_HEIGHT
            + PROJECT_ROW_HEIGHT
            + PROJECT_BRANCH_PB
            + GROUP_SECTION_GAP
            + GROUP_HEADER_HEIGHT;
        assert_eq!(beam1.y, expected_y);
        assert_eq!(pill1.y, expected_y + PROJECT_ROW_HEIGHT);
    }

    #[test]
    fn pill_is_none_when_selected_project_is_filtered_out() {
        let branches = vec![SidebarBranchMetrics {
            project_index: 2,
            pinned: false,
            expanded: true,
            agents: vec![(20, Status::Ready)],
        }];
        let (pill, beam) = compute_sidebar_layout(&branches, Some(0), Some(20), 280.0);
        assert!(pill.is_none());
        assert!(beam.is_none());
    }

    #[test]
    fn border_beam_only_shows_for_selected_expanded_project_with_working_agent() {
        assert!(should_show_project_border_beam(true, true, true));
        assert!(!should_show_project_border_beam(false, true, true));
        assert!(!should_show_project_border_beam(true, false, true));
        assert!(!should_show_project_border_beam(true, true, false));
    }

    #[test]
    fn expanded_project_tree_guides_keep_agent_rows_aligned() {
        let mut state = State::for_test();
        state.catalog.projects = vec![
            Project {
                path: std::path::PathBuf::from(r"F:\8KW-Projects"),
                pinned: false,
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
                    pinned: false,
                    expanded: s.project_expanded(0),
                    agents: agents0
                        .iter()
                        .map(|node| (node.id, node.status.unwrap()))
                        .collect(),
                },
                SidebarBranchMetrics {
                    project_index: 1,
                    pinned: false,
                    expanded: s.project_expanded(1),
                    agents: agents1
                        .iter()
                        .map(|node| (node.id, node.status.unwrap()))
                        .collect(),
                },
            ];
            let (pill, beam) = compute_sidebar_layout(&metrics, s.project, Some(1), 300.0);
            col()
                .w(300.0)
                .fill(color(SIDEBAR))
                .children(beam.map(project_border_beam))
                .children(pill.map(sidebar_glass_pill))
                .child(project_branch(
                    s,
                    0,
                    &s.catalog.projects[0],
                    &agents0,
                    Some(1),
                    false,
                    false,
                ))
                .child(project_branch(
                    s,
                    1,
                    &s.catalog.projects[1],
                    &agents1,
                    Some(1),
                    false,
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
        let mut state = State::for_test();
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
                body: None,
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

        let click = |rt: &mut rune::Runtime<State>, key: &str| {
            let ([x, y, w, h], _) = rt.presented(key).expect(key);
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            rt.frame(1.0 / 60.0);
        };
        let key = |rt: &mut rune::Runtime<State>, key| {
            rt.key(rune::KeyEvent {
                key,
                mods: Default::default(),
            });
            rt.frame(1.0 / 60.0);
        };
        click(&mut runtime, "resume-history");
        assert!(runtime.presented("history-resume-dialog").is_some());
        key(&mut runtime, rune::Key::Escape);
        assert!(runtime.state.resume_dialog.is_none());
        assert!(runtime.state.section == Section::History && runtime.state.sessions.is_empty());

        click(&mut runtime, "history-search");
        key(&mut runtime, rune::Key::Text("已完成".into()));
        assert!(runtime.state.history_search.pending());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while runtime.state.history_search.pending() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
            runtime.update(|s, tx| {
                s.poll(0., tx);
            });
        }
        runtime.frame(1.0 / 60.0);
        assert!(runtime.presented("message-2").is_some());
        assert!(
            runtime
                .state
                .history_search
                .hits
                .as_ref()
                .unwrap()
                .indices
                .contains(&0)
        );
        key(&mut runtime, rune::Key::Text("无匹配".into()));
        assert!(runtime.state.history_search.pending());
        key(&mut runtime, rune::Key::Escape);
        assert!(!runtime.state.history_search.pending());
        assert!(runtime.state.history_search.query.text.is_empty());
        assert_eq!(runtime.state.conversation, Some(0));
    }

    #[test]
    fn external_project_banner_renders_and_switches_session_on_click() {
        let mut state = State::for_test();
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

        // Clicking the button migrates the terminal into AWok and dismisses the banner.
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
        let mut state = State::for_test();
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
    fn working_pulses_pause_without_window_focus_and_follow_system_motion() {
        let mut state = State::for_test();
        state.add_session_for_test(0, std::path::PathBuf::new(), None);
        state.sessions[0].process = Some(crate::conpty::TerminalSession::from_test_events(
            std::sync::mpsc::channel().1,
        ));
        state.sessions[0].agent = Some((Agent::Codex, Status::Working));
        let mut rt = rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        let moving = |rt: &mut rune::Runtime<State>| {
            let position =
                |rt: &rune::Runtime<State>| rt.presented("topbar-pulse-left").unwrap().0[0];
            rt.frame(0.0);
            let start = position(rt);
            for _ in 0..20 {
                rt.frame(1.0 / 60.0);
            }
            (position(rt) - start).abs() > 1.0
        };

        // A window launched in the background may get no initial focus notification.
        assert!(!moving(&mut rt));
        rt.window_focus(true);
        assert!(moving(&mut rt));
        rt.window_focus(false);
        assert!(!moving(&mut rt));
        assert_eq!(rt.wake_deadline(), None);
        rt.update(|state, _| state.sessions[0].agent = Some((Agent::Codex, Status::Done)));
        rt.frame(0.0);
        assert!(rt.find("topbar-working-pulses").is_none());
        rt.update(|state, _| state.sessions[0].agent = Some((Agent::Codex, Status::Working)));
        assert!(!moving(&mut rt));
        rt.window_focus(true);
        assert!(moving(&mut rt));
        rt.set_system_reduced_motion(true);
        rt.window_focus(false);
        assert!(!moving(&mut rt));
        rt.window_focus(true);
        assert!(!moving(&mut rt));
    }

    #[test]
    fn topbar_pulses_follow_live_work_in_a_background_project() {
        let mut state = State::for_test();
        let cwd = std::env::current_dir().unwrap();
        state.catalog.projects = [cwd.clone(), cwd.join("src")]
            .into_iter()
            .map(|path| Project {
                path,
                pinned: false,
                working_dir: None,
            })
            .collect();
        state.project = Some(0);
        state.section = Section::History;
        state.add_session_for_test(0, cwd.clone(), None);
        state.sessions[0].agent = Some((Agent::Codex, Status::Working));
        let background = state.add_session_for_test(1, cwd, None);
        state.set_handover_agent_for_test(background, Agent::Codex, Status::Ready);

        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        runtime.window_focus(true);
        runtime.frame(0.0);
        assert!(runtime.find("topbar-working-pulses").is_none());

        runtime.update(|state, _| state.sessions[1].agent = Some((Agent::Codex, Status::Working)));
        runtime.frame(0.0);
        let center = 450.0;
        let heads = |runtime: &rune::Runtime<State>| {
            let pair = |left_key: &str, right_key: &str| {
                let ([left, _, _, _], _) = runtime.presented(left_key).unwrap();
                let ([right, _, width, _], _) = runtime.presented(right_key).unwrap();
                (left, right + width)
            };
            [
                pair("topbar-pulse-left", "topbar-pulse-right"),
                pair("topbar-pulse-left-2", "topbar-pulse-right-2"),
            ]
        };
        let [(start_left, start_right), _] = heads(&runtime);
        assert!((start_left - center).abs() < 1.0);
        assert!((start_right - center).abs() < 1.0);
        for _ in 0..20 {
            runtime.frame(1.0 / 60.0);
        }
        let [(left, right), waiting] = heads(&runtime);
        assert!(left < center - 20.0 && right > center + 20.0);
        assert!((left + right - 2.0 * center).abs() < 1.0);
        assert_eq!(waiting, (start_left, start_right));

        for _ in 0..(TOPBAR_PULSE_PERIOD_SECS * 0.5 * 60.0).round() as usize {
            runtime.frame(1.0 / 60.0);
        }
        let [(outer_left, outer_right), (inner_left, inner_right)] = heads(&runtime);
        assert!(outer_left < inner_left && inner_right < outer_right);
        assert!((inner_left - left).abs() < 1.0 && (inner_right - right).abs() < 1.0);
        assert!((outer_left + outer_right - 2.0 * center).abs() < 1.0);

        runtime.update(|state, tx| {
            state.sessions[1].agent = Some((Agent::Codex, Status::Done));
            tx.animated();
        });
        runtime.frame(0.0);
        assert!(runtime.find("topbar-working-pulses").is_none());
        assert!(!runtime.elements().iter().any(|element| {
            element.key.as_deref().is_some_and(|key| {
                key.starts_with("topbar-pulse") || key == "topbar-working-pulses"
            }) && element.opacity > 0.0
        }));
    }

    #[test]
    fn reset_labels_fit_between_directory_and_section_switch() {
        for (width, trailing) in [
            (900., 138.),
            (900., 0.),
            (1000., 0.),
            (1099., 0.),
            (1100., 0.),
            (1170., 0.),
            (1240., 138.),
            (1240., 0.),
            (1330., 0.),
            (1460., 0.),
        ] {
            let mut state = State::for_test();
            let root = std::env::current_dir().unwrap();
            state.catalog.projects = vec![Project {
                path: root.clone(),
                working_dir: None,
                pinned: false,
            }];
            let id = state.add_session_for_test(0, root, None);
            state.select_project_session_for_test(0, id);
            state.sessions[0].process = Some(crate::conpty::TerminalSession::from_test_events(
                std::sync::mpsc::channel().1,
            ));
            state.set_handover_agent_for_test(id, Agent::Codex, Status::Blocked);
            state.sessions[0].custom_name = Some("跨日长标题".repeat(20));
            state.set_codex_home_for_test(id, Some(r"C:\Demo\.codex-account-c".into()));
            state.example_quota(id, Some(86));
            let mut rt = rune::Runtime::new(state, view, (width, 560.), rune::Env::new(true, 1.));
            let mut insets = rune::ChromeInsets::default();
            insets.trailing = trailing;
            rt.set_chrome_insets(insets);
            // Allow the initial 1240px layout to settle at the actual window width.
            for _ in 0..35 {
                rt.frame(1. / 60.);
            }
            let rect = |k: &str| rt.presented(k).unwrap().0;
            let [x, _, w, _] = rect("topbar-path");
            let [mid, _, mw, _] = rect("current-terminal-title");
            let [start, _, switch_width, _] = rect("section-switch");
            assert!(start + switch_width <= width - trailing);
            assert!(
                x + w <= mid && mid + mw <= start,
                "width {width} · left end {} · title {mid} + {mw} · right {start}",
                x + w
            );
            let mut edge = mid;
            for key in [
                "topbar-session-id",
                "topbar-account-tag",
                "topbar-status",
                "topbar-agent-quota",
            ] {
                let [a, b, c, h] = rect(key);
                assert!(
                    a >= edge && a + c <= mid + mw + 0.5 && b >= 0. && b + h <= TITLEBAR_HEIGHT,
                    "{width} / {trailing} {key} at {a} + {c}, expected {edge}..{}",
                    mid + mw
                );
                assert!(
                    (b + h / 2. - TITLEBAR_HEIGHT / 2.).abs() <= 1.,
                    "{key} y={b} h={h}"
                );
                edge = a + c;
            }
            for key in ["quota-reset-short", "quota-reset-week"] {
                assert_eq!(rt.presented(key).is_some(), width - trailing >= 1100.);
            }
            if width == 900. && trailing == 138. {
                let [x, y, w, h] = rect("topbar-agent-quota");
                rt.pointer_down(x + w / 2., y + h / 2.);
                rt.pointer_up(x + w / 2., y + h / 2.);
                rt.frame(1. / 60.);
                assert!(rt.presented("quota-dialog").is_some());
                rt.key(rune::KeyEvent {
                    key: rune::Key::Escape,
                    mods: Default::default(),
                });
                rt.frame(1. / 60.);
                assert!(rt.find("quota-dialog").is_none());
            }
        }
    }

    #[test]
    fn compact_chrome_merges_topbar_and_maximizes_terminal_space() {
        let mut state = State::for_test();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        let terminal_dir = project_path.join("src");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::Terminal;
        state.sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        state.add_session_for_test(0, terminal_dir.clone(), Some(project_path.clone()));

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        let clipboard = rune::clipboard::memory();
        runtime.use_clipboard(&clipboard);
        let copy_path = |runtime: &mut rune::Runtime<State>| {
            let ([x, y, w, h], _) = runtime.presented("topbar-path").expect("topbar-path");
            runtime.pointer_down(x + w * 0.5, y + h * 0.5);
            runtime.pointer_up(x + w * 0.5, y + h * 0.5);
            runtime.frame(1.0 / 60.0);
        };
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        copy_path(&mut runtime);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            terminal_dir.to_str()
        );

        // The project navigation fits inside the titlebar.
        let ([top_x, top_y, top_w, top_h], _) = runtime.presented("topbar").expect("topbar");
        let ([_, sw_y, _, sw_h], _) = runtime.presented("section-switch").expect("section-switch");
        let ([title_x, _, title_w, _], _) = runtime.presented("current-terminal-title").unwrap();
        assert!((title_x + title_w * 0.5 - (top_x + top_w * 0.5)).abs() < 0.5);
        assert!((top_h - TITLEBAR_HEIGHT).abs() < 0.5);
        assert!(sw_y >= top_y && sw_y + sw_h <= top_y + top_h);
        assert!(runtime.find("quit-workbench").is_none());

        // Redundant project-header and terminal-heading bars are removed.
        assert!(runtime.find("project-header").is_none());
        assert!(runtime.find("terminal-heading").is_none());
        assert!(runtime.find("terminal-tabs").is_none());
        assert!(runtime.find("tabbar-new-terminal").is_none());

        // Converged header actions fit in order even at SIDEBAR_MIN_WIDTH.
        let ([sh_x, sh_y, sh_w, sh_h], _) =
            runtime.presented("sidebar-header").expect("sidebar-header");
        assert!(sh_h <= 32.0);
        let mut right = sh_x;
        for key in ["add-project-menu", "sidebar-collapse-toggle"] {
            let ([x, y, w, h], _) = runtime.presented(key).expect(key);
            assert!(x >= right && x + w <= sh_x + sh_w + 0.5, "{key}");
            assert!((y + h * 0.5 - (sh_y + sh_h * 0.5)).abs() < 0.5, "{key}");
            right = x + w;
        }
        // Compact filter/sort bar fits on one row at SIDEBAR_MIN_WIDTH.
        let ([sc_x, _, sc_w, _], _) = runtime
            .presented("sidebar-controls")
            .expect("sidebar-controls");
        for key in [
            "sidebar-filter-all",
            "sidebar-filter-active",
            "sidebar-sort-toggle",
        ] {
            let ([x, _, w, _], _) = runtime.presented(key).expect(key);
            assert!(x >= sc_x - 0.5 && x + w <= sc_x + sc_w + 0.5, "{key}");
        }
        // Settings entry lives in the slim bottom footer.
        let ([sf_x, sf_y, sf_w, sf_h], _) =
            runtime.presented("sidebar-footer").expect("sidebar-footer");
        let ([ox, oy, ow, oh], _) = runtime.presented("open-settings").expect("open-settings");
        assert!(ox >= sf_x && ox + ow <= sf_x + sf_w + 0.5);
        assert!(oy >= sf_y && oy + oh <= sf_y + sf_h + 0.5);
        assert!(runtime.find("sidebar-new-terminal").is_none());
        assert!(runtime.presented("new-terminal-0").is_some());

        let elements = runtime.elements();
        for title in ["＋ 添加", "PowerShell"] {
            let label = elements
                .iter()
                .find(|el| {
                    el.text.as_deref() == Some(title)
                        && el.rect[0] < sh_x + sh_w
                        && el.rect[1] >= sh_y
                })
                .expect(title);
            assert_eq!(label.text_style.as_ref().unwrap().weight, 400.0, "{title}");
        }

        // Terminals card starts immediately below topbar + compact workspace padding.
        let ([term_x, term_y, term_w, term_h], _) =
            runtime.presented("terminals").expect("terminals");
        let ([copy_x, copy_y, copy_w, _], _) = runtime.presented("copy-terminal").unwrap();
        assert!(copy_y >= term_y && copy_y <= term_y + 8.0);
        let copy_right_inset = term_x + term_w - (copy_x + copy_w);
        assert!(
            (7.5..=9.5).contains(&copy_right_inset),
            "{copy_right_inset}"
        );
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
        assert!(runtime.find("current-terminal-title").is_none());
        copy_path(&mut runtime);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            project_path.to_str()
        );
    }

    #[test]
    fn topbar_v2_dual_islands_align_and_show_copy_and_quota_semantics() {
        assert_eq!(quota_tone(None), SUBTLE);
        assert_eq!(quota_tone(Some(12)), DANGER);
        assert_eq!(quota_tone(Some(24)), DANGER);
        assert_eq!(quota_tone(Some(25)), CONFIRM);
        assert_eq!(quota_tone(Some(49)), CONFIRM);
        assert_eq!(quota_tone(Some(50)), QUOTA_HEALTHY);
        assert_eq!(quota_tone(Some(90)), QUOTA_HEALTHY);
        assert_eq!(quota_bar_tone(Some(63)), ACCENT_BRIGHT);
        assert_eq!(quota_bar_tone(Some(32)), CONFIRM);
        assert_eq!(quota_bar_tone(Some(10)), DANGER);

        let mut state = State::for_test();
        let root = std::env::current_dir().unwrap();
        state.catalog.projects = vec![Project {
            path: root.clone(),
            working_dir: None,
            pinned: false,
        }];
        let id = state.add_session_for_test(0, root, None);
        state.select_project_session_for_test(0, id);
        state.sessions[0].process = Some(crate::conpty::TerminalSession::from_test_events(
            std::sync::mpsc::channel().1,
        ));
        state.set_handover_agent_for_test(id, Agent::Codex, Status::Ready);
        state.set_codex_home_for_test(id, Some(r"C:\Demo\.codex-account-c".into()));
        state.example_quota(id, Some(63));

        let mut rt = rune::Runtime::new(state, view, (1460.0, 780.0), rune::Env::new(true, 1.0));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }

        // Dual islands share identical 26px height and sit centered inside 42px topbar.
        let ([_, mid_y, _, mid_h], _) = rt.presented("current-terminal-title").unwrap();
        let ([_, sw_y, _, sw_h], _) = rt.presented("section-switch").unwrap();
        assert!((mid_h - 26.0).abs() < 0.5, "mid_h={mid_h}");
        assert!((sw_h - 26.0).abs() < 0.5, "sw_h={sw_h}");
        assert!((mid_y - sw_y).abs() < 0.5, "mid_y={mid_y} sw_y={sw_y}");

        // Account pill sits vertically centered rather than hugging the topbar top edge.
        let ([_, acct_y, _, acct_h], _) = rt.presented("topbar-account-tag").unwrap();
        assert!(
            (acct_y + acct_h * 0.5 - (mid_y + mid_h * 0.5)).abs() <= 0.6,
            "acct_y={acct_y} acct_h={acct_h} mid_y={mid_y} mid_h={mid_h}"
        );

        // Clicking topbar-path triggers temporary copied feedback state.
        assert!(!rt.state.topbar_path_copied());
        let ([px, py, pw, ph], _) = rt.presented("topbar-path").unwrap();
        rt.pointer_down(px + pw * 0.5, py + ph * 0.5);
        rt.pointer_up(px + pw * 0.5, py + ph * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.topbar_path_copied());
    }

    #[test]
    fn work_inbox_can_archive_restore_and_close_with_no_live_terminal() {
        let mut state = State::for_test();
        state.catalog.projects.clear();
        state.project = None;
        state.add_session_for_test(0, ".".into(), None);
        state.sessions[0].review_from = Some(2);
        state.work.hook(
            &state.sessions[0],
            &awok::prompt_trail::Event {
                terminal: [0; 16],
                agent: "codex".into(),
                reply: true,
                submission: awok::prompt_trail::Submission {
                    turn: "t".into(),
                    conversation: "c".into(),
                    text: "[P1] test review finding".into(),
                    truncated: false,
                },
            },
        );
        state.sessions.clear();
        let mut rt = rune::Runtime::new(state, view, (900., 560.), rune::Env::new(true, 1.0));
        let click = |rt: &mut rune::Runtime<State>, key: &str| {
            let ([x, y, w, h], _) = rt.presented(key).expect(key);
            assert!(x >= 0. && y >= 0. && x + w <= 900. && y + h <= 560.);
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
            rt.frame(1. / 60.);
        };
        rt.frame(1. / 60.);
        click(&mut rt, "status-inbox");
        click(&mut rt, "work-focus");
        assert!(rt.state.work.focus);
        click(&mut rt, "work-archive");
        assert_eq!(rt.state.work.count(), 0);
        click(&mut rt, "work-old");
        assert_eq!(rt.state.work.current().unwrap().status(), "已归档");
        click(&mut rt, "work-archive");
        assert_eq!(rt.state.work.count(), 1);
        click(&mut rt, "work-dismiss");
        assert!(!rt.state.work.open);
    }

    #[test]
    fn settings_shows_build_version_and_returns_to_the_current_view() {
        let mut state = State::for_test();
        state.catalog.projects.clear();
        state.project = None;
        let mut rt = rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        let click = |rt: &mut rune::Runtime<State>, key: &str| {
            let ([x, y, w, h], _) = rt.presented(key).expect(key);
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
            rt.frame(1.0 / 60.0);
        };
        rt.frame(1.0 / 60.0);
        click(&mut rt, "open-settings");
        let ([x, y, w, h], _) = rt.presented("settings-dialog").unwrap();
        assert!(x >= 0.0 && y >= 0.0 && x + w <= 900.0 && y + h <= 560.0);
        assert!(rt.elements().iter().any(|el| {
            el.key.as_deref() == Some("settings-version")
                && el.text.as_deref() == Some(concat!("v", env!("CARGO_PKG_VERSION")))
        }));
        click(&mut rt, "settings-close");
        assert!(rt.find("settings-dialog").is_none());
        assert!(rt.state.project.is_none());

        rt.update(|state, tx| {
            let path = std::env::current_dir().unwrap();
            state.catalog.projects.push(Project {
                path: path.clone(),
                pinned: false,
                working_dir: None,
            });
            state.project = Some(0);
            let id = state.add_session_for_test(0, path, None);
            state.select_session(id, tx);
        });
        rt.frame(1.0 / 60.0);
        let id = rt.state.selected_session().unwrap().id;
        click(&mut rt, "open-settings");
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("settings-dialog").is_none());
        assert_eq!(rt.state.selected_session().unwrap().id, id);
        let key = crate::terminal_view::terminal_key(id);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_ref() == Some(&key) && el.focused)
        );

        rt.update(|state, _| state.section = Section::History);
        rt.frame(1.0 / 60.0);
        click(&mut rt, "open-settings");
        click(&mut rt, "settings-close");
        assert!(rt.state.section == Section::History);
        assert!(rt.presented("history").is_some());

        click(&mut rt, "open-settings");
        rt.update(State::request_quit);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("settings-dialog").is_none());
        assert!(rt.presented("quit-workbench-dialog").is_some());
    }

    #[test]
    fn pending_shortcuts_reveal_a_sidebar_session_without_switching() {
        let mut state = State::for_test();
        let current_path = std::env::current_dir().unwrap();
        let pending_path = current_path.join("Pending");
        state.catalog.projects = [current_path.clone(), pending_path.clone()]
            .into_iter()
            .map(|path| Project {
                path,
                pinned: false,
                working_dir: None,
            })
            .collect();
        state.project = Some(0);
        let current_id = state.add_session_for_test(0, current_path, None);
        let pending_id = state.add_session_for_test(1, pending_path, None);
        state.set_handover_agent_for_test(pending_id, Agent::Codex, Status::Blocked);
        state.toggle_project(1);
        state.project_filter.text = state.catalog.projects[0].name();
        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        let click = |runtime: &mut rune::Runtime<State>, key: &str| {
            let ([x, y, w, h], _) = runtime.presented(key).expect(key);
            runtime.pointer_down(x + w * 0.5, y + h * 0.5);
            runtime.pointer_up(x + w * 0.5, y + h * 0.5);
            runtime.frame(1.0 / 60.0);
        };
        let pending_row = format!("select-agent-{pending_id}");
        runtime.frame(1.0 / 60.0);

        assert!(runtime.presented(&pending_row).is_none());
        click(&mut runtime, "statusbar-pending");
        assert_eq!(runtime.state.selected_session().unwrap().id, current_id);
        assert!(runtime.presented(&pending_row).is_some());
        click(&mut runtime, "pending-session");
        assert_eq!(runtime.state.selected_session().unwrap().id, current_id);
        click(&mut runtime, &pending_row);
        assert_eq!(runtime.state.selected_session().unwrap().id, pending_id);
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

        let mut state = State::for_test();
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

    #[test]
    fn session_search_reveals_matches_without_losing_expansion_or_other_sessions() {
        let mut state = State::for_test();
        let path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: path.clone(),
            pinned: true,
            working_dir: None,
        }];
        state.project = Some(0);
        let id = state.add_session_for_test(0, path.clone(), Some(path.clone()));
        state.set_handover_agent_for_test(id, Agent::Codex, Status::Working);
        state.sessions[0].custom_name = Some("Monorepo 排版检查".into());
        let other = state.add_session_for_test(0, path.clone(), Some(path));
        state.toggle_project(0);
        let mut rt = rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        for term in ["排版", "monorepo", "Codex", &format!("#{id}")] {
            rt.update(|s, _| s.project_filter = rune::TextEdit::new(term.to_owned()));
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            assert!(
                rt.presented(&format!("select-agent-{id}")).is_some(),
                "{term}"
            );
            assert_eq!(rt.state.selected_session().unwrap().id, other);
        }
        rt.update(|s, _| s.project_filter = rune::TextEdit::default());
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find(&format!("select-agent-{id}")).is_none());
        assert_eq!(rt.state.sessions.len(), 2);
        rt.update(|s, tx| {
            s.sidebar_collapsed = true;
            tx.focus_when_shown(crate::terminal_view::terminal_key(other), false);
        });
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        for shift in [false, true] {
            rt.key(rune::KeyEvent {
                key: rune::Key::Command('k'),
                mods: rune::Mods {
                    ctrl: true,
                    shift,
                    ..Default::default()
                },
            });
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.sidebar_collapsed, !shift);
        }
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(format!("#{id}")),
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.project_filter.text, format!("#{id}"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.selected_session().unwrap().id, id);
        assert!(rt.state.project_filter.text.is_empty());
    }

    #[test]
    fn history_agent_filter_filters_conversations_and_resets_selection() {
        let mut state = State::for_test();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::History;
        state.history = History::Ready(HistorySnapshot {
            conversations: vec![
                Conversation {
                    agent: "codex".into(),
                    session_id: "c1".into(),
                    cwd: Some(project_path.clone()),
                    body: None,
                    messages: vec![Message {
                        role: "user".into(),
                        text: "Codex 首轮任务".into(),
                        seq: 1,
                    }],
                },
                Conversation {
                    agent: "agy".into(),
                    session_id: "a1".into(),
                    cwd: Some(project_path),
                    body: None,
                    messages: vec![Message {
                        role: "user".into(),
                        text: "Antigravity 视觉改版".into(),
                        seq: 2,
                    }],
                },
            ],
            limited: false,
        });
        state.conversation = Some(0);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("conversation-row-0").is_some());
        assert!(runtime.presented("conversation-row-1").is_some());

        let ([fx, fy, fw, fh], _) = runtime
            .presented("history-filter-agy")
            .expect("agy filter pill");
        runtime.pointer_down(fx + fw * 0.5, fy + fh * 0.5);
        runtime.pointer_up(fx + fw * 0.5, fy + fh * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.history_agent_filter.as_deref(), Some("agy"));
        assert_eq!(runtime.state.conversation, Some(1));
        assert!(runtime.find("conversation-row-0").is_none());
        assert!(runtime.presented("conversation-row-1").is_some());

        let ([ax, ay, aw, ah], _) = runtime
            .presented("history-filter-all")
            .expect("all filter pill");
        runtime.pointer_down(ax + aw * 0.5, ay + ah * 0.5);
        runtime.pointer_up(ax + aw * 0.5, ay + ah * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.history_agent_filter.is_none());
        assert!(runtime.presented("conversation-row-0").is_some());
        assert!(runtime.presented("conversation-row-1").is_some());
    }

    #[test]
    fn outline_toggle_and_compact_default_control_command_list_visibility() {
        let mut state = State::for_test();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.section = Section::Terminal;
        let sid = state.add_session_for_test(0, project_path.clone(), Some(project_path));
        state.set_handover_agent_for_test(sid, Agent::Codex, Status::Ready);
        let display = state.terminal_display_mut(sid).unwrap();
        display.process("\x1b[2m›\x1b[22m 核对视觉改版\r\n".as_bytes());
        display.index_turns(true);
        assert_eq!(display.prompt_count(), 1);

        // Wide window shows outline by default and toggle collapses it.
        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(
            runtime
                .presented(&format!("terminal-commands-{sid}"))
                .is_some()
        );
        let ([tx, ty, tw, th], _) = runtime
            .presented("toggle-command-outline")
            .expect("outline toggle button");
        runtime.pointer_down(tx + tw * 0.5, ty + th * 0.5);
        runtime.pointer_up(tx + tw * 0.5, ty + th * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.find(&format!("terminal-commands-{sid}")).is_none());

        // Reset to auto and verify a true 900x560 compact viewport defaults to collapsed.
        let mut narrow_state = runtime.state;
        narrow_state.outline_open = None;
        let mut narrow_rt = rune::Runtime::new(
            narrow_state,
            view,
            (900.0, 560.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..5 {
            narrow_rt.frame(1.0 / 60.0);
        }
        assert!(!narrow_rt.state.outline_visible());
        assert!(
            narrow_rt
                .find(&format!("terminal-commands-{sid}"))
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn render_obsidian_craft_screenshots() {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};

        let gpu = Gpu::headless();
        let out_dir = std::path::PathBuf::from(".tmp/design-verify");
        std::fs::create_dir_all(&out_dir).unwrap();
        let render_shot = |name: &str, state: State, size: (f32, f32)| {
            let mut runtime = rune::Runtime::new(state, view, size, rune::Env::new(true, 1.0));
            runtime.window_focus(true);
            let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            let out = Offscreen::new(&gpu.device, size.0 as u32, size.1 as u32);
            for _ in 0..35 {
                runtime.frame(1.0 / 60.0);
            }
            renderer.upload_images(&gpu.device, &gpu.queue, &mut runtime.images);
            renderer.prepare(
                &gpu.device,
                &gpu.queue,
                &mut runtime.text.atlas,
                &runtime.instances,
                (out.width, out.height),
            );
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            renderer.draw(&mut enc, &out.view, runtime.clear_color());
            out.copy(&mut enc);
            renderer.submit(&gpu.queue, enc);
            let rgba = out.read(&gpu.device);
            write_png(&out_dir.join(name), out.width, out.height, &rgba).unwrap();
        };

        let build_rich_state = |section: Section| {
            let mut state = State::for_test();
            let (loaded, images) = std::sync::mpsc::channel();
            state.agent_icons = Some(crate::agent_icons::AgentIcons::load(std::sync::Arc::new(
                move || {
                    let _ = loaded.send(());
                },
            )));
            for _ in 0..=Agent::ALL.len() {
                images
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            }
            let p0 = std::path::PathBuf::from(r"F:\AgentWorkbench");
            let p1 = std::path::PathBuf::from(r"F:\wx-writer-studio");
            let p2 = std::path::PathBuf::from(r"D:\Projects\PromptRelay");
            state.catalog.projects = vec![
                Project {
                    path: p0.clone(),
                    pinned: true,
                    working_dir: None,
                },
                Project {
                    path: p1.clone(),
                    pinned: true,
                    working_dir: None,
                },
                Project {
                    path: p2,
                    pinned: false,
                    working_dir: None,
                },
            ];
            state.project = Some(0);
            state.section = section;
            let s1 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
            let s2 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
            let s3 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
            let s4 = state.add_session_for_test(1, p1.clone(), Some(p1.clone()));
            state.set_handover_agent_for_test(s1, Agent::Codex, Status::Working);
            state.set_handover_agent_for_test(s2, Agent::Antigravity, Status::Done);
            state.set_handover_agent_for_test(s3, Agent::Claude, Status::Blocked);
            state.set_handover_agent_for_test(s4, Agent::Kimi, Status::Blocked);
            state.sessions[2].handover_from = Some(s2);
            state.sessions[2].handover_generation = Some(2);
            state.sessions[2].workflow_doc = Some((
                SessionWorkflow::Handover,
                p0.join(".agents-go/handovers/demo.md"),
            ));
            if let Some(display) = state.terminal_display_mut(s1) {
                display.process(
                    concat!(
                        "\x1b[36mPS F:\\AgentWorkbench>\x1b[0m codex\r\n",
                        "\x1b[2mOpenAI Codex · workspace F:\\AgentWorkbench\x1b[0m\r\n\r\n",
                        "\x1b[2m›\x1b[22m 核对 Obsidian Craft V2 视觉改版规范与导轨对齐\r\n",
                        "已更新 DESIGN.md、src/ui.rs 与 src/terminal_view.rs。\r\n",
                        "\x1b[32m✓ 126 tests passed; 0 failed\x1b[0m\r\n\r\n",
                        "\x1b[2m›\x1b[22m 验证紧凑顶栏高度与暗面微折射玻璃胶囊\r\n",
                        "\x1b[34m• 执行态像素方块与焦点冷青彻底分离\x1b[0m\r\n",
                    )
                    .as_bytes(),
                );
                display.index_turns(true);
            }
            state.history = History::Ready(HistorySnapshot {
                conversations: vec![
                    Conversation {
                        agent: "codex".into(),
                        session_id: "0195c8e2-9f4a-4b7a-8e3f-6b578ae81e72".into(),
                        cwd: Some(p0.clone()),
                        body: None,
                        messages: vec![
                            Message {
                                role: "user".into(),
                                text: "落实 Obsidian Craft V2 视觉改版并保持 42px 紧凑顶栏。".into(),
                                seq: 1,
                            },
                            Message {
                                role: "assistant".into(),
                                text: "已完成四阶冷黑底面、四态解耦色板、置顶项目分组、统一 14px 弹窗与提示词足迹开关改造，全套测试通过。".into(),
                                seq: 2,
                            },
                        ],
                    },
                    Conversation {
                        agent: "agy".into(),
                        session_id: "f8d5f99a-44bf".into(),
                        cwd: Some(p0),
                        body: None,
                        messages: vec![Message {
                            role: "user".into(),
                            text: "排查 Antigravity 原生历史合并排序".into(),
                            seq: 3,
                        }],
                    },
                ],
                limited: false,
            });
            state.conversation = Some(0);
            state
        };

        let mut term_state = build_rich_state(Section::Terminal);
        let mut tx = Tx::default();
        term_state.select_session(1, &mut tx);
        render_shot("rune-terminal-1240.png", term_state, (1240.0, 780.0));

        let mut settings = build_rich_state(Section::Terminal);
        settings.sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        settings.settings_open = true;
        render_shot("rune-settings-900.png", settings, (900.0, 560.0));

        let mut named_state = build_rich_state(Section::Terminal);
        named_state.window_width = 800.0;
        named_state.sessions[0].auto_name =
            Some("验证自动会话命名在窄窗口中的省略效果，并保留会话编号、工作状态和右侧导航".into());
        named_state.select_session(1, &mut tx);
        render_shot("rune-session-title-800.png", named_state, (800.0, 560.0));

        // Additional visual verification shot covering reverse creation order, grouped chain,
        // and multi-branch handover rail links without overlapping intermediate cards.
        let mut handover_chain_state = build_rich_state(Section::Terminal);
        let p0 = handover_chain_state.catalog.projects[0].path.clone();
        let s5 = handover_chain_state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        let s6 = handover_chain_state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        handover_chain_state.set_handover_agent_for_test(s5, Agent::Codex, Status::Done);
        handover_chain_state.set_handover_agent_for_test(s6, Agent::OpenCode, Status::Ready);
        let s5_idx = handover_chain_state
            .sessions
            .iter()
            .position(|s| s.id == s5)
            .unwrap();
        handover_chain_state.sessions[s5_idx].handover_from = Some(3);
        handover_chain_state.sessions[s5_idx].handover_generation = Some(3);
        let s6_idx = handover_chain_state
            .sessions
            .iter()
            .position(|s| s.id == s6)
            .unwrap();
        handover_chain_state.sessions[s6_idx].handover_from = Some(2);
        handover_chain_state.sessions[s6_idx].handover_generation = Some(2);
        handover_chain_state.select_session(s5, &mut tx);
        render_shot(
            "rune-handover-links-1240.png",
            handover_chain_state,
            (1240.0, 780.0),
        );
        let mut phase2_state = build_rich_state(Section::Terminal);
        phase2_state.select_session(1, &mut tx);
        {
            let mut runtime = rune::Runtime::new(
                phase2_state,
                view,
                (1240.0, 780.0),
                rune::Env::new(true, 1.0),
            );
            runtime.window_focus(true);
            let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            let out = Offscreen::new(&gpu.device, 1240, 780);
            // One extra sidebar rotation lets both topbar pulse pairs enter the frame.
            for _ in 0..215 {
                runtime.frame(1.0 / 60.0);
            }
            renderer.upload_images(&gpu.device, &gpu.queue, &mut runtime.images);
            renderer.prepare(
                &gpu.device,
                &gpu.queue,
                &mut runtime.text.atlas,
                &runtime.instances,
                (out.width, out.height),
            );
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            renderer.draw(&mut enc, &out.view, runtime.clear_color());
            out.copy(&mut enc);
            renderer.submit(&gpu.queue, enc);
            let rgba = out.read(&gpu.device);
            write_png(
                &out_dir.join("rune-beam-phase2.png"),
                out.width,
                out.height,
                &rgba,
            )
            .unwrap();
        }
        render_shot(
            "rune-history-1240.png",
            build_rich_state(Section::History),
            (1240.0, 780.0),
        );
        let mut resume = build_rich_state(Section::History);
        resume.resume_dialog =
            resume.prepare_history_resume(0, "codex", "0195c8e2-9f4a-4b7a-8e3f-6b578ae81e72");
        render_shot("rune-resume-900.png", resume, (900.0, 560.0));
        let mut dialog_state = build_rich_state(Section::Terminal);
        dialog_state.open_handover_dialog_with_accounts(2, Vec::new);
        render_shot("rune-handover-1240.png", dialog_state, (1240.0, 780.0));
        let mut review_state = build_rich_state(Section::Terminal);
        review_state.open_session_workflow_dialog(
            2,
            SessionWorkflow::Review,
            || Agent::ALL.to_vec(),
            Vec::new,
        );
        render_shot("rune-review-dialog-900.png", review_state, (900.0, 560.0));
        let mut review_terminal = build_rich_state(Section::Terminal);
        let cwd = review_terminal.catalog.projects[0].path.clone();
        let reviewer = review_terminal.add_session_for_test(0, cwd.clone(), None);
        review_terminal.set_handover_agent_for_test(reviewer, Agent::Codex, Status::Done);
        let session = review_terminal.sessions.last_mut().unwrap();
        session.review_from = Some(2);
        session.workflow_doc = Some((
            SessionWorkflow::Review,
            cwd.join(".agents-go/reviews/demo.md"),
        ));
        session.display.process(
            "› 请读取审查材料并独立审查上一会话已完成的工作。\r\n\r\n审查发现\r\n1. [P2] 变更涉及的边界条件缺少回归测试。\r\n\r\n已验证：核对了任务要求与改动文件。\r\n待验证：运行真实终端的跨 Agent 流程。".as_bytes(),
        );
        render_shot(
            "rune-review-terminal-900.png",
            review_terminal,
            (900.0, 560.0),
        );
        let mut handover_account_state = build_rich_state(Section::Terminal);
        handover_account_state.set_handover_agent_for_test(1, Agent::Codex, Status::Ready);
        let accounts = handover_accounts_fixture(&["a", "b", "c", "d", "long-workspace-profile"]);
        handover_account_state.set_codex_home_for_test(1, accounts[2].config_dir.clone());
        handover_account_state.open_handover_dialog_with_accounts(1, || accounts);
        render_shot(
            "rune-handover-accounts-900.png",
            handover_account_state,
            (900.0, 560.0),
        );
        let mut quit_state = build_rich_state(Section::Terminal);
        let mut close_state = build_rich_state(Section::Terminal);
        close_state.ask_close(3);
        render_shot(
            "rune-terminal-close-popover-900.png",
            close_state,
            (900.0, 560.0),
        );
        quit_state.quit_dialog = true;
        render_shot("rune-quit-dialog-1240.png", quit_state, (1240.0, 780.0));

        let codex_accounts_fixture = vec![(
            Agent::Codex,
            vec![
                AgentAccount {
                    id: "default".into(),
                    label: "默认账号".into(),
                    path_hint: "~/.codex".into(),
                    tag: None,
                    badge: None,
                    config_dir: None,
                },
                AgentAccount {
                    id: "account-a".into(),
                    label: "账号 A".into(),
                    path_hint: "~/.codex-account-a".into(),
                    tag: Some("account-a".into()),
                    badge: Some("A".into()),
                    config_dir: Some(std::path::PathBuf::from(
                        r"C:\Users\Administrator\.codex-account-a",
                    )),
                },
                AgentAccount {
                    id: "account-b".into(),
                    label: "账号 B".into(),
                    path_hint: "~/.codex-account-b".into(),
                    tag: Some("account-b".into()),
                    badge: Some("B".into()),
                    config_dir: Some(std::path::PathBuf::from(
                        r"C:\Users\Administrator\.codex-account-b",
                    )),
                },
            ],
        )];
        let mut wheel_state = build_rich_state(Section::Terminal);
        wheel_state.set_codex_home_for_test(
            1,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-b",
            )),
        );
        wheel_state.select_session(1, &mut tx);
        wheel_state.open_terminal_launcher_for_test(
            0,
            vec![Agent::Antigravity, Agent::Codex, Agent::Claude, Agent::Kimi],
            codex_accounts_fixture.clone(),
        );
        render_shot("rune-launcher-wheel-1240.png", wheel_state, (1240.0, 780.0));

        let mut glow_claude_state = build_rich_state(Section::Terminal);
        glow_claude_state.set_codex_home_for_test(
            1,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-b",
            )),
        );
        glow_claude_state.select_session(1, &mut tx);
        glow_claude_state.open_terminal_launcher_for_test(
            0,
            vec![Agent::Antigravity, Agent::Codex, Agent::Claude, Agent::Kimi],
            codex_accounts_fixture.clone(),
        );
        glow_claude_state.set_launcher_hover(LauncherHover::Agent(Agent::Claude), true);
        render_shot(
            "rune-launcher-glow-claude-1240.png",
            glow_claude_state,
            (1240.0, 780.0),
        );

        let mut glow_agy_state = build_rich_state(Section::Terminal);
        glow_agy_state.set_codex_home_for_test(
            1,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-b",
            )),
        );
        glow_agy_state.select_session(1, &mut tx);
        glow_agy_state.open_terminal_launcher_for_test(
            0,
            vec![Agent::Antigravity, Agent::Codex, Agent::Claude, Agent::Kimi],
            codex_accounts_fixture.clone(),
        );
        glow_agy_state.set_launcher_hover(LauncherHover::Agent(Agent::Antigravity), true);
        render_shot(
            "rune-launcher-glow-agy-1240.png",
            glow_agy_state,
            (1240.0, 780.0),
        );

        let mut account_state = build_rich_state(Section::Terminal);
        account_state.set_codex_home_for_test(
            1,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-b",
            )),
        );
        account_state.select_session(1, &mut tx);
        account_state.open_terminal_launcher_for_test(
            0,
            vec![Agent::Antigravity, Agent::Codex, Agent::Claude, Agent::Kimi],
            codex_accounts_fixture,
        );
        account_state.select_launcher_agent(Agent::Codex, &mut tx);
        render_shot(
            "rune-launcher-accounts-1240.png",
            account_state,
            (1240.0, 780.0),
        );
    }

    #[test]
    fn terminal_launcher_wheel_accounts_and_badges_work_end_to_end() {
        let mut state = State::for_test();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        let sid = state.add_session_for_test(0, project_path.clone(), Some(project_path));
        state.set_handover_agent_for_test(sid, Agent::Codex, Status::Ready);
        state.set_codex_home_for_test(
            sid,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-b",
            )),
        );
        let mut tx = Tx::default();
        state.select_session(sid, &mut tx);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        // Sidebar corner badge, sidebar pill, and topbar pill render for multi-account session.
        assert!(
            runtime
                .presented(&format!("agent-account-corner-{sid}"))
                .is_some()
        );
        assert!(runtime.presented(&format!("account-badge-{sid}")).is_some());
        assert!(runtime.presented("topbar-account-tag").is_some());

        // Open launcher wheel with deterministic detected agents & Codex multi-accounts.
        runtime.update(|state, _| {
            state.open_terminal_launcher_for_test(
                0,
                vec![Agent::Antigravity, Agent::Codex, Agent::Claude],
                vec![(
                    Agent::Codex,
                    vec![
                        AgentAccount {
                            id: "default".into(),
                            label: "默认账号".into(),
                            path_hint: "~/.codex".into(),
                            tag: None,
                            badge: None,
                            config_dir: None,
                        },
                        AgentAccount {
                            id: "account-a".into(),
                            label: "账号 A".into(),
                            path_hint: "~/.codex-account-a".into(),
                            tag: Some("account-a".into()),
                            badge: Some("A".into()),
                            config_dir: Some(std::path::PathBuf::from(
                                r"C:\Users\Administrator\.codex-account-a",
                            )),
                        },
                        AgentAccount {
                            id: "account-b".into(),
                            label: "账号 B".into(),
                            path_hint: "~/.codex-account-b".into(),
                            tag: Some("account-b".into()),
                            badge: Some("B".into()),
                            config_dir: Some(std::path::PathBuf::from(
                                r"C:\Users\Administrator\.codex-account-b",
                            )),
                        },
                    ],
                )],
            );
        });
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("terminal-launcher-wheel").is_some());
        assert!(runtime.presented("launcher-agent-agy").is_some());
        assert!(runtime.presented("launcher-agent-codex").is_some());
        assert!(runtime.presented("launcher-agent-multi-codex").is_some());
        assert!(runtime.presented("launcher-agent-claude").is_some());
        assert!(runtime.find("launcher-agent-opencode").is_none());
        assert!(runtime.presented("launcher-shell").is_some());

        // Clicking Codex opens the multi-account picker card.
        let ([cx, cy, cw, ch], _) = runtime
            .presented("launcher-agent-codex")
            .expect("codex wheel button");
        runtime.pointer_down(cx + cw * 0.5, cy + ch * 0.5);
        runtime.pointer_up(cx + cw * 0.5, cy + ch * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("terminal-launcher-accounts").is_some());
        assert!(runtime.presented("launcher-account-default").is_some());
        assert!(runtime.presented("launcher-account-account-a").is_some());
        assert!(runtime.presented("launcher-account-account-b").is_some());

        // Clicking back returns to the radial wheel.
        let ([bx, by, bw, bh], _) = runtime.presented("launcher-back").expect("back button");
        runtime.pointer_down(bx + bw * 0.5, by + bh * 0.5);
        runtime.pointer_up(bx + bw * 0.5, by + bh * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("terminal-launcher-wheel").is_some());

        // Pressing Esc dismisses the launcher cleanly.
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.terminal_launcher.is_none());
        assert!(runtime.find("terminal-launcher-dialog").is_none());

        // Clicking project '+' opens the launcher anchored below '+', with bloom motion.
        let ([px, py, pw, ph], _) = runtime
            .presented("new-terminal-0")
            .expect("project plus button");
        runtime.pointer_down(px + pw * 0.5, py + ph * 0.5);
        runtime.pointer_up(px + pw * 0.5, py + ph * 0.5);
        for _ in 0..25 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.terminal_launcher.is_some());
        let ([wx, wy, ww, wh], _) = runtime
            .presented("terminal-launcher-wheel")
            .expect("anchored launcher wheel");
        // Wheel expands centered on the clicked project '+' button (clamped safely to viewport).
        let plus_cx = px + pw * 0.5;
        let plus_cy = py + ph * 0.5;
        let wheel_cx = wx + ww * 0.5;
        let wheel_cy = wy + wh * 0.5;
        assert!((wheel_cx - plus_cx).abs() <= 2.0);
        let expected_wheel_top = (plus_cy - wh * 0.5).max(8.0);
        assert!((wy - expected_wheel_top).abs() <= 2.0);
        assert!(plus_cy >= wy && plus_cy <= wy + wh);
        let _ = wheel_cy;

        // Re-seed deterministic agents to verify hover glow + pointer-leave auto-close.
        runtime.update(|state, _| {
            state.open_terminal_launcher_for_test(
                0,
                vec![Agent::Antigravity, Agent::Claude],
                vec![],
            );
        });
        for _ in 0..25 {
            runtime.frame(1.0 / 60.0);
        }
        let ([clx, cly, clw, clh], _) = runtime
            .presented("launcher-agent-claude")
            .expect("claude petal");
        runtime.pointer_move(clx + clw * 0.5, cly + clh * 0.5);
        for _ in 0..4 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(
            runtime
                .state
                .terminal_launcher
                .as_ref()
                .and_then(|l| l.hovered),
            Some(LauncherHover::Agent(Agent::Claude))
        );
        assert!(
            runtime
                .state
                .terminal_launcher
                .as_ref()
                .is_some_and(|l| l.pointer_entered)
        );

        // Moving pointer outside the wheel closes it automatically after the leave grace delay.
        runtime.pointer_move(wx + ww + 80.0, wy + wh + 80.0);
        for _ in 0..16 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.terminal_launcher.is_none());

        // Zero-agent wheel still presents the PowerShell node cleanly and closes on outside click.
        runtime.update(|state, _| {
            state.open_terminal_launcher_for_test(0, vec![], vec![]);
        });
        for _ in 0..25 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.presented("launcher-shell").is_some());
        runtime.pointer_down(900.0, 600.0);
        runtime.pointer_up(900.0, 600.0);
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.terminal_launcher.is_none());
    }

    #[test]
    fn narrow_sidebar_keeps_long_account_pill_and_handover_badge_within_bounds() {
        let mut state = State::for_test();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        let s1 = state.add_session_for_test(0, project_path.clone(), Some(project_path.clone()));
        let s2 = state.add_session_for_test(0, project_path.clone(), Some(project_path));
        state.set_handover_agent_for_test(s1, Agent::Codex, Status::Done);
        state.set_handover_agent_for_test(s2, Agent::Codex, Status::Ready);
        state.sessions[1].handover_from = Some(s1);
        state.sessions[1].handover_generation = Some(2);
        state.set_codex_home_for_test(
            s2,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-very-long-workspace-profile",
            )),
        );

        let mut runtime =
            rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([nx, _, nw, _], _) = runtime
            .presented(&format!("agent-node-{s2}"))
            .expect("agent row");
        let ([ax, _, aw, _], _) = runtime
            .presented(&format!("account-badge-{s2}"))
            .expect("account badge");
        let ([hx, _, hw, _], _) = runtime
            .presented(&format!("handover-badge-{s2}"))
            .expect("handover badge");
        assert!(ax + aw <= nx + nw + 0.5);
        assert!(hx + hw <= nx + nw + 0.5);
    }

    #[test]
    fn window_close_request_opens_quit_confirmation_with_two_actions() {
        let mut state = State::for_test();
        let project_path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: project_path.clone(),
            pinned: false,
            working_dir: None,
        }];
        state.project = Some(0);
        state.add_session_for_test(0, project_path.clone(), Some(project_path));

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }

        runtime.update(State::request_quit);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.quit_dialog);
        assert!(runtime.presented("quit-workbench-dialog").is_some());
        assert!(runtime.presented("quit-minimize-tray").is_some());
        assert!(runtime.presented("quit-confirm-exit").is_some());

        // Pressing Esc dismisses the modal cleanly.
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.quit_dialog);
        assert!(runtime.find("quit-workbench-dialog").is_none());

        runtime.update(State::request_quit);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.quit_dialog);
        let ([tx, ty, tw, th], _) = runtime
            .presented("quit-minimize-tray")
            .expect("minimize to tray button");
        runtime.pointer_down(tx + tw * 0.5, ty + th * 0.5);
        runtime.pointer_up(tx + tw * 0.5, ty + th * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.quit_dialog);
    }

    #[test]
    fn pending_queue_bar_opens_modal_and_switches_to_selected_session() {
        let mut state = State::for_test();
        let p0 = std::path::PathBuf::from(r"F:\AgentWorkbench");
        let p1 = std::path::PathBuf::from(r"F:\wx-writer-studio");
        state.catalog.projects = vec![
            Project {
                path: p0.clone(),
                pinned: true,
                working_dir: None,
            },
            Project {
                path: p1.clone(),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(0);
        let s1 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        let s2 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        let s3 = state.add_session_for_test(1, p1.clone(), Some(p1.clone()));
        state.set_handover_agent_for_test(s1, Agent::Codex, Status::Working);
        state.set_handover_agent_for_test(s2, Agent::Claude, Status::Blocked);
        state.set_handover_agent_for_test(s3, Agent::Kimi, Status::Blocked);
        if let Some(display) = state.terminal_display_mut(s2) {
            display.process(b"Waiting approval: cargo test --locked?\r\n");
            display.refresh_watch_preview();
        }
        state.select_project_session_for_test(0, s1);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }

        // Right arrow still reveals without switching active session.
        let ([ax, ay, aw, ah], _) = runtime
            .presented("pending-session")
            .expect("pending arrow button");
        runtime.pointer_down(ax + aw * 0.5, ay + ah * 0.5);
        runtime.pointer_up(ax + aw * 0.5, ay + ah * 0.5);
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.pending_queue_open);
        assert_eq!(runtime.state.selected_session().map(|s| s.id), Some(s1));

        // Left primary bar opens the pending queue modal with all waiting sessions.
        let ([px, py, pw, ph], _) = runtime
            .presented("pending-queue-open")
            .expect("pending queue open button");
        runtime.pointer_down(px + pw * 0.5, py + ph * 0.5);
        runtime.pointer_up(px + pw * 0.5, py + ph * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.pending_queue_open);
        assert!(runtime.presented("pending-queue-dialog").is_some());
        assert!(
            runtime
                .presented(&format!("pending-queue-item-{s2}"))
                .is_some()
        );
        let ([ix, iy, iw, ih], _) = runtime
            .presented(&format!("pending-queue-item-{s3}"))
            .expect("pending queue item");
        runtime.pointer_down(ix + iw * 0.5, iy + ih * 0.5);
        runtime.pointer_up(ix + iw * 0.5, iy + ih * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.pending_queue_open);
        assert_eq!(runtime.state.selected_session().map(|s| s.id), Some(s3));
        assert_eq!(runtime.state.project, Some(1));
    }

    #[test]
    fn sidebar_collapse_switches_to_rail_and_preserves_custom_width() {
        let mut state = State::for_test();
        let p0 = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: p0.clone(),
            pinned: true,
            working_dir: None,
        }];
        state.project = Some(0);
        state.sidebar_width = Some(340.0);
        let s1 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        state.set_handover_agent_for_test(s1, Agent::Codex, Status::Working);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([_, _, sw, _], _) = runtime.presented("sidebar").expect("expanded sidebar");
        assert!((sw - 340.0).abs() < 1.0);
        assert!(runtime.presented("sidebar-divider").is_some());

        let ([cx, cy, cw, ch], _) = runtime
            .presented("sidebar-collapse-toggle")
            .expect("collapse button");
        runtime.pointer_down(cx + cw * 0.5, cy + ch * 0.5);
        runtime.pointer_up(cx + cw * 0.5, cy + ch * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.sidebar_collapsed);
        let ([_, _, rw, _], _) = runtime.presented("sidebar-rail").expect("collapsed rail");
        assert!((rw - SIDEBAR_RAIL_WIDTH).abs() < 1.0);
        assert!(runtime.find("sidebar-divider").is_none());
        assert!(runtime.presented(&format!("rail-session-{s1}")).is_some());
        assert!(runtime.presented("rail-new-terminal").is_some());

        let ([ex, ey, ew, eh], _) = runtime
            .presented("sidebar-expand-toggle")
            .expect("expand button");
        runtime.pointer_down(ex + ew * 0.5, ey + eh * 0.5);
        runtime.pointer_up(ex + ew * 0.5, ey + eh * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.sidebar_collapsed);
        let ([_, _, sw2, _], _) = runtime.presented("sidebar").expect("re-expanded sidebar");
        assert!((sw2 - 340.0).abs() < 1.0);
    }

    #[test]
    fn monitor_default_and_compact_queue_do_not_send_input() {
        let path = std::path::PathBuf::from(r"F:\demo");
        for (width, height) in [(900.0, 560.0), (1240.0, 780.0), (1440.0, 900.0)] {
            let mut s = State::for_test();
            s.catalog.projects = vec![Project {
                path: path.clone(),
                pinned: true,
                working_dir: None,
            }];
            let main = s.add_session_for_test(0, path.clone(), Some(path.clone()));
            let wait = s.add_session_for_test(0, path.clone(), Some(path.clone()));
            s.set_handover_agent_for_test(main, Agent::Codex, Status::Working);
            s.set_handover_agent_for_test(wait, Agent::Claude, Status::Blocked);
            let line = "workspace initialized in F:\\AgentWorkbench, ready to run";
            s.terminal_display_mut(main)
                .unwrap()
                .process(format!("{line}\r\n").as_bytes());
            let display = s.terminal_display_mut(wait).unwrap();
            display.process("◆ 是否允许执行 cargo test --locked？\r\n".as_bytes());
            display.refresh_watch_preview();
            s.select_project_session_for_test(0, main);
            let mut rt = rune::Runtime::new(s, view, (width, height), rune::Env::new(true, 1.0));
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(
                rt.presented("parallel-watch-panel").is_some(),
                width > 900.0
            );
            assert_eq!(rt.presented("pending-strip").is_some(), width == 900.0);
            assert_eq!(rt.presented("copy-terminal").unwrap().0[2], 112.0);
            let screen = rt.state.terminal_display_mut(main).unwrap().live_screen();
            assert!(screen.contains(line), "width={width}, screen={screen:?}");
            let target = if width == 900.0 {
                format!("pending-strip-{wait}")
            } else {
                format!("watch-card-{wait}")
            };
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some("cargo test --locked"))
            );
            for (key, expected) in [(target.as_str(), wait), ("return-session", main)] {
                let ([x, y, w, h], _) = rt.presented(key).expect(key);
                rt.pointer_down(x + w / 2.0, y + h / 2.0);
                rt.pointer_up(x + w / 2.0, y + h / 2.0);
                for _ in 0..10 {
                    rt.frame(1.0 / 60.0);
                }
                assert_eq!(rt.state.selected_session().unwrap().id, expected);
                assert_eq!(
                    rt.state
                        .sessions
                        .iter()
                        .find(|s| s.id == wait)
                        .unwrap()
                        .agent,
                    Some((Agent::Claude, Status::Blocked))
                );
            }
        }
    }

    #[test]
    fn parallel_watch_orders_by_priority_switches_session_and_coexists_with_bottom_trail() {
        let mut state = State::for_test();
        // Exercise opening monitoring with a user-pinned trail, independent of the wide default.
        state.parallel_watch_open = false;
        state.outline_open = Some(true);
        let p0 = std::path::PathBuf::from(r"F:\AgentWorkbench");
        let p1 = std::path::PathBuf::from(r"F:\wx-writer-studio");
        state.catalog.projects = vec![
            Project {
                path: p0.clone(),
                pinned: true,
                working_dir: None,
            },
            Project {
                path: p1.clone(),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(0);
        let s_main = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        let s_done = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        let s_work = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        let s_wait = state.add_session_for_test(1, p1.clone(), Some(p1.clone()));
        state.set_handover_agent_for_test(s_main, Agent::Codex, Status::Working);
        state.set_handover_agent_for_test(s_done, Agent::Antigravity, Status::Done);
        state.set_handover_agent_for_test(s_work, Agent::Kimi, Status::Working);
        state.set_handover_agent_for_test(s_wait, Agent::Claude, Status::Blocked);
        if let Some(display) = state.terminal_display_mut(s_main) {
            display.process(b"\x1b[2m\xe2\x80\xba\x1b[22m check parallel watch layout\r\n");
            display.index_turns(true);
        }
        if let Some(display) = state.terminal_display_mut(s_wait) {
            display.process(b"Allow running cargo test --locked?\r\n");
            display.refresh_watch_preview();
        }
        state.select_project_session_for_test(0, s_main);

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }

        let ([wx, wy, ww, wh], _) = runtime
            .presented("toggle-parallel-watch")
            .expect("parallel watch toggle");
        runtime.pointer_down(wx + ww * 0.5, wy + wh * 0.5);
        runtime.pointer_up(wx + ww * 0.5, wy + wh * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.parallel_watch_open);
        assert!(runtime.presented("parallel-watch-panel").is_some());

        // Cards ordered: Blocked (s_wait) < Working (s_work) < Done (s_done).
        let ([_, y_wait, _, _], _) = runtime
            .presented(&format!("watch-card-{s_wait}"))
            .expect("blocked watch card");
        let ([_, y_work, _, _], _) = runtime
            .presented(&format!("watch-card-{s_work}"))
            .expect("working watch card");
        let ([_, y_done, _, _], _) = runtime
            .presented(&format!("watch-card-{s_done}"))
            .expect("done watch card");
        assert!(y_wait < y_work && y_work < y_done);

        // Prompt trail automatically drops to bottom strip when watch panel is open at 1240px.
        let ([_, term_y, _, term_h], _) = runtime
            .presented(&format!("terminal-{s_main}"))
            .expect("main terminal");
        let ([_, trail_y, _, trail_h], _) = runtime
            .presented(&format!("terminal-commands-{s_main}"))
            .expect("bottom prompt trail");
        assert!(trail_y >= term_y + term_h - 1.0);
        assert!(trail_h < 70.0);

        // Clicking a watch card switches the active main session.
        let ([cx, cy, cw, ch], _) = runtime
            .presented(&format!("watch-card-{s_wait}"))
            .expect("blocked card click target");
        runtime.pointer_down(cx + cw * 0.5, cy + ch * 0.5);
        runtime.pointer_up(cx + cw * 0.5, cy + ch * 0.5);
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        assert_eq!(runtime.state.selected_session().map(|s| s.id), Some(s_wait));
        assert_eq!(runtime.state.project, Some(1));

        // Compact 900x560 keeps the parallel watch panel strictly inside window bounds.
        let compact_state = runtime.state;
        let mut compact_runtime = rune::Runtime::new(
            compact_state,
            view,
            (900.0, 560.0),
            rune::Env::new(true, 1.0),
        );
        // Let the initial 1240 -> 900 window and sidebar transition settle.
        for _ in 0..70 {
            compact_runtime.frame(1.0 / 60.0);
        }
        assert!(compact_runtime.find("parallel-watch-panel").is_none());
        let before = compact_runtime.presented("terminal-main-card").unwrap().0;
        let ([x, y, w, h], _) = compact_runtime.presented("toggle-parallel-watch").unwrap();
        compact_runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        compact_runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        for _ in 0..70 {
            compact_runtime.frame(1.0 / 60.0);
        }
        assert_eq!(
            before,
            compact_runtime.presented("terminal-main-card").unwrap().0
        );
        assert!(before[2] > 620.0);
        let ([px, _, pw, _], _) = compact_runtime
            .presented("parallel-watch-panel")
            .expect("compact parallel watch panel");
        assert!(px + pw <= 900.5);
    }

    #[test]
    fn collapsed_rail_close_popover_anchors_to_rail_session_and_quit_clears_pending_modal() {
        let mut state = State::for_test();
        let p0 = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: p0.clone(),
            pinned: true,
            working_dir: None,
        }];
        state.project = Some(0);
        let s1 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
        state.set_handover_agent_for_test(s1, Agent::Codex, Status::Working);
        state.toggle_sidebar_collapsed();

        let mut runtime =
            rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([rx, ry, rw, rh], _) = runtime
            .presented(&format!("rail-session-{s1}"))
            .expect("rail session icon");

        // Trigger close confirmation while collapsed and confirm popover anchors beside the rail icon.
        runtime.update(move |s, _| s.ask_close(s1));
        for _ in 0..5 {
            runtime.frame(1.0 / 60.0);
        }
        let ([pop_x, pop_y, _, pop_h], _) = runtime
            .presented("terminal-close-popover")
            .expect("close popover in collapsed mode");
        assert!(pop_x >= rx + rw);
        assert!(pop_x < rx + rw + 40.0);
        assert!((pop_y + pop_h * 0.5 - (ry + rh * 0.5)).abs() < 40.0);

        // Requesting quit dismisses pending_queue_open so dialogs never stack.
        runtime.update(|s, _| {
            s.closing = None;
            s.open_pending_queue();
        });
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.pending_queue_open);
        assert!(runtime.presented("pending-queue-dialog").is_some());

        runtime.update(State::request_quit);
        for _ in 0..3 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(!runtime.state.pending_queue_open);
        assert!(runtime.state.quit_dialog);
        assert!(runtime.find("pending-queue-dialog").is_none());
        assert!(runtime.presented("quit-workbench-dialog").is_some());
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn render_workbench_upgrade_screenshots() {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};

        let gpu = Gpu::headless();
        let out_dir = std::path::PathBuf::from(".tmp/design-verify");
        std::fs::create_dir_all(&out_dir).unwrap();
        let render_shot = |name: &str, state: State, size: (f32, f32)| {
            let mut runtime = rune::Runtime::new(state, view, size, rune::Env::new(true, 1.0));
            let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            let out = Offscreen::new(&gpu.device, size.0 as u32, size.1 as u32);
            for _ in 0..35 {
                runtime.frame(1.0 / 60.0);
            }
            renderer.upload_images(&gpu.device, &gpu.queue, &mut runtime.images);
            renderer.prepare(
                &gpu.device,
                &gpu.queue,
                &mut runtime.text.atlas,
                &runtime.instances,
                (out.width, out.height),
            );
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            renderer.draw(&mut enc, &out.view, runtime.clear_color());
            out.copy(&mut enc);
            renderer.submit(&gpu.queue, enc);
            let rgba = out.read(&gpu.device);
            write_png(&out_dir.join(name), out.width, out.height, &rgba).unwrap();
        };

        let build_demo_state = || {
            let mut state = State::for_test();
            let (loaded, images) = std::sync::mpsc::channel();
            state.agent_icons = Some(crate::agent_icons::AgentIcons::load(std::sync::Arc::new(
                move || {
                    let _ = loaded.send(());
                },
            )));
            for _ in 0..=Agent::ALL.len() {
                images
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            }
            let p0 = std::path::PathBuf::from(r"F:\AgentWorkbench");
            let p1 = std::path::PathBuf::from(r"F:\wx-writer-studio");
            let p2 = std::path::PathBuf::from(r"D:\Projects\PromptRelay");
            state.catalog.projects = vec![
                Project {
                    path: p0.clone(),
                    pinned: true,
                    working_dir: None,
                },
                Project {
                    path: p1.clone(),
                    pinned: true,
                    working_dir: None,
                },
                Project {
                    path: p2,
                    pinned: false,
                    working_dir: None,
                },
            ];
            state.project = Some(0);
            let s1 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
            let s2 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
            let s3 = state.add_session_for_test(0, p0.clone(), Some(p0.clone()));
            let s4 = state.add_session_for_test(1, p1.clone(), Some(p1.clone()));
            state.set_handover_agent_for_test(s1, Agent::Codex, Status::Working);
            state.set_handover_agent_for_test(s2, Agent::Antigravity, Status::Done);
            state.set_handover_agent_for_test(s3, Agent::Claude, Status::Blocked);
            state.set_handover_agent_for_test(s4, Agent::Kimi, Status::Blocked);
            state.sessions[2].handover_from = Some(s2);
            state.sessions[2].handover_generation = Some(2);
            state.select_project_session_for_test(0, s1);

            if let Some(display) = state.terminal_display_mut(s1) {
                display.process(
                    concat!(
                        "\x1b[36mPS F:\\AgentWorkbench>\x1b[0m codex\r\n",
                        "\x1b[2mOpenAI Codex · workspace F:\\AgentWorkbench\x1b[0m\r\n\r\n",
                        "\x1b[2m›\x1b[22m 核对精细项目树名称防截断与交接导轨精准对齐效果\r\n",
                        "已更新 src/ui.rs 与 src/terminal_view.rs，释放行尾状态空间。\r\n",
                        "\x1b[32m✓ 155 tests passed; 0 failed\x1b[0m\r\n\r\n",
                        "\x1b[2m›\x1b[22m 验证收起项目树窄轨、并行监看卡片与提示词足迹多行回看体验\r\n",
                        "\x1b[34m• 正在渲染五组离屏画面进行视觉验收\x1b[0m\r\n",
                    )
                    .as_bytes(),
                );
                display.index_turns(true);
                display.refresh_watch_preview();
            }
            if let Some(display) = state.terminal_display_mut(s2) {
                display.process(
                    "已完成 Antigravity 原生历史合并排序验证。\r\n✓ 已交接至 Claude Code #3\r\n"
                        .as_bytes(),
                );
                display.refresh_watch_preview();
            }
            if let Some(display) = state.terminal_display_mut(s3) {
                display.process(
                    "接棒文档已读取，准备验证侧栏布局与单测。\r\n◆ 是否允许执行 cargo test --locked？\r\n"
                        .as_bytes(),
                );
                display.refresh_watch_preview();
            }
            if let Some(display) = state.terminal_display_mut(s4) {
                display.process(
                    "已读取 wx-writer-studio 配置并生成草稿。\r\n◆ 是否允许执行 npm test？\r\n"
                        .as_bytes(),
                );
                display.refresh_watch_preview();
            }
            (state, s1)
        };

        if let Ok(folder) = std::env::var("AWOK_INBOX_SHOTS") {
            let path = std::path::PathBuf::from(&folder);
            assert!(path.components().count() == 1 && folder.starts_with("inbox-"));
            std::fs::create_dir_all(out_dir.join(&path)).unwrap();
            let shot =
                |name: &str, state, size| render_shot(&format!("{folder}/{name}.png"), state, size);
            if folder.starts_with("inbox-topbar") {
                for (name, width, status, short) in [
                    ("compact", 900., Status::Blocked, Some(86)),
                    ("default", 1240., Status::Ready, None),
                    ("wide", 1460., Status::Working, Some(86)),
                    ("details", 900., Status::Ready, Some(86)),
                ] {
                    let (mut state, id) = build_demo_state();
                    state.sessions[0].agent = Some((Agent::Codex, status));
                    state.sessions[0].custom_name = Some("将对话记录改为会话历史".into());
                    state.set_codex_home_for_test(id, Some(r"C:\Demo\.codex-account-c".into()));
                    state.example_quota(id, short);
                    if name == "details" {
                        let mut quota = state.quota_label(&state.sessions[0]).unwrap();
                        quota.update = format!("account-c · {}", quota.update);
                        state.quota_details = Some(quota);
                    }
                    shot(name, state, (width, 560.));
                }
                return;
            }
            if folder.starts_with("inbox-desk") {
                use crate::app::desk::{Page, Risk};
                for (name, w, h) in [
                    ("queue", 900., 560.),
                    ("restore", 1240., 780.),
                    ("risks", 900., 560.),
                    ("quota", 900., 560.),
                    ("wide", 1460., 780.),
                    ("inbox", 900., 560.),
                    ("empty", 1240., 780.),
                    ("files", 900., 560.),
                ] {
                    let (mut state, id) = build_demo_state();
                    state.sessions[0].custom_name =
                        Some("检查工作台布局与终端标题栏窄窗表现".into());
                    state.set_codex_home_for_test(id, Some(r"C:\Demo\.codex-account-c".into()));
                    state.example_quota(id, Some(76));
                    state.show_desk(Page::Tasks);
                    for task in [
                        "补齐跨日重置时间测试",
                        "验证队列在人工输入时暂停",
                        "复核恢复现场与窄窗布局",
                    ] {
                        state.desk.draft.text = task.into();
                        state.add_task();
                    }
                    match name {
                        "restore" => {
                            state.desk.saved = state
                                .sessions
                                .iter()
                                .filter_map(|s| state.seat(s.id))
                                .collect();
                            state.desk.saved[0].conversation =
                                Some("11111111-1111-1111-1111-111111111111".into());
                            state.show_desk(Page::Restore);
                        }
                        "risks" => {
                            state.show_desk(Page::Risks);
                            let file = crate::preview::Change {
                                root: r"F:\AgentWorkbench".into(),
                                path: "src/app.rs".into(),
                                status: " M".into(),
                            };
                            state.desk.risks.files.push(Risk {
                                file: file.clone(),
                                ids: vec![1, 2],
                                shared: true,
                            });
                            state.work.preview.file = Some(file);
                            state.work.preview.content=Some(crate::preview::Content::Difference("未暂存\n@@ -23,2 +23,3 @@\n-    refresh();\n+    refresh();\n+    update_tasks();".into()));
                        }
                        "quota" | "wide" => state.work.open = false,
                        "empty" => {
                            for s in &mut state.sessions {
                                s.agent = Some((Agent::Codex, Status::Done));
                            }
                            state.open_work();
                        }
                        "files" => {
                            state.open_work();
                            state.desk.page = Page::Changes;
                            state.work.preview.content = Some(crate::preview::Content::List(vec![
                                crate::preview::Change {
                                    root: r"F:\AgentWorkbench".into(),
                                    path: "src/app.rs".into(),
                                    status: " M".into(),
                                },
                            ]));
                        }
                        "inbox" => {
                            state.sessions[1].review_from = Some(id);
                            state.desk.queues.get_mut(&id).unwrap().problem =
                                Some("没有收到任务回执，已暂停后续任务".into());
                            state.work.hook(
                                &state.sessions[1],
                                &awok::prompt_trail::Event {
                                    terminal: [0; 16],
                                    agent: "agy".into(),
                                    reply: true,
                                    submission: awok::prompt_trail::Submission {
                                        conversation: "demo".into(),
                                        turn: "1".into(),
                                        text: "[P1] 账号切换后仍显示旧额度，请检查刷新逻辑。"
                                            .into(),
                                        truncated: false,
                                    },
                                },
                            );
                            state.open_work()
                        }
                        _ => {}
                    }
                    shot(name, state, (w, h));
                }
                return;
            }
            let (mut demo, id) = build_demo_state();
            demo.sessions[1].agent = Some((Agent::Antigravity, Status::Working));
            shot("monitor", demo, (1240., 780.));
            for (name, size) in [
                ("wide", (1240., 780.)),
                ("narrow", (900., 560.)),
                ("changes", (900., 560.)),
                ("diff", (900., 560.)),
            ] {
                let (mut state, _) = build_demo_state();
                state.sessions[1].review_from = Some(id);
                state.set_handover_agent_for_test(id, Agent::Codex, Status::Done);
                state
                    .work
                    .track_review(state.sessions[1].id, id, Agent::Codex);
                for (index, body) in [
                    (0, "已调整终端选区和滚动条，完成 Windows 管道测试。"),
                    (
                        1,
                        "[P1] src/app.rs · 退出时未排空最后一批输出，可能遗漏最终回复。\n[P2] src/ui.rs · 补充窄窗口的回归测试。\n已核对终端退出流程，未验证高 DPI 显示。",
                    ),
                ] {
                    state.work.hook(
                        &state.sessions[index],
                        &awok::prompt_trail::Event {
                            terminal: [0; 16],
                            reply: true,
                            agent: if index == 0 { "codex" } else { "agy" }.into(),
                            submission: awok::prompt_trail::Submission {
                                conversation: "test".into(),
                                turn: "one".into(),
                                text: body.into(),
                                truncated: false,
                            },
                        },
                    );
                }
                state.open_work();
                state.work.picked.push(0);
                if name == "changes" {
                    state.work.preview.visible = true;
                    state.work.preview.content = Some(crate::preview::Content::List(
                        ["src/app.rs", "src/work.rs", "src/ui/inbox.rs", "Cargo.toml"]
                            .into_iter()
                            .map(|path| crate::preview::Change {
                                root: ".".into(),
                                path: path.into(),
                                status: " M".into(),
                            })
                            .collect(),
                    ));
                }
                if name == "diff" {
                    state.work.preview.visible = true;
                    state.work.preview.file = Some(crate::preview::Change {
                        root: ".".into(),
                        path: "src/app.rs".into(),
                        status: " M".into(),
                    });
                    state.work.preview.content=Some(crate::preview::Content::Difference("未暂存\ndiff --git a/src/app.rs b/src/app.rs\n@@ -1,2 +1,3 @@\n-    update();\n+    work.poll(visible, tx);\n+    update();".into()));
                }
                shot(name, state, size);
            }
            return;
        }
        // 1. Refined project tree + multi-line prompt trail (1240x780)
        let (mut state1, _) = build_demo_state();
        state1.parallel_watch_open = false;
        render_shot("upgrade-tree-1240.png", state1, (1240.0, 780.0));

        // 2. Pending queue modal open (1240x780)
        let (mut state2, _) = build_demo_state();
        state2.open_pending_queue();
        render_shot("upgrade-pending-modal-1240.png", state2, (1240.0, 780.0));

        // 3. Collapsed rail + bottom prompt trail + replay highlight & floating return (1240x780)
        let (mut state3, s1) = build_demo_state();
        state3.toggle_sidebar_collapsed();
        let mut runtime3 =
            rune::Runtime::new(state3, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..10 {
            runtime3.frame(1.0 / 60.0);
        }
        if let Some(([x, y, w, h], _)) = runtime3.presented(&format!("terminal-command-{s1}-1")) {
            runtime3.pointer_down(x + w * 0.5, y + h * 0.5);
            runtime3.pointer_up(x + w * 0.5, y + h * 0.5);
        }
        for _ in 0..25 {
            runtime3.frame(1.0 / 60.0);
        }
        let mut renderer3 = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let out3 = Offscreen::new(&gpu.device, 1240, 780);
        renderer3.upload_images(&gpu.device, &gpu.queue, &mut runtime3.images);
        renderer3.prepare(
            &gpu.device,
            &gpu.queue,
            &mut runtime3.text.atlas,
            &runtime3.instances,
            (out3.width, out3.height),
        );
        let mut enc3 = gpu.device.create_command_encoder(&Default::default());
        renderer3.draw(&mut enc3, &out3.view, runtime3.clear_color());
        out3.copy(&mut enc3);
        renderer3.submit(&gpu.queue, enc3);
        let rgba3 = out3.read(&gpu.device);
        write_png(
            &out_dir.join("upgrade-collapsed-rail-1240.png"),
            out3.width,
            out3.height,
            &rgba3,
        )
        .unwrap();

        // 4. Parallel watch + bottom prompt trail coexistence (1240x780)
        let (mut state4, _) = build_demo_state();
        state4.outline_open = Some(true);
        render_shot("upgrade-parallel-watch-1240.png", state4, (1240.0, 780.0));

        // 5. Compact 900x560 with parallel watch open
        let (mut state5, _) = build_demo_state();
        state5.watch_popup = true;
        render_shot("upgrade-compact-900.png", state5, (900.0, 560.0));
        let (state6, _) = build_demo_state();
        render_shot("watch-default-1240.png", state6, (1240.0, 780.0));
        let (state7, _) = build_demo_state();
        render_shot("watch-strip-900.png", state7, (900.0, 560.0));
        let (state8, _) = build_demo_state();
        render_shot("watch-default-1440.png", state8, (1440.0, 900.0));
    }

    #[test]
    fn sidebar_add_menu_exposes_choose_folder_and_new_project_actions() {
        let mut state = State::for_test();
        state.catalog.projects.clear();
        state.project = None;
        let mut rt = rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        let ([x, y, w, h], _) = rt.presented("add-project-menu").expect("add-project-menu");
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(1.0 / 60.0);

        let menu = rt.popup_menu().expect("add-project popup menu");
        assert!(menu.find("add-project").is_some());
        assert!(menu.find("new-project").is_some());
    }

    #[test]
    fn sidebar_active_filter_sort_and_group_collapse_keep_layout_consistent() {
        let mut state = State::for_test();
        let p0 = std::path::PathBuf::from(r"F:\8KW-Projects");
        let p1 = std::path::PathBuf::from(r"F:\wx-writer-project");
        let p2 = std::path::PathBuf::from(r"F:\hanzi-chaichai");
        let p3 = std::path::PathBuf::from(r"F:\architecture-android-dev-1.5.12");
        state.catalog.projects = vec![
            Project {
                path: p0,
                pinned: true,
                working_dir: None,
            },
            Project {
                path: p1.clone(),
                pinned: true,
                working_dir: None,
            },
            Project {
                path: p2,
                pinned: false,
                working_dir: None,
            },
            Project {
                path: p3.clone(),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(3);
        let s1 = state.add_session_for_test(1, p1.clone(), Some(p1));
        let s2 = state.add_session_for_test(3, p3.clone(), Some(p3));
        state.set_handover_agent_for_test(s1, Agent::Antigravity, Status::Ready);
        state.set_handover_agent_for_test(s2, Agent::Codex, Status::Working);
        state.select_project_session_for_test(3, s2);

        let mut rt = rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        let click = |rt: &mut rune::Runtime<State>, key: &str| {
            let ([x, y, w, h], _) = rt.presented(key).expect(key);
            rt.pointer_down(x + w * 0.5, y + h * 0.5);
            rt.pointer_up(x + w * 0.5, y + h * 0.5);
            for _ in 0..8 {
                rt.frame(1.0 / 60.0);
            }
        };
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }

        // Collapse pinned group: pinned rows hide while unpinned active project stays aligned
        // with its glass pill and working border beam once the liquid spring settles.
        click(&mut rt, "sidebar-group-pinned");
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.sidebar_pinned_collapsed);
        assert!(rt.find("project-0").is_none());
        assert!(rt.find("project-1").is_none());
        let ([_, py, _, _], _) = rt.presented("project-3").expect("project-3 visible");
        let ([_, ay, _, _], _) = rt
            .presented(&format!("agent-node-{s2}"))
            .expect("agent-node visible");
        let ([_, pill_y, _, _], _) = rt.presented("sidebar-glass-pill").expect("glass pill");
        let ([_, beam_y, _, _], _) = rt
            .presented("project-border-beam-3")
            .expect("working border beam");
        assert!((pill_y - ay).abs() < 1.0, "pill_y={pill_y} ay={ay}");
        assert!((beam_y - py).abs() < 1.0, "beam_y={beam_y} py={py}");

        // Expand pinned group, then switch to Active-only filter.
        click(&mut rt, "sidebar-group-pinned");
        assert!(!rt.state.sidebar_pinned_collapsed);
        click(&mut rt, "sidebar-filter-active");
        assert!(rt.state.sidebar_active_only);
        assert!(rt.find("project-0").is_none());
        assert!(rt.find("project-2").is_none());
        assert!(rt.presented("project-1").is_some());
        assert!(rt.presented("project-3").is_some());

        // Toggle RecentActive sort: newer session project (p3, s2) bubbles above older (p1, s1).
        click(&mut rt, "sidebar-filter-all");
        click(&mut rt, "sidebar-sort-toggle");
        assert_eq!(rt.state.sidebar_sort, SidebarSort::RecentActive);
        let ([_, y3, _, _], _) = rt.presented("project-3").expect("project-3");
        let ([_, y1, _, _], _) = rt.presented("project-1").expect("project-1");
        let ([_, y0, _, _], _) = rt.presented("project-0").expect("project-0");
        assert!(y3 < y1 && y1 < y0, "y3={y3} y1={y1} y0={y0}");
    }

    #[test]
    fn sidebar_titled_session_displays_agent_meta_and_fits_narrow_width() {
        let mut state = State::for_test();
        let path = std::path::PathBuf::from(r"F:\AgentWorkbench");
        state.catalog.projects = vec![Project {
            path: path.clone(),
            pinned: true,
            working_dir: None,
        }];
        state.project = Some(0);
        state.sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        let s1 = state.add_session_for_test(0, path.clone(), Some(path.clone()));
        let s2 = state.add_session_for_test(0, path.clone(), Some(path));
        state.set_handover_agent_for_test(s1, Agent::Antigravity, Status::Done);
        state.set_handover_agent_for_test(s2, Agent::Codex, Status::Working);
        state.sessions[1].custom_name = Some("对齐侧边栏悬停操作与布局单测".into());
        state.sessions[1].handover_from = Some(s1);
        state.sessions[1].handover_generation = Some(2);
        state.set_codex_home_for_test(
            s2,
            Some(std::path::PathBuf::from(
                r"C:\Users\Administrator\.codex-account-very-long-workspace-profile",
            )),
        );
        state.select_project_session_for_test(0, s2);

        let mut rt = rune::Runtime::new(state, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
        let ([nx, _, nw, _], _) = rt
            .presented(&format!("agent-node-{s2}"))
            .expect("titled agent node");
        let ([ax, _, aw, _], _) = rt
            .presented(&format!("account-badge-{s2}"))
            .expect("account badge");
        let ([hx, _, hw, _], _) = rt
            .presented(&format!("handover-badge-{s2}"))
            .expect("handover badge");
        assert!(ax + aw <= nx + nw + 0.5, "account badge overflow");
        assert!(hx + hw <= nx + nw + 0.5, "handover badge overflow");
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Codex")),
            "expected agent label on secondary metadata line"
        );
        // Idle expanded project omits outer border beam; working selected project shows it.
        assert!(rt.presented("project-border-beam-0").is_some());
        rt.update(|s, _| {
            s.set_handover_agent_for_test(s2, Agent::Codex, Status::Ready);
        });
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("project-border-beam-0").is_none());
    }

    #[test]
    fn sidebar_search_focus_hides_shortcut_hint_and_pending_reveal_expands_collapsed_group() {
        let mut state = State::for_test();
        let p0 = std::path::PathBuf::from(r"F:\PinnedProj");
        let p1 = std::path::PathBuf::from(r"F:\OtherProj");
        state.catalog.projects = vec![
            Project {
                path: p0.clone(),
                pinned: true,
                working_dir: None,
            },
            Project {
                path: p1.clone(),
                pinned: false,
                working_dir: None,
            },
        ];
        state.project = Some(0);
        let s0 = state.add_session_for_test(0, p0.clone(), Some(p0));
        let s1 = state.add_session_for_test(1, p1.clone(), Some(p1));
        state.set_handover_agent_for_test(s1, Agent::Claude, Status::Blocked);
        state.select_project_session_for_test(0, s0);
        state.sidebar_other_collapsed = true;

        let mut rt = rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        rt.update(|_, tx| {
            tx.focus_when_shown(crate::terminal_view::terminal_key(s0), false);
        });
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Ctrl+Shift+K"))
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('k'),
            mods: rune::Mods {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.project_filter.focused);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Ctrl+Shift+K"))
        );
        // Active search auto-expands collapsed groups and disables group toggle no-ops.
        rt.key(rune::KeyEvent {
            key: rune::Key::Text("Other".into()),
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.find("sidebar-group-other").is_none());
        assert!(rt.presented("project-1").is_some());
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.project_filter.focused);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Ctrl+Shift+K"))
        );

        // Mouse-clicking the search box hides the shortcut chip immediately, and Esc in
        // History mode (no active terminal) blurs the input and restores the shortcut chip.
        rt.update(|s, _| s.section = Section::History);
        rt.frame(1.0 / 60.0);
        let ([sx, sy, sw, sh], _) = rt.presented("project-search").expect("project-search");
        rt.pointer_down(sx + sw * 0.5, sy + sh * 0.5);
        rt.pointer_up(sx + sw * 0.5, sy + sh * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.project_filter.focused);
        assert!(
            !rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Ctrl+K"))
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.project_filter.focused);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("Ctrl+K"))
        );

        // Selecting a session inside a collapsed group via search/switch expands that group.
        rt.update(|s, _| s.section = Section::Terminal);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.sidebar_other_collapsed);
        assert!(rt.find(&format!("select-agent-{s1}")).is_none());
        let ([px, py, pw, ph], _) = rt.presented("pending-session").expect("pending-session");
        rt.pointer_down(px + pw * 0.5, py + ph * 0.5);
        rt.pointer_up(px + pw * 0.5, py + ph * 0.5);
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        assert!(!rt.state.sidebar_other_collapsed);
        assert!(rt.presented(&format!("select-agent-{s1}")).is_some());

        // Collapse again and verify direct select_session also un-collapses the group.
        rt.update(|s, tx| {
            s.sidebar_other_collapsed = true;
            s.select_session(s1, tx);
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.sidebar_other_collapsed);
        assert!(rt.presented(&format!("select-agent-{s1}")).is_some());
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn render_sidebar_redesign_screenshots() {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};

        let gpu = Gpu::headless();
        let out_dir = std::path::PathBuf::from(".tmp/sidebar-rune-verify");
        std::fs::create_dir_all(&out_dir).unwrap();

        let build_state = || {
            let mut state = State::for_test();
            let (loaded, images) = std::sync::mpsc::channel();
            state.agent_icons = Some(crate::agent_icons::AgentIcons::load(std::sync::Arc::new(
                move || {
                    let _ = loaded.send(());
                },
            )));
            for _ in 0..=Agent::ALL.len() {
                images
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
            }
            let dirs = [
                (r"F:\8KW-Projects", true),
                (r"F:\wx-writer-project", true),
                (r"F:\ai-design-project", true),
                (r"F:\AgentWorkbench", true),
                (r"F:\workspace\architecture-android-v1.5.45", true),
                (r"F:\video-project", true),
                (
                    r"F:\workspace\architecture-android-clean_architecture",
                    true,
                ),
                (r"F:\workspace\android-app-starter", true),
                (r"F:\workspace\android-background-kit", true),
                (r"F:\hanzi-chaichai", false),
                (r"F:\workspace\architecture-android-dev-1.5.12", false),
                (r"F:\AgentProjects", false),
                (r"F:\ai_config_project", false),
            ];
            state.catalog.projects = dirs
                .iter()
                .map(|(p, pinned)| Project {
                    path: std::path::PathBuf::from(p),
                    pinned: *pinned,
                    working_dir: None,
                })
                .collect();
            let wx = state.catalog.projects[1].path.clone();
            let design = state.catalog.projects[2].path.clone();
            let awok = state.catalog.projects[3].path.clone();
            let s1 = state.add_session_for_test(1, wx.clone(), Some(wx.clone()));
            let s2 = state.add_session_for_test(1, wx.clone(), Some(wx));
            let s3 = state.add_session_for_test(2, design.clone(), Some(design));
            let s4 = state.add_session_for_test(3, awok.clone(), Some(awok.clone()));
            let s5 = state.add_session_for_test(3, awok.clone(), Some(awok));
            state.set_handover_agent_for_test(s1, Agent::Antigravity, Status::Ready);
            state.set_handover_agent_for_test(s2, Agent::Codex, Status::Done);
            state.set_handover_agent_for_test(s3, Agent::Claude, Status::Blocked);
            state.set_handover_agent_for_test(s4, Agent::Antigravity, Status::Done);
            state.set_handover_agent_for_test(s5, Agent::Codex, Status::Working);
            state.sessions[1].custom_name = Some("四驱车两篇公众号排版与封面定稿".into());
            state.set_codex_home_for_test(
                s2,
                Some(std::path::PathBuf::from(
                    r"C:\Users\Administrator\.codex-account-b",
                )),
            );
            state.sessions[2].custom_name = Some("同步暗色 Token 规范".into());
            state.sessions[3].custom_name = Some("侧边栏现状诊断与原型校准".into());
            state.sessions[4].custom_name = Some("对齐侧边栏悬停操作与布局单测".into());
            state.sessions[4].handover_from = Some(s4);
            state.sessions[4].handover_generation = Some(2);
            state.set_codex_home_for_test(
                s5,
                Some(std::path::PathBuf::from(r"C:\Users\Administrator\.codex")),
            );
            state.toggle_project(2);
            state.project = Some(1);
            state.section = Section::Terminal;
            state.select_project_session_for_test(1, s1);
            state
        };

        let render_shot = |name: &str, mut runtime: rune::Runtime<State>, size: (f32, f32)| {
            let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            let out = Offscreen::new(&gpu.device, size.0 as u32, size.1 as u32);
            for _ in 0..35 {
                runtime.frame(1.0 / 60.0);
            }
            renderer.upload_images(&gpu.device, &gpu.queue, &mut runtime.images);
            renderer.prepare(
                &gpu.device,
                &gpu.queue,
                &mut runtime.text.atlas,
                &runtime.instances,
                (out.width, out.height),
            );
            let mut enc = gpu.device.create_command_encoder(&Default::default());
            renderer.draw(&mut enc, &out.view, runtime.clear_color());
            out.copy(&mut enc);
            renderer.submit(&gpu.queue, enc);
            let rgba = out.read(&gpu.device);
            write_png(&out_dir.join(name), out.width, out.height, &rgba).unwrap();
        };

        // 1. Default 1240x780 (idle expanded project selected -> zero double-nested frame)
        let rt1 = rune::Runtime::new(
            build_state(),
            view,
            (1240.0, 780.0),
            rune::Env::new(true, 1.0),
        );
        render_shot("rune-sidebar-default-1240.png", rt1, (1240.0, 780.0));

        // 2. Hover over long project row + working project selected (beam visible)
        let mut st2 = build_state();
        st2.project = Some(3);
        let work_id = st2.sessions[4].id;
        st2.select_project_session_for_test(3, work_id);
        let mut rt2 = rune::Runtime::new(st2, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..10 {
            rt2.frame(1.0 / 60.0);
        }
        if let Some(([x, y, w, h], _)) = rt2.presented("project-6") {
            rt2.pointer_move(x + w * 0.5, y + h * 0.5);
        }
        render_shot("rune-sidebar-hover-working-1240.png", rt2, (1240.0, 780.0));

        // 3. Compact 900x560 at SIDEBAR_MIN_WIDTH (236px)
        let mut st3 = build_state();
        st3.sidebar_width = Some(SIDEBAR_MIN_WIDTH);
        let rt3 = rune::Runtime::new(st3, view, (900.0, 560.0), rune::Env::new(true, 1.0));
        render_shot("rune-sidebar-compact-900.png", rt3, (900.0, 560.0));
    }

    #[test]
    fn out_of_bounds_project_indices_render_without_panicking() {
        let mut state = State::for_test();
        let orphan_dir = std::path::PathBuf::from(r"F:\orphan-workspace");
        state.closing = Some(CloseTarget::Project(99));
        let main_id = state.add_session_for_test(99, orphan_dir.clone(), None);
        let wait_id = state.add_session_for_test(99, orphan_dir, None);
        state.sessions[0].process = Some(crate::conpty::TerminalSession::from_test_events(
            std::sync::mpsc::channel().1,
        ));
        state.sessions[0].agent = Some((Agent::Codex, Status::Working));
        state.sessions[1].process = Some(crate::conpty::TerminalSession::from_test_events(
            std::sync::mpsc::channel().1,
        ));
        state.sessions[1].agent = Some((Agent::Claude, Status::Blocked));
        state.select_project_session_for_test(99, main_id);
        state.work.open = true;

        let mut wide = rune::Runtime::new(state, view, (1240.0, 780.0), rune::Env::new(true, 1.0));
        for _ in 0..3 {
            wide.frame(1.0 / 60.0);
        }
        assert!(wide.presented(&format!("work-wait-{wait_id}")).is_some());

        wide.update(|s, _| {
            s.work.open = false;
            s.toggle_sidebar_collapsed();
        });
        for _ in 0..3 {
            wide.frame(1.0 / 60.0);
        }
        assert!(wide.presented(&format!("watch-card-{wait_id}")).is_some());

        wide.update(|s, _| {
            s.section = Section::History;
            s.conversation = Some(0);
            s.history = History::Ready(HistorySnapshot {
                conversations: vec![Conversation {
                    agent: "codex".into(),
                    session_id: "orphan".into(),
                    cwd: None,
                    body: None,
                    messages: vec![Message {
                        role: "assistant".into(),
                        text: "ok".into(),
                        seq: 1,
                    }],
                }],
                limited: false,
            });
        });
        wide.frame(1.0 / 60.0);

        let mut narrow_state = State::for_test();
        let narrow_dir = std::path::PathBuf::from(r"F:\orphan-narrow");
        let narrow_main = narrow_state.add_session_for_test(99, narrow_dir.clone(), None);
        let narrow_wait = narrow_state.add_session_for_test(99, narrow_dir, None);
        narrow_state.sessions[0].process = Some(crate::conpty::TerminalSession::from_test_events(
            std::sync::mpsc::channel().1,
        ));
        narrow_state.sessions[0].agent = Some((Agent::Codex, Status::Working));
        narrow_state.sessions[1].process = Some(crate::conpty::TerminalSession::from_test_events(
            std::sync::mpsc::channel().1,
        ));
        narrow_state.sessions[1].agent = Some((Agent::Claude, Status::Blocked));
        narrow_state.select_project_session_for_test(99, narrow_main);

        let mut narrow = rune::Runtime::new(
            narrow_state,
            view,
            (900.0, 560.0),
            rune::Env::new(true, 1.0),
        );
        for _ in 0..3 {
            narrow.frame(1.0 / 60.0);
        }
        assert!(
            narrow
                .presented(&format!("pending-strip-{narrow_wait}"))
                .is_some()
        );
    }
}
