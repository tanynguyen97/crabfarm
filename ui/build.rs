fn main() {
    println!("cargo:rerun-if-changed=icons/tray.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("icons/tray.ico")
            .compile_for("crabfarm-ui")
            .expect("compile Windows executable crab icon");
    }
}
