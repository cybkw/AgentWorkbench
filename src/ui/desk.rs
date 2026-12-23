use super::*;
use crate::app::desk::{Page, Seat};
use inbox::scroll;

pub(super) fn entry(state: &State) -> El {
    row()
        .key("status-tasks")
        .h(22.)
        .px(6.)
        .center_y()
        .radius(5.)
        .hover(color(HOVER))
        .role("button")
        .label("打开任务队列")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .child(label(
            format!("队列 {}", state.desk.count()),
            11.5,
            500.,
            SECONDARY,
        ))
        .on_press(|s: &mut State| s.show_desk(Page::Tasks))
}
pub(super) fn panel(state: &State) -> El {
    let body = match state.desk.page {
        Page::Tasks => tasks(state),
        Page::Restore => restore(state),
        Page::Risks => risks(state),
        Page::Changes => col()
            .grow(1.)
            .min_h(0.)
            .gap(10.)
            .w_full()
            .child(
                row()
                    .gap(8.)
                    .center_y()
                    .child(label("工作区变更", 15., 600., FOREGROUND))
                    .child(button(
                        "changes-refresh",
                        if state.work.preview.file.is_some() {
                            "返回列表"
                        } else {
                            "刷新"
                        },
                        false,
                        |s, _| s.show_desk(Page::Changes),
                    )),
            )
            .child(inbox::changes(state)),
        Page::Inbox => unreachable!(),
    };
    col()
        .w_full()
        .min_h(0.)
        .grow(1.)
        .gap(8.)
        .child(body)
        .children(
            state
                .desk
                .message
                .as_ref()
                .map(|m| label(m, 12., 480., CONFIRM).w_full().truncate().help(m)),
        )
}
fn heading(title: &str, desc: &str) -> El {
    col()
        .w_full()
        .gap(5.)
        .child(label(title, 15., 600., FOREGROUND))
        .child(label(desc, 12., 420., MUTED).wrap().w_full())
}
fn seat_label(seat: &Seat) -> String {
    let mut name = seat.agent.map_or("PowerShell", Agent::label).to_owned();
    if let Some(home) = &seat.home {
        name.push_str(&format!(
            " · {}",
            SessionAccount::from_codex_home(home).label
        ));
    }
    format!("#{}  {name}", seat.id)
}
fn restore(state: &State) -> El {
    let mut list = scroll("previous-terminals");
    for seat in &state.desk.saved {
        let id = seat.id;
        let n = state.desk.queues.get(&id).map_or(0, |q| q.tasks.len());
        let tag = if seat.interrupted {
            "上次中断"
        } else {
            "已停止"
        };
        let action = if seat.can_resume() {
            "续接对话"
        } else if seat.agent.is_some() {
            "新开会话"
        } else {
            "重开终端"
        };
        list = list.child(
            row()
                .w_full()
                .padding(12.)
                .gap(12.)
                .center_y()
                .fill(color(RAISED))
                .radius(8.)
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(6.)
                        .child(
                            row()
                                .gap(9.)
                                .center_y()
                                .w_full()
                                .child(label(seat_label(seat), 12., 550., ACCENT_BRIGHT))
                                .children(
                                    seat.selected
                                        .then(|| label("上次选中", 11., 460., ACCOUNT_TONE)),
                                )
                                .child(label(
                                    tag,
                                    11.,
                                    460.,
                                    if seat.interrupted { CONFIRM } else { MUTED },
                                ))
                                .children(
                                    (n > 0)
                                        .then(|| label(format!("排队 {n} 项"), 11., 460., WORKING)),
                                ),
                        )
                        .child(
                            label(&seat.title, 13., 540., FOREGROUND)
                                .w_full()
                                .truncate()
                                .help(&seat.title),
                        )
                        .child(path_label(seat.cwd.display().to_string()).w_full()),
                )
                .children((n == 0).then(|| {
                    button(format!("ignore-{id}"), "忽略", false, move |s, _| {
                        s.desk.saved.retain(|r| r.id != id)
                    })
                }))
                .child(button(
                    format!("reopen-{id}"),
                    action,
                    true,
                    move |s, tx| s.reopen(id, tx),
                )),
        );
    }
    if state.desk.saved.is_empty() {
        list = list.child(label("暂无待恢复的终端", 13., 460., SECONDARY).pt(28.));
    }
    col()
        .grow(1.)
        .min_h(0.)
        .w_full()
        .gap(14.)
        .child(heading(
            "恢复工作现场",
            "已恢复布局和待办。选择要启动的终端，队列保持暂停。新开会话不会带入原对话。",
        ))
        .child(list)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .child(label(
                    format!(
                        "{} 个已停止的终端   ·   {} 项待处理",
                        state.desk.saved.len(),
                        state.attention_count()
                    ),
                    12.,
                    450.,
                    MUTED,
                ))
                .child(el().grow(1.))
                .child(button("desk-later", "稍后恢复", false, State::close_work)),
        )
}
fn session_card(state: &State, seat: &Seat, live: bool) -> El {
    let id = seat.id;
    let chosen = state.desk.target == Some(id);
    let n = state.desk.queues.get(&id).map_or(0, |q| q.tasks.len());
    let mode = if !live {
        "离线"
    } else if state.desk.automatic(id) {
        "自动推进"
    } else if state.desk.running(id) {
        "提交中"
    } else {
        "手动"
    };
    col()
        .key(format!("queue-session-{id}"))
        .w_full()
        .padding(10.)
        .gap(6.)
        .radius(8.)
        .fill(if chosen {
            color_alpha(ACCENT, 0.09)
        } else {
            color(RAISED)
        })
        .border(
            1.,
            if chosen {
                color_alpha(ACCENT, 0.45)
            } else {
                color(LINE)
            },
        )
        .hover(color(HOVER))
        .cursor(Cursor::Pointer)
        .role("button")
        .focusable(true)
        .label(&seat.title)
        .child(
            row()
                .w_full()
                .gap(5.)
                .center_y()
                .child(
                    label(
                        seat_label(seat),
                        12.,
                        500.,
                        if chosen { ACCENT_BRIGHT } else { SECONDARY },
                    )
                    .grow(1.)
                    .min_w(0.)
                    .truncate(),
                )
                .child(label(format!("{mode} · {n}"), 11., 460., MUTED)),
        )
        .child(
            label(&seat.title, 13., 520., FOREGROUND)
                .w_full()
                .truncate(),
        )
        .child(path_label(seat.cwd.display().to_string()).w_full())
        .on_press(move |s: &mut State| s.desk.select(id))
}
fn tasks(state: &State) -> El {
    let d = &state.desk;
    let mut left = scroll("queue-sessions");
    for seat in state
        .sessions
        .iter()
        .filter(|s| s.process.is_some() && s.agent.is_some())
        .filter_map(|s| state.seat(s.id))
    {
        left = left.child(session_card(state, &seat, true));
    }
    for q in d.queues.values().filter(|q| {
        !state
            .sessions
            .iter()
            .any(|s| s.id == q.seat.id && s.process.is_some() && s.agent.is_some())
    }) {
        left = left.child(session_card(state, &q.seat, false));
    }
    let Some(id) = d.target else {
        return col().grow(1.).center().w_full().child(label(
            "先启动一个 Agent 会话，再添加任务",
            14.,
            500.,
            SECONDARY,
        ));
    };
    let mut right = col().h_full().min_w(0.).grow(1.).gap(10.);
    let live = state
        .sessions
        .iter()
        .find(|s| s.id == id && s.process.is_some() && s.agent.is_some());
    let status = live.map_or("离线", |s| session_status_label(session_status(s)));
    right = right.child(
        row()
            .w_full()
            .center_y()
            .gap(10.)
            .child(label(format!("任务队列  ·  #{id}"), 15., 600., FOREGROUND))
            .child(label(status, 12., 500., WORKING))
            .child(el().grow(1.))
            .children(live.map(|_| {
                button("task-terminal", "查看终端", false, move |s, tx| {
                    s.close_work(tx);
                    s.select_session(id, tx)
                })
            })),
    );
    let q = d.queues.get(&id);
    if let Some(q) = q
        && !q.uncertain
        && let Some(reason) = &q.problem
    {
        right = right.child(
            row()
                .w_full()
                .center_y()
                .gap(6.)
                .child(
                    label(reason, 12., 500., CONFIRM)
                        .grow(1.)
                        .min_w(0.)
                        .truncate()
                        .help(reason),
                )
                .child(button("queue-ack", "知道了", false, move |s, _| {
                    if let Some(q) = s.desk.queues.get_mut(&id) {
                        q.problem = None;
                    }
                    s.desk.message = None;
                })),
        );
    }
    let mut list = scroll(format!("queued-tasks-{id}"));
    let running = d.running(id);
    let uncertain = q.is_some_and(|q| q.uncertain);
    if let Some(q) = q {
        for (index, task) in q.tasks.iter().enumerate() {
            let can_edit = !running && !uncertain && d.editing.is_none();
            let mut item = row()
                .w_full()
                .h(46.)
                .px(9.)
                .center_y()
                .radius(7.)
                .gap(7.)
                .fill(color(RAISED));
            if can_edit {
                item = item.child(
                    label("⠿", 16., 500., MUTED)
                        .key(format!("drag-{id}-{index}"))
                        .w(18.)
                        .help("拖动调整顺序")
                        .on_drag(move |s: &mut State, drag, _| {
                            if drag.phase == Phase::Up && !drag.cancelled() {
                                let offset = (drag.dy / 53.).round() as isize;
                                s.desk
                                    .change(id, index, Some(index.saturating_add_signed(offset)));
                            }
                        }),
                );
            }
            item = item
                .child(label(format!("{:02}", index + 1), 12., 540., ACCENT_BRIGHT))
                .child(
                    label(task, 13., 480., FOREGROUND)
                        .grow(1.)
                        .min_w(0.)
                        .truncate()
                        .help(task),
                )
                .child(button(format!("copy-task-{index}"), "复制", false, {
                    let task = task.clone();
                    move |_, tx| tx.copy(&task)
                }));
            if can_edit {
                item = item
                    .child(button(
                        format!("edit-task-{index}"),
                        "编辑",
                        false,
                        move |s, tx| {
                            s.desk.edit(id, index);
                            tx.focus_when_shown("task-input", false)
                        },
                    ))
                    .child(button(
                        format!("cancel-task-{index}"),
                        "取消",
                        false,
                        move |s, _| s.desk.change(id, index, None),
                    ));
            }
            list = list.child(item);
        }
    } else {
        list = list.child(
            label(
                "还没有排队的任务。可以在 Agent 执行期间提前安排下一步。",
                12.,
                430.,
                MUTED,
            )
            .wrap()
            .pt(12.),
        )
    }
    right = right.child(list);
    if uncertain && !running {
        right = right
            .child(label(
                "提交状态不明。请核对终端后再处理首项。",
                12.,
                500.,
                CONFIRM,
            ))
            .child(
                row()
                    .gap(6.)
                    .child(button(
                        "task-done",
                        "已提交，移出队列",
                        false,
                        move |s, _| s.desk.resolve(id, true),
                    ))
                    .child(button(
                        "task-retry",
                        "未提交，保留任务",
                        false,
                        move |s, _| s.desk.resolve(id, false),
                    )),
            );
    } else {
        let editor = row()
            .w_full()
            .center_y()
            .gap(7.)
            .child(
                row()
                    .grow(1.)
                    .min_w(0.)
                    .h(34.)
                    .center_y()
                    .px(10.)
                    .radius(7.)
                    .fill(color(CANVAS))
                    .border(1., color(LINE_STRONG))
                    .child(
                        text_input(&d.draft, TextStyle::new(13., 430.))
                            .key("task-input")
                            .label("队列任务")
                            .placeholder("输入单行任务…", color(SUBTLE))
                            .color(color(FOREGROUND))
                            .grow(1.)
                            .min_w(0.)
                            .on_edit(|s: &mut State| &mut s.desk.draft),
                    ),
            )
            .children(
                (d.editing.is_some() || !d.draft.text.is_empty())
                    .then(|| button("task-clear", "取消", false, |s, _| s.desk.cancel_edit())),
            )
            .child(button(
                "task-add",
                if d.editing.is_some() {
                    "保存"
                } else {
                    "加入队列"
                },
                true,
                |s, _| s.add_task(),
            ));
        right = right.child(editor);
        if running {
            right = right.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(label(
                        if d.automatic(id) {
                            "本次会话自动推进中"
                        } else {
                            "正在核对提交状态"
                        },
                        12.,
                        480.,
                        CONFIRM,
                    ))
                    .child(button("task-pause", "暂停", false, move |s, _| {
                        s.desk.stop_manually(id)
                    })),
            );
        } else if q.is_some() && live.is_some() {
            right = right
                .child(
                    label(
                        "会话空闲时可直接发送下一项。自动推进仅在执行中开启，匹配回复后直接发送。",
                        11.5,
                        430.,
                        MUTED,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(
                    row()
                        .gap(7.)
                        .child(button("task-send", "发送下一项", true, move |s, _| {
                            s.start_tasks(id, false)
                        }))
                        .child(button(
                            "task-auto",
                            "本次自动推进",
                            false,
                            move |s, _| s.start_tasks(id, true),
                        )),
                );
        } else if live.is_none() {
            right = right.child(
                label(
                    "此会话已停止，可复制任务或从恢复现场重新打开。",
                    12.,
                    460.,
                    CONFIRM,
                )
                .wrap(),
            );
        }
    }
    row()
        .w_full()
        .min_h(0.)
        .grow(1.)
        .gap(14.)
        .child(col().h_full().w(240.).child(left))
        .child(el().w(1.).h_full().fill(color(LINE)))
        .child(right)
}
fn risks(state: &State) -> El {
    let mut list = scroll("risk-list");
    for (i, r) in state.desk.risks.files.iter().enumerate() {
        let file = r.file.clone();
        let mut actions = row().w_full().center_y().gap(6.);
        for &id in r.ids.iter().take(4) {
            actions = actions.child(button(
                format!("risk-{i}-{id}"),
                &format!("#{id}"),
                false,
                move |s, tx| {
                    s.close_work(tx);
                    s.select_session(id, tx)
                },
            ));
        }
        list = list.child(
            col()
                .w_full()
                .gap(7.)
                .padding(9.)
                .fill(color(RAISED))
                .radius(8.)
                .child(label(
                    if r.shared {
                        "多个会话提及同一变更文件"
                    } else {
                        "并行期间变更 · 来源未确认"
                    },
                    11.5,
                    520.,
                    CONFIRM,
                ))
                .child(
                    label(&file.path, 13., 520., FOREGROUND)
                        .w_full()
                        .truncate()
                        .help(file.root.join(&file.path).display().to_string()),
                )
                .child(actions)
                .child(button(
                    format!("risk-diff-{i}"),
                    if file.status == "??" {
                        "预览新增文件"
                    } else {
                        "查看差异"
                    },
                    true,
                    move |s, _| s.view_change(file.clone(), true),
                )),
        );
    }
    for ids in crate::work::overlap(&state.sessions) {
        let ids = ids
            .iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join("、");
        list = list.child(label(format!("同目录执行  {ids}"), 12., 450., CONFIRM).wrap());
    }
    let right = if state.work.preview.file.is_some() {
        inbox::changes(state)
    } else {
        col().grow(1.).center().gap(8.).child(label(
            if state.desk.risks.files.is_empty() {
                "暂无文件级预警"
            } else {
                "选择文件查看当前差异"
            },
            14.,
            500.,
            SECONDARY,
        ))
    };
    col()
        .w_full()
        .min_h(0.)
        .grow(1.)
        .gap(12.)
        .child(heading(
            "并行文件预警",
            "根据 Git 变更与终端输出提示潜在冲突。会话编号可定位相关终端，不能证明文件由谁修改。",
        ))
        .child(
            row()
                .w_full()
                .min_h(0.)
                .grow(1.)
                .gap(12.)
                .child(col().w(268.).h_full().child(list))
                .child(el().w(1.).h_full().fill(color(LINE)))
                .child(col().h_full().grow(1.).min_w(0.).child(right)),
        )
}
