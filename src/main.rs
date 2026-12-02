#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_icons;
mod agent_status;
mod antigravity_history;
mod app;
mod codex_preflight;
mod conpty;
mod handover;
mod launch;
#[cfg(windows)]
mod platform;
mod projects;
mod terminal_view;
mod ui;

fn main() {
    // Match the icon resource in app.rc for the window and taskbar.
    rune::set_app_icon_resource(1);

    let spec = rune::AppSpec {
        min_size: Some((900.0, 560.0)),
        setup: Some(app::State::setup),
        poll: Some(app::State::poll),
        ..rune::AppSpec::new(
            "Agent Workbench",
            (1240.0, 780.0),
            app::State::open,
            ui::view,
        )
    };
    let app = rune::App::new(spec).on_ime(app::State::ime);
    #[cfg(windows)]
    let app = app.on_window(platform::minimize_on_close);
    app.run();
}
