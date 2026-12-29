use super::*;
use crate::app::remote::{Address, Link, Network, Phase, TailStatus};

pub(super) fn caption(state: &State) -> &'static str {
    match state.remote.phase {
        Phase::Online => "手机在线",
        Phase::Verify(_) => "核对手机",
        Phase::Offline => "手机离线",
        _ => "手机连接",
    }
}

fn back(state: &mut State, tx: &mut Tx) {
    state.remote.close_panel();
    tx.focus_when_shown("settings-mobile", false);
    tx.instant();
}

fn note(content: &str) -> El {
    label(content, 12.5, 420., SECONDARY).w_full().wrap()
}

fn permission_row(
    key: &'static str,
    title: &'static str,
    hint: &'static str,
    enabled: bool,
    checked: bool,
    accent: u32,
    toggle: fn(&mut State),
) -> El {
    let switch = el()
        .key(key)
        .role("switch")
        .label(title)
        .description(hint)
        .checked(checked)
        .disabled(!enabled)
        .focusable(enabled)
        .size(48., 36.)
        .center()
        .child(
            el().size(38., 22.)
                .radius(11.)
                .fill(color(if checked { accent } else { LINE_STRONG }))
                .child(
                    el().absolute(if checked { 18. } else { 2. }, 2.)
                        .size(18., 18.)
                        .radius(9.)
                        .fill(color(if checked {
                            INK
                        } else if enabled {
                            SECONDARY
                        } else {
                            MUTED
                        })),
                ),
        );
    let switch = if enabled {
        switch.cursor(Cursor::Pointer).on_press_tx(move |s, tx| {
            toggle(s);
            tx.instant();
        })
    } else {
        switch
    };
    row()
        .w_full()
        .center_y()
        .gap(12.)
        .child(
            col()
                .w(0.)
                .grow(1.)
                .gap(5.)
                .child(label(
                    title,
                    13.5,
                    560.,
                    if enabled { FOREGROUND } else { MUTED },
                ))
                .child(
                    label(hint, 12., 430., if checked { accent } else { SECONDARY })
                        .w_full()
                        .wrap(),
                ),
        )
        .child(switch)
}

fn permissions(state: &State) -> El {
    let create = state.remote.can_create();
    col()
        .w_full()
        .gap(10.)
        .child(
            col()
                .w_full()
                .padding(12.)
                .gap(10.)
                .radius(9.)
                .fill(color(RAISED))
                .border(1., color(LINE_STRONG))
                .child(permission_row(
                    "mobile-create",
                    "允许手机新建会话",
                    "默认沿用 Agent 自身配置，可能已有较高权限。",
                    true,
                    create,
                    ACCENT_BRIGHT,
                    |s| s.remote.set_can_create(!s.remote.can_create()),
                ))
                .child(el().w_full().h(1.).fill(color(LINE_STRONG)))
                .child(permission_row(
                    "mobile-full",
                    "完全权限",
                    "开启后，新会话可能跳过审批或沙盒，直接执行命令、修改文件。",
                    create,
                    state.remote.full_access(),
                    CONFIRM,
                    |s| s.remote.set_full_access(!s.remote.full_access()),
                )),
        )
        .child(note("授权仅在本次配对中有效。更改开关不影响已启动的会话。"))
}

fn tailnet_status(status: Option<TailStatus>) -> El {
    let (title, hint) = match status {
        None => ("正在检测 Tailscale…", "正在核对电脑连接状态与本机地址。"),
        Some(TailStatus::Missing) => (
            "电脑未安装 Tailscale",
            "请安装 Windows 版 Tailscale。手机也需要安装，两端登录同一网络后点击重新检测。",
        ),
        Some(TailStatus::NeedsLogin) => (
            "电脑尚未登录",
            "从系统托盘打开 Tailscale，点击 Log in 登录，然后回到这里重新检测。",
        ),
        Some(TailStatus::NeedsApproval) => (
            "等待设备批准",
            "请让网络管理员批准此电脑加入 Tailscale，然后重新检测。",
        ),
        Some(TailStatus::Stopped) => (
            "Tailscale 已断开",
            "从系统托盘打开 Tailscale，启用连接后重新检测。",
        ),
        Some(TailStatus::Starting) => ("Tailscale 正在启动", "请等待网络就绪后重新检测。"),
        Some(TailStatus::Offline) => (
            "Tailscale 网络尚未就绪",
            "请确认已连接并分配本机 Tailscale IPv4 地址。使用其他 VPN 时，请检查是否存在路由冲突。",
        ),
        Some(TailStatus::Unavailable) => (
            "无法读取 Tailscale 状态",
            "请确认电脑上的 Tailscale 客户端和服务正在运行，然后重新检测。",
        ),
        Some(TailStatus::Ready(_)) => (
            "已连接 Tailscale",
            "手机也需连接同一个 Tailscale 网络。使用移动数据也可配对。",
        ),
    };
    col()
        .w_full()
        .gap(6.)
        .child(label(
            title,
            14.,
            600.,
            if matches!(status, Some(TailStatus::Ready(_))) {
                ACCENT_BRIGHT
            } else {
                FOREGROUND
            },
        ))
        .child(note(hint))
}

fn address_label(address: &Address) -> El {
    let kind = match address.link {
        Link::Tailscale => "跨网",
        Link::RoutedLan | Link::Lan => "局域网",
        Link::Other => "其他网络",
    };
    col()
        .w(0.)
        .grow(1.)
        .gap(3.)
        .child(label(address.ip.to_string(), 16., 550., FOREGROUND))
        .child(label(format!("{kind} · {}", address.name), 12., 430., MUTED).w_full())
}

fn qr_image(qr: &qrcodegen::QrCode) -> El {
    // Integer modules with a four-module quiet zone. Merge horizontal runs.
    let scale = (260 / (qr.size() + 8)) as f32;
    let size = (qr.size() + 8) as f32 * scale;
    let mut shape = Shape::new();
    for y in 0..qr.size() {
        let mut x = 0;
        while x < qr.size() {
            if !qr.get_module(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < qr.size() && qr.get_module(x, y) {
                x += 1;
            }
            let l = (start + 4) as f32 * scale;
            let r = (x + 4) as f32 * scale;
            let t = (y + 4) as f32 * scale;
            shape = shape.fill(
                [[l, t], [r, t], [r, t + scale], [l, t + scale]],
                color(0x000000),
            );
        }
    }
    canvas(shape)
        .size(size, size)
        .fill(color(0xffffff))
        .a11y_hidden()
}

pub(super) fn panel(state: &State) -> El {
    let remote = &state.remote;
    let mut actions = row()
        .w_full()
        .center_y()
        .gap(8.)
        .child(button("mobile-back", "返回设置", false, back).autofocus())
        .child(el().grow(1.));
    let address = remote.addresses.get(remote.selected);
    let mut content = col()
        .child(
            row()
                .w_full()
                .center_y()
                .child(label("AWok Mobile", 18., 650., FOREGROUND).grow(1.))
                .child(label(
                    match remote.phase {
                        Phase::Off => "未开启",
                        Phase::Scan(_) => "等待扫码",
                        Phase::Verify(_) => "等待核对",
                        Phase::Online => "已连接",
                        Phase::Offline => "等待重连",
                        Phase::Expired => "配对已失效",
                    },
                    12.,
                    550.,
                    ACCENT_BRIGHT,
                )),
        )
        .child(el().w_full().h(1.).fill(color(LINE)));
    match &remote.phase {
        Phase::Off => {
            let tailnet = remote.mode == Network::Tailscale;
            content = content.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(button(
                        "mobile-tailnet",
                        "Tailscale 跨网",
                        tailnet,
                        |s, tx| {
                            s.remote.choose(Network::Tailscale);
                            tx.instant();
                        },
                    ))
                    .child(button("mobile-lan", "局域网", !tailnet, |s, tx| {
                        s.remote.choose(Network::Lan);
                        tx.instant();
                    })),
            );
            if tailnet {
                content = content.child(tailnet_status(remote.tail_status));
                if remote.tail_status == Some(TailStatus::Missing) {
                    actions = actions.child(button(
                        "mobile-install",
                        "官方安装说明",
                        true,
                        |s, tx| {
                            if tx
                                .open_url("https://tailscale.com/docs/install/windows")
                                .is_err()
                            {
                                s.remote.error =
                                    Some("无法打开浏览器，请访问 tailscale.com/download".into());
                            }
                        },
                    ));
                }
            } else {
                content = content.child(note("同一路由器下选择电脑的以太网或 Wi-Fi。"));
            }
            if let Some(address) = address {
                let count = remote.addresses.len();
                let mut line = row()
                    .w_full()
                    .center_y()
                    .gap(10.)
                    .child(address_label(address));
                if count > 1 {
                    line = line
                        .child(label(
                            format!("{} / {count}", remote.selected + 1),
                            12.,
                            400.,
                            MUTED,
                        ))
                        .child(button("mobile-next", "切换地址", false, |s, tx| {
                            let r = &mut s.remote;
                            if !r.addresses.is_empty() {
                                r.selected = (r.selected + 1) % r.addresses.len();
                            }
                            tx.instant();
                        }));
                }
                content = content.child(line);
                if address.link == Link::Other {
                    content = content.child(
                        label(
                            "当前地址可能属于虚拟网卡，手机可能无法访问。",
                            12.,
                            500.,
                            DANGER,
                        )
                        .w_full()
                        .wrap(),
                    );
                }
                if !tailnet || matches!(remote.tail_status, Some(TailStatus::Ready(_))) {
                    actions =
                        actions.child(button("mobile-start", "开启并配对", true, |s, tx| {
                            s.start_remote();
                            tx.instant();
                        }));
                }
            } else if !tailnet {
                content = content.child(note("未找到可用的私网 IPv4 地址，请先连接网络。"));
            }
            content = content.child(note("配对后，手机可查看全部活跃 Agent 终端并操作任务，包括已获完全授权的会话。请只配对自己的设备。"));
            actions = actions.child(button(
                "mobile-refresh",
                if tailnet {
                    "重新检测"
                } else {
                    "刷新地址"
                },
                false,
                |s, tx| {
                    s.remote.open_panel();
                    tx.instant();
                },
            ));
        }
        Phase::Scan(_) => {
            content = content.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(18.)
                    .children(remote.qr.as_ref().map(qr_image))
                    .child(
                        col()
                            .w(0.)
                            .grow(1.)
                            .gap(12.)
                            .child(label("用手机扫码", 15., 600., FOREGROUND))
                            .children(address.map(|a| row().w_full().child(address_label(a))))
                            .child(note(if remote.mode == Network::Tailscale {
                                "手机先连接同一 Tailscale 网络，再用 AWok Mobile 扫码并核对六位数字。"
                            } else { "扫码后核对六位数字。无法连接时，关闭并撤销后切换网卡重试。" }))
                            .child(note("二维码 5 分钟内有效。请勿转发或分享配对信息。"))
                            .child(button("mobile-copy", "复制配对串", false, |s, tx| {
                                if let Phase::Scan(uri) = &s.remote.phase {
                                    tx.copy(uri);
                                }
                            })),
                    ),
            );
        }
        Phase::Verify(digits) => {
            let expected = digits.clone();
            let reject = digits.clone();
            content = content
                .child(note(
                    "确认手机显示相同数字后再允许连接。未发起配对或数字不符时，请拒绝。",
                ))
                .child(
                    row().w_full().center().py(14.).child(
                        text(digits.clone())
                            .font(TextStyle::new(32., 650.).mono())
                            .color(color(ACCENT_BRIGHT)),
                    ),
                );
            actions = actions
                .child(button("mobile-deny", "拒绝", false, move |s, _| {
                    s.remote.confirm(&reject, false)
                }))
                .child(button(
                    "mobile-allow",
                    "数字一致，允许连接",
                    true,
                    move |s, _| s.remote.confirm(&expected, true),
                ));
        }
        Phase::Online | Phase::Offline => {
            content = content
                .child(note(
                    "仅当前配对的手机可以连接。最小化到托盘后仍可操作，请保持电脑在线并避免休眠。",
                ))
                .child(note(
                    "断网后手机可自动重连。关闭远程连接或完全退出工作台后，需要重新配对。",
                ));
        }
        Phase::Expired => content = content.child(note("请关闭连接，再重新开启以生成新的二维码。")),
    }
    if matches!(
        remote.phase,
        Phase::Verify(_) | Phase::Online | Phase::Offline
    ) {
        content = content.child(permissions(state));
    }
    if !matches!(remote.phase, Phase::Off) {
        actions = actions.child(button("mobile-stop", "关闭并撤销", false, |s, tx| {
            s.remote.stop();
            tx.instant();
        }));
    }
    if let Some(message) = &remote.error {
        content = content.child(label(message, 12., 500., DANGER).w_full().wrap());
    }
    dialog_overlay(
        "mobile",
        "手机连接",
        540.,
        back,
        content
            .child(el().w_full().h(1.).fill(color(LINE)))
            .child(actions),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_permissions_are_opt_in_and_full_access_requires_creation() {
        for phase in [
            Phase::Verify("123456".into()),
            Phase::Online,
            Phase::Offline,
        ] {
            let mut state = State::for_test();
            state.settings_open = true;
            state.remote.panel = true;
            state.remote.phase = phase;
            let mut rt = rune::Runtime::new(state, view, (900., 560.), rune::Env::new(true, 1.));
            rt.frame(1. / 60.);
            assert!(!rt.state.remote.can_create() && !rt.state.remote.full_access());
            for (key, create, full) in [
                ("mobile-full", false, false),
                ("mobile-create", true, false),
                ("mobile-full", true, true),
                ("mobile-full", true, false),
                ("mobile-full", true, true),
                ("mobile-create", false, false),
                ("mobile-create", true, false),
            ] {
                let ([x, y, w, h], _) = rt.presented(key).unwrap();
                rt.pointer_down(x + w / 2., y + h / 2.);
                rt.pointer_up(x + w / 2., y + h / 2.);
                rt.frame(1. / 60.);
                assert_eq!(rt.state.remote.can_create(), create);
                assert_eq!(rt.state.remote.full_access(), full);
                let ([x, y, w, h], _) = rt.presented("mobile-dialog").unwrap();
                assert!(x >= 0. && y >= 0. && x + w <= 900. && y + h <= 560.);
            }
        }
    }

    #[test]
    fn creation_permissions_stay_hidden_until_the_phone_requests_pairing() {
        for phase in [Phase::Off, Phase::Scan("sample".into()), Phase::Expired] {
            let mut state = State::for_test();
            state.settings_open = true;
            state.remote.panel = true;
            state.remote.phase = phase;
            let mut rt = rune::Runtime::new(state, view, (900., 560.), rune::Env::new(true, 1.));
            rt.frame(1. / 60.);
            assert!(rt.find("mobile-dialog").is_some());
            assert!(rt.find("mobile-create").is_none());
            assert!(rt.find("mobile-full").is_none());
        }
    }

    #[test]
    fn settings_opens_mobile_without_starting_a_listener() {
        let mut state = State::for_test();
        state.settings_open = true;
        let mut rt = rune::Runtime::new(state, view, (900., 560.), rune::Env::new(true, 1.));
        rt.frame(1. / 60.);
        for (key, next) in [
            ("settings-mobile", "mobile-dialog"),
            ("mobile-back", "settings-dialog"),
        ] {
            let ([x, y, w, h], _) = rt.presented(key).unwrap();
            rt.pointer_down(x + w / 2., y + h / 2.);
            rt.pointer_up(x + w / 2., y + h / 2.);
            rt.frame(1. / 60.);
            let ([x, y, w, h], _) = rt.presented(next).unwrap();
            assert!(x >= 0. && y >= 0. && x + w <= 900. && y + h <= 560.);
            assert!(matches!(rt.state.remote.phase, Phase::Off));
        }
    }

    #[test]
    #[ignore = "requires an offscreen GPU"]
    fn render_mobile_pairing() {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
        let gpu = Gpu::headless();
        let out_dir = std::path::PathBuf::from(format!(".tmp/mobile-ui-{}", std::process::id()));
        std::fs::create_dir_all(&out_dir).unwrap();
        for (name, phase) in [
            ("settings", Phase::Off),
            ("address", Phase::Off),
            ("tailscale-missing", Phase::Off),
            ("tailscale-login", Phase::Off),
            ("tailscale-ready", Phase::Off),
            (
                "tailscale-scan",
                Phase::Scan("awok-mobile-layout-sample.".repeat(8)),
            ),
            ("scan", Phase::Scan("awok-mobile-layout-sample.".repeat(8))),
            ("verify", Phase::Verify("123456".into())),
            ("verify-full", Phase::Verify("123456".into())),
            ("online", Phase::Online),
            ("offline", Phase::Offline),
        ] {
            let mut state = State::for_test();
            state.settings_open = true;
            state.remote.mode = Network::Lan;
            state.remote.panel = name != "settings";
            state.remote.addresses = vec![
                Address {
                    ip: [192, 168, 1, 6].into(),
                    name: "以太网".into(),
                    link: Link::RoutedLan,
                },
                Address {
                    ip: [172, 18, 0, 1].into(),
                    name: "xray_tun".into(),
                    link: Link::Other,
                },
            ];
            if name.starts_with("tailscale-") {
                let ip = [100, 83, 42, 1].into();
                state.remote.mode = Network::Tailscale;
                state.remote.addresses.clear();
                state.remote.tail_status = Some(match name {
                    "tailscale-missing" => TailStatus::Missing,
                    "tailscale-login" => TailStatus::NeedsLogin,
                    _ => {
                        state.remote.addresses.push(Address {
                            ip,
                            name: "Tailscale".into(),
                            link: Link::Tailscale,
                        });
                        TailStatus::Ready(ip)
                    }
                });
            }
            if let Phase::Scan(sample) = &phase {
                state.remote.qr = Some(
                    qrcodegen::QrCode::encode_text(sample, qrcodegen::QrCodeEcc::Medium).unwrap(),
                );
            }
            state.remote.phase = phase;
            if matches!(name, "verify-full" | "online" | "offline") {
                state.remote.set_can_create(true);
                state.remote.set_full_access(name != "online");
            }
            let mut runtime =
                rune::Runtime::new(state, view, (900., 560.), rune::Env::new(true, 1.));
            let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            let out = Offscreen::new(&gpu.device, 900, 560);
            for _ in 0..10 {
                runtime.frame(1. / 60.);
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
                &out_dir.join(format!("{name}.png")),
                out.width,
                out.height,
                &rgba,
            )
            .unwrap();
        }
    }
}
