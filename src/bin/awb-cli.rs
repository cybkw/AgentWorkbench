fn main() {
    let code = awb::project_context::cli::run_from_env();
    if code != 0 {
        std::process::exit(code);
    }
}
