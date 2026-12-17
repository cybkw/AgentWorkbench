fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/Agent_Terminal_Transparent.ico");
    let version_numbers = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    let version_text = env!("CARGO_PKG_VERSION");
    embed_resource::compile(
        "app.rc",
        [
            format!("AWOK_VERSION_NUMBERS={version_numbers}"),
            format!("AWOK_VERSION_TEXT=\"{version_text}\""),
        ],
    )
    .manifest_required()
    .expect("compile the AWok application resources");
}
