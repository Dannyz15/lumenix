fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    if let Err(e) = slint_build::compile_with_config("ui/app.slint", config) {
        panic!("failed to compile ui/app.slint: {e}");
    }

    embed_exe_icon();
}

/// Give `lumenix.exe` the app icon from the branding folder.
#[cfg(windows)]
fn embed_exe_icon() {
    println!("cargo:rerun-if-changed=branding/generated/lumenix.ico");

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("branding/generated/lumenix.ico");
    if let Err(error) = resource.compile() {
        panic!("failed to embed branding/generated/lumenix.ico: {error}");
    }
}

/// Other systems have no Windows resources to embed.
#[cfg(not(windows))]
fn embed_exe_icon() {}
