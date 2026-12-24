use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=VELA_BUILD_VERSION");
    println!("cargo:rerun-if-env-changed=VELA_BUILD_CHANNEL");
    let version = match env::var("VELA_BUILD_VERSION") {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        Ok(_) => panic!("VELA_BUILD_VERSION must not be empty"),
        Err(env::VarError::NotPresent) => env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION"),
        Err(err) => panic!("invalid VELA_BUILD_VERSION: {err}"),
    };
    let channel = match env::var("VELA_BUILD_CHANNEL") {
        Ok(value) => match value.trim() {
            "stable" => "stable".to_owned(),
            "preview" => "preview".to_owned(),
            other => panic!("VELA_BUILD_CHANNEL must be 'stable' or 'preview', got {other:?}"),
        },
        Err(env::VarError::NotPresent) => "stable".to_owned(),
        Err(err) => panic!("invalid VELA_BUILD_CHANNEL: {err}"),
    };
    let is_preview = if channel == "preview" { "1" } else { "0" };
    println!("cargo:rustc-check-cfg=cfg(vela_preview)");
    if is_preview == "1" {
        println!("cargo:rustc-cfg=vela_preview");
    }
    println!("cargo:rustc-env=VELA_BUILD_VERSION={version}");
    println!("cargo:rustc-env=VELA_BUILD_CHANNEL={channel}");
    println!("cargo:rustc-env=VELA_BUILD_IS_PREVIEW={is_preview}");
}
