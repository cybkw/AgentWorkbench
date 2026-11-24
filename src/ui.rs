use rune::{
    Color, Cursor, Cx, El, LoopSpec, Phase, PopupItem, PopupMenu, ScrollSpec, Shape, TextStyle, Tx,
    canvas, col, el, row, text, text_input,
};

use crate::agent_status::{Agent, Status};
use crate::app::{CloseTarget, History, Section, Session, State};
use crate::projects::{Conversation, Project};
use crate::terminal_view::terminal_view;

const INK: u32 = 0x111722;
const SIDEBAR: u32 = 0x171f2c;
const SURFACE: u32 = 0x1e2938;
const RAISED: u32 = 0x263448;
const LINE: u32 = 0x303e50;
const FOREGROUND: u32 = 0xeaf0f9;
const MUTED: u32 = 0xa1b1c6;
const ACCENT: u32 = 0x8ce7d8;
const SELECTED: u32 = 0x203e45;
const DANGER: u32 = 0xffada5;
const COMPLETE: u32 = 0x4cdb88;
const CONFIRM: u32 = 0xff6973;
const HISTORY_PAGE: usize = 30;
const MESSAGE_PAGE: usize = 20;
const SIDEBAR_MIN_WIDTH: f32 = 244.0;
const SIDEBAR_MAX_WIDTH: f32 = 600.0;
const WORKSPACE_MIN_WIDTH: f32 = 440.0;
const DIVIDER_WIDTH: f32 = 8.0;

fn color(hex: u32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((hex >> shift) & 0xff) as f32 / 255.0);
    Color {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.0,
    }
}

fn label(content: impl Into<String>, size: f32, weight: f32, tone: u32) -> El {
    text(content)
        .font(TextStyle::new(size, weight))
        .color(color(tone))
}

fn button(
    key: impl Into<String>,
    title: &str,
    active: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(32.0)
        .px(11.0)
        .center()
        .radius(6.0)
        .fill(color(if active { SELECTED } else { SURFACE }))
        .border(1.0, color(if active { ACCENT } else { LINE }))
        .child(label(
            title,
            12.5,
            560.0,
            if active { ACCENT } else { FOREGROUND },
        ))
        .on_press_tx(action)
}

fn status_dot(active: bool) -> El {
    el().size(6.0, 6.0)
        .radius(3.0)
        .fill(color(if active { ACCENT } else { MUTED }))
}

fn divider() -> El {
    el().w_full().h(1.0).fill(color(LINE))
}

pub fn view(state: &State, _: &mut Cx<State>) -> El {
    let maximum = (state.window_width - WORKSPACE_MIN_WIDTH - DIVIDER_WIDTH)
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    let width = state.sidebar_width.clamp(SIDEBAR_MIN_WIDTH, maximum);
    row()
        .key("workbench")
        .w_full()
        .h_full()
        .fill(color(INK))
        .on_layout(|state: &mut State, [_, _, width, _]| state.window_width = width)
        .child(sidebar(state, width))
        .child(sidebar_divider(width, maximum))
        .child(workspace(state))
}

fn sidebar_divider(width: f32, maximum: f32) -> El {
    el().key("sidebar-divider")
        .role("separator")
        .label("调整项目列表宽度")
        .w(DIVIDER_WIDTH)
        .h_full()
        .center()
        .cursor(Cursor::ResizeColumn)
        .hover(color(RAISED))
        .drag_threshold(0.0)
        .on_drag(move |state: &mut State, drag, tx| match drag.phase {
            Phase::Down => drag.data = state.sidebar_width,
            Phase::Move => {
                state.sidebar_width =
                    (drag.data.min(maximum) + drag.dx).clamp(SIDEBAR_MIN_WIDTH, maximum);
                tx.instant();
            }
            Phase::Up if drag.cancelled() => {
                state.sidebar_width = drag.data;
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
            state.sidebar_width = (width + steps as f32 * 16.0).clamp(SIDEBAR_MIN_WIDTH, maximum);
            tx.instant();
        })
        .child(el().w(1.0).h_full().fill(color(LINE)).a11y_hidden())
}

fn sidebar(state: &State, width: f32) -> El {
    let filter = state.project_filter.text.to_lowercase();
    let mut running = vec![0_usize; state.catalog.projects.len()];
    let mut agents = vec![Vec::new(); state.catalog.projects.len()];
    for session in state
        .sessions
        .iter()
        .filter(|session| session.process.is_some())
    {
        running[session.project] += 1;
        if let Some((agent, status)) = session.agent {
            agents[session.project].push((session.id, agent, status));
        }
    }
    let projects = state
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
        })
        .map(|(index, project)| project_branch(state, index, project, &agents[index]))
        .collect::<Vec<_>>();
    let active_count = running.iter().sum::<usize>();
    let launching = state.launching();
    let terminal_status = if launching == 0 {
        format!("{active_count} 个终端运行中")
    } else {
        format!("{active_count} 个终端运行中 · {launching} 个正在启动",)
    };
    let list = if projects.is_empty() && !filter.is_empty() {
        col().child(label("没有匹配的项目", 12.5, 450.0, MUTED))
    } else {
        col().gap(6.0).children(projects)
    };
    col()
        .key("sidebar")
        .w(width)
        .min_w(width)
        .h_full()
        .padding(17.0)
        .gap(16.0)
        .fill(color(SIDEBAR))
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(33.0, 33.0)
                        .radius(8.0)
                        .fill(color(SELECTED))
                        .center()
                        .child(label(">_", 15.0, 740.0, ACCENT)),
                )
                .child(label("Agent Workbench", 17.0, 660.0, FOREGROUND)),
        )
        .child(divider())
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(label("项目", 15.0, 660.0, FOREGROUND))
                .child(
                    row()
                        .gap(5.0)
                        .child(
                            button("new-project", "新建项目", false, |state, _| {
                                state.new_project()
                            })
                            .disabled(state.catalog_busy),
                        )
                        .child(
                            button("add-project", "添加项目", false, State::choose_folder)
                                .disabled(state.catalog_busy),
                        ),
                ),
        )
        .child(
            text_input(&state.project_filter, TextStyle::new(13.0, 480.0))
                .key("project-search")
                .label("搜索项目")
                .w_full()
                .h(35.0)
                .px(10.0)
                .py(7.0)
                .radius(6.0)
                .color(color(FOREGROUND))
                .fill(color(INK))
                .border(1.0, color(LINE))
                .placeholder("搜索项目", color(MUTED))
                .on_edit(|state: &mut State| &mut state.project_filter),
        )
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
        .child(divider())
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(status_dot(active_count > 0))
                .child(label(terminal_status, 11.5, 500.0, MUTED)),
        )
}

fn project_branch(
    state: &State,
    index: usize,
    project: &Project,
    agents: &[(u64, Agent, Status)],
) -> El {
    let selected = state.project == Some(index);
    let expanded = state.project_expanded(index);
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
                    row()
                        .min_w(0.0)
                        .gap(7.0)
                        .center_y()
                        .child(
                            label(project.name(), 14.0, 630.0, FOREGROUND)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .children(project.pinned.then(|| label("置顶", 10.0, 560.0, ACCENT))),
                )
                .child(label(project.path.display().to_string(), 11.5, 450.0, MUTED).truncate()),
        )
        .on_press_tx(move |state: &mut State, tx| state.select_project(index, tx));
    let disclosure = if agents.is_empty() {
        el().w(22.0)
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
            .size(22.0, 28.0)
            .center()
            .child(label(if expanded { "▾" } else { "▸" }, 15.0, 600.0, MUTED))
            .on_press(move |state: &mut State| state.toggle_project(index))
    };
    let mut branch = col()
        .key(format!("project-branch-{index}"))
        .w_full()
        .gap(3.0)
        .child(
            row()
                .w_full()
                .h(73.0)
                .px(7.0)
                .gap(3.0)
                .center_y()
                .radius(7.0)
                .fill(color(if selected { SELECTED } else { SURFACE }))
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
                .child(heading)
                .child(
                    button(
                        format!("new-terminal-{index}"),
                        "＋ 终端",
                        false,
                        move |state, tx| {
                            state.open_project_terminal(index, tx);
                        },
                    )
                    .label(format!("在 {} 新建终端", project.name())),
                ),
        );
    if expanded && !agents.is_empty() {
        let active = state
            .selected_session()
            .filter(|_| state.section == Section::Terminal)
            .map(|session| session.id);
        branch = branch.child(
            col()
                .key(format!("project-agents-{index}"))
                .ml(18.0)
                .pl(9.0)
                .gap(2.0)
                .border_sides([0.0, 0.0, 0.0, 1.0], color(LINE))
                .children(agents.iter().map(|&(id, agent, status)| {
                    agent_node(state, id, agent, status, active == Some(id))
                })),
        );
    }
    branch
}

fn agent_node(state: &State, id: u64, agent: Agent, status: Status, selected: bool) -> El {
    let detail = match status {
        Status::Ready => "就绪",
        Status::Working => "执行中",
        Status::Done => "已完成",
        Status::Blocked => "待人工确认",
    };
    row()
        .key(format!("agent-node-{id}"))
        .role("button")
        .label(format!("{} {detail}", agent.label()))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(50.0)
        .px(7.0)
        .gap(7.0)
        .center_y()
        .radius(5.0)
        .fill(color(if selected { SELECTED } else { SIDEBAR }))
        .children(state.agent_icons.as_ref().map(|icons| icons.view(agent)))
        .child(label(agent.label(), 13.0, 540.0, FOREGROUND).truncate())
        .children(agent_indicator(status))
        .on_secondary_press(move |_: &mut State, press, tx| {
            let menu = PopupMenu::new().item(PopupItem::new("close-agent", "关闭"));
            tx.popup_menu(menu, press, move |state: &mut State, picked, tx| {
                if picked == Some("close-agent") {
                    state.ask_close(id, tx);
                }
            });
        })
        .on_press_tx(move |state: &mut State, tx| state.select_session(id, tx))
}

fn agent_indicator(status: Status) -> Option<El> {
    let dot = |tone| {
        el().size(7.0, 7.0)
            .radius(3.5)
            .fill(color(tone))
            .a11y_hidden()
    };
    match status {
        Status::Ready => None,
        Status::Done => Some(dot(COMPLETE).key("task-done")),
        Status::Blocked => Some(dot(CONFIRM).key("task-blocked")),
        Status::Working => Some(
            el().key("task-working")
                .size(13.0, 13.0)
                .radius(6.5)
                .border(1.4, color(LINE))
                .a11y_hidden()
                .child(
                    canvas(Shape::new().stroke(
                        [
                            [6.5, 1.3],
                            [8.5, 1.7],
                            [10.2, 2.8],
                            [11.3, 4.5],
                            [11.7, 6.5],
                        ],
                        1.6,
                        color(ACCENT),
                    ))
                    .key("spinner-arc")
                    .absolute(0.0, 0.0)
                    .size(13.0, 13.0)
                    .looping(LoopSpec::rotation(0.85)),
                ),
        ),
    }
}

fn workspace(state: &State) -> El {
    let mut body = col()
        .key("workspace")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .padding(20.0)
        .gap(12.0);
    if let Some(target) = state.closing {
        body = body.child(close_confirmation(state, target));
    }
    if let Some(project) = state.project {
        let current = &state.catalog.projects[project];
        body = body
            .child(
                col()
                    .gap(5.0)
                    .w_full()
                    .child(label(current.name(), 23.0, 660.0, FOREGROUND).truncate())
                    .child(
                        label(current.path.display().to_string(), 12.0, 450.0, MUTED).truncate(),
                    ),
            )
            .child(
                row()
                    .gap(7.0)
                    .child(button(
                        "terminal-page",
                        "终端",
                        state.section == Section::Terminal,
                        |s, tx| s.set_section(Section::Terminal, tx),
                    ))
                    .child(button(
                        "history-page",
                        "对话记录",
                        state.section == Section::History,
                        |s, tx| s.set_section(Section::History, tx),
                    )),
            )
            .child(divider())
            .child(match state.section {
                Section::Terminal => terminals(state, project),
                Section::History => history(state),
            });
    } else {
        body = body.child(empty_panel(
            "打开项目终端",
            "新建项目会在当前目录打开终端。添加项目可选择其他文件夹。",
        ));
    }
    if let Some(notice) = &state.notice {
        body = body.child(
            label(notice, 12.0, 520.0, DANGER)
                .w_full()
                .wrap_anywhere()
                .selectable(true),
        );
    }
    body
}

fn close_confirmation(state: &State, target: CloseTarget) -> El {
    let (prompt, action) = match target {
        CloseTarget::Terminal(id) => (format!("关闭终端 {id} 并结束其中的进程？"), "关闭终端"),
        CloseTarget::Project(index) => (
            format!(
                "关闭「{}」并结束该项目的所有终端？",
                state.catalog.projects[index].name()
            ),
            "关闭项目",
        ),
    };
    row()
        .w_full()
        .center_y()
        .gap(9.0)
        .child(
            label(prompt, 12.5, 550.0, DANGER)
                .min_w(0.0)
                .shrink()
                .wrap(),
        )
        .child(
            button("end-confirm", action, false, State::confirm_close)
                .disabled(state.catalog_busy && matches!(target, CloseTarget::Project(_))),
        )
        .child(button("end-cancel", "取消", false, |state, _| {
            state.closing = None
        }))
}

fn empty_panel(title: &str, subtitle: &str) -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(9.0)
        .padding(20.0)
        .radius(9.0)
        .fill(color(SIDEBAR))
        .border(1.0, color(LINE))
        .child(label(title, 17.0, 620.0, FOREGROUND))
        .child(label(subtitle, 12.5, 450.0, MUTED).wrap())
}

fn terminals(state: &State, project: usize) -> El {
    let mut body = col()
        .key("terminals")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .gap(10.0);
    let Some(selected) = state.selected_session() else {
        return body.child(empty_panel(
            "启动终端",
            "点击项目右侧的「＋ 终端」，在 PowerShell 里启动 Agent。",
        ));
    };
    let tabs = state
        .sessions
        .iter()
        .filter(|session| session.project == project)
        .map(|session| {
            let id = session.id;
            let active = id == selected.id;
            let title = match session.agent {
                Some((agent, _)) => format!("{} · {id}", agent.label()),
                None => format!("终端 {id}"),
            };
            button(
                format!("terminal-tab-{id}"),
                &title,
                active,
                move |s, tx| s.select_session(id, tx),
            )
        });
    body = body.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                row()
                    .key("terminal-tabs")
                    .grow(1.0)
                    .min_w(0.0)
                    .scroll_x()
                    .child(row().gap(6.0).children(tabs)),
            )
            .child(terminal_actions(selected)),
    );
    let id = selected.id;
    body.child(terminal_view(
        &selected.display,
        id,
        move |state: &mut State, bytes| state.input(id, bytes),
        move |state: &mut State, cols, rows| state.resize(id, cols, rows),
        move |state: &mut State, lines| state.scroll(id, lines),
    ))
    .child(
        row()
            .center_y()
            .gap(8.0)
            .child(status_dot(selected.process.is_some()))
            .child(label(
                if selected.process.is_some() {
                    "运行中 · Windows ConPTY"
                } else {
                    "进程已退出"
                },
                11.5,
                500.0,
                MUTED,
            )),
    )
}

fn terminal_actions(session: &Session) -> El {
    let id = session.id;
    row()
        .gap(6.0)
        .child(button("copy-terminal", "复制屏幕", false, |s, tx| {
            if let Some(session) = s.selected_session() {
                tx.copy(session.display.text());
            }
        }))
        .child(button("close-terminal", "关闭", false, move |s, tx| {
            s.ask_close(id, tx)
        }))
}

fn history(state: &State) -> El {
    let count = match &state.history {
        History::Ready(conversations) => format!("{} 个对话", conversations.len()),
        _ => "对话记录".to_owned(),
    };
    col()
        .key("history")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .child(label(count, 14.0, 620.0, FOREGROUND))
                .child(button("refresh-history", "刷新", false, |s, _| {
                    s.refresh_history()
                })),
        )
        .child(match &state.history {
            History::Empty => empty_panel(
                "该项目暂无已记录的对话",
                "支持读取 Agents Go 项目中的 Codex 和 Claude Code 记录。",
            ),
            History::Loading => empty_panel("正在读取对话", ""),
            History::Error(error) => empty_panel("无法读取项目对话记录", error),
            History::Ready(conversations) => history_body(state, conversations),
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

fn history_body(state: &State, conversations: &[Conversation]) -> El {
    let offset = state.history_page * HISTORY_PAGE;
    let rows = conversations
        .iter()
        .enumerate()
        .skip(offset)
        .take(HISTORY_PAGE)
        .map(|(index, conversation)| {
            let selected = state.conversation == Some(index);
            col()
                .key(format!("conversation-{index}"))
                .role("button")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w_full()
                .padding(10.0)
                .gap(5.0)
                .radius(6.0)
                .fill(color(if selected { SELECTED } else { SURFACE }))
                .child(label(conversation.title(), 13.0, 560.0, FOREGROUND).truncate())
                .child(label(
                    format!(
                        "{} · {} 条消息",
                        agent_name(&conversation.agent),
                        conversation.messages.len()
                    ),
                    11.5,
                    500.0,
                    MUTED,
                ))
                .on_press(move |s: &mut State| {
                    s.conversation = Some(index);
                    s.message_page = 0;
                })
        });
    let list = col()
        .w(250.0)
        .min_w(250.0)
        .h_full()
        .min_h(0.0)
        .gap(7.0)
        .child(
            col()
                .key("conversation-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(col().gap(6.0).children(rows)),
        )
        .child(pager(
            "conversations",
            state.history_page,
            conversations.len().div_ceil(HISTORY_PAGE),
            |s, page| {
                s.history_page = page;
                s.conversation = Some(page * HISTORY_PAGE);
                s.message_page = 0;
            },
        ));
    row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .child(list)
        .child(
            match state
                .conversation
                .and_then(|index| conversations.get(index))
            {
                Some(conversation) => conversation_detail(state.message_page, conversation),
                None => empty_panel("选择对话", "从列表中选择一个会话查看消息。"),
            },
        )
}

fn conversation_detail(page: usize, conversation: &Conversation) -> El {
    let messages = conversation
        .messages
        .iter()
        .skip(page * MESSAGE_PAGE)
        .take(MESSAGE_PAGE)
        .map(|message| {
            let role = match message.role.as_str() {
                "user" => "你",
                "assistant" => agent_name(&conversation.agent),
                role => role,
            };
            col()
                .key(format!("message-{}", message.seq))
                .w_full()
                .padding(12.0)
                .gap(7.0)
                .radius(7.0)
                .fill(color(RAISED))
                .child(label(
                    format!("{role}  ·  #{}", message.seq),
                    12.0,
                    640.0,
                    ACCENT,
                ))
                .child(
                    label(message.text.clone(), 13.5, 460.0, FOREGROUND)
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
        .padding(13.0)
        .gap(9.0)
        .radius(8.0)
        .fill(color(SIDEBAR))
        .border(1.0, color(LINE))
        .child(label(conversation.title(), 15.0, 640.0, FOREGROUND).truncate())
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
                .child(col().gap(8.0).children(messages)),
        )
        .child(pager(
            "message-pages",
            page,
            conversation.messages.len().div_ceil(MESSAGE_PAGE),
            |s, page| s.message_page = page,
        ))
}

fn agent_name(agent: &str) -> &str {
    match agent {
        "codex" => "Codex",
        "claude" => "Claude Code",
        "agy" => "Antigravity",
        agent => agent,
    }
}
