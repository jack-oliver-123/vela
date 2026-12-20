#![cfg(target_os = "linux")]

use std::{fs, process::Command};

#[test]
fn normal_install_replaces_old_core_only_after_the_replacement_is_ready() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let packaged = tempfile::tempdir()?;
    let dest = home.path().join(".local/bin/vela-wsl");
    fs::create_dir_all(dest.parent().unwrap())?;
    fs::write(&dest, "installed previous version")?;
    let run = || {
        Command::new("/bin/sh")
            .args(["-c", include_str!("../src/bridge/install-wsl-core.sh")])
            .current_dir(packaged.path())
            .env("HOME", home.path())
            .output()
    };
    assert!(!run()?.status.success());
    assert_eq!(fs::read_to_string(&dest)?, "installed previous version");
    fs::write(packaged.path().join("vela-wsl"), "packaged next version")?;
    let result = run()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read_to_string(&dest)?, "packaged next version");
    assert_eq!(fs::read_dir(dest.parent().unwrap())?.count(), 1);
    Ok(())
}
