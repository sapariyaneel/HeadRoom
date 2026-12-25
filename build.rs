fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    // Icon id 1 is loaded at runtime for the window and tray icon.
    res.set_icon_with_id("assets/headroom.ico", "1");
    // Shown in file properties; code signing checks the product name.
    res.set("ProductName", "Headroom");
    res.set("FileDescription", "Headroom");
    res.compile().expect("failed to embed Windows resources");

    // Manifest (requireAdministrator) only on the app binary, so `cargo test` runs unelevated.
    let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
}
