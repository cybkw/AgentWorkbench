fn main() {
    let code = awok_core::project_context::cli::run_from_env();
    if code != 0 {
        std::process::exit(code);
    }
}
