fn main() {
    let code = agent_workbench::project_context::cli::run_from_env();
    if code != 0 {
        std::process::exit(code);
    }
}
