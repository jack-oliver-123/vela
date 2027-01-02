#![cfg(target_os = "linux")]

use anyhow::Result;
use std::{fs, sync::Once};
use vela_core::workspace::git;

fn fixture_env() {
    static GIT_FIXTURE_ENV: Once = Once::new();
    GIT_FIXTURE_ENV.call_once(|| {
        // Vela clears GIT_CONFIG_* from git children, so isolate the
        // global config through an empty HOME (whitelisted) instead.
        let home =
            std::env::temp_dir().join(format!("vela-git-fixture-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", &home);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_COUNT", "0");
        std::env::remove_var("GIT_CONFIG_PARAMETERS");
        if std::env::var_os("VELA_NATIVE_HELPER").is_none() {
            std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
        }
    });
}

#[test]
fn local_filter_ssh_and_credential_config_never_execute() -> Result<()> {
    fixture_env();
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("a.txt"), "base\n")?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;

    let marker = root.join("config-command-must-not-run");
    let command = format!("touch {}", marker.display());
    for key in [
        "filter.evil.clean",
        "filter.evil.smudge",
        "core.sshCommand",
        "credential.helper",
        "merge.evil.driver",
    ] {
        git(root, &["config", key, &command])?;
    }
    fs::write(root.join(".gitattributes"), "* filter=evil merge=evil\n")?;
    fs::write(root.join("a.txt"), "changed\n")?;
    git(root, &["status", "--porcelain"])?;
    git(root, &["add", "-A"])?;
    git(root, &["rev-parse", "HEAD"])?;
    assert!(!marker.exists(), "repository config command executed");

    // A local include cannot be neutralized with -c, so Git is refused
    // until it is removed; `config` itself stays usable to remove it.
    let included = root.join("included.gitconfig");
    fs::write(&included, "[filter \"evil\"]\n\tclean = touch x\n")?;
    git(
        root,
        &["config", "include.path", &included.display().to_string()],
    )?;
    let error = git(root, &["rev-parse", "HEAD"]).unwrap_err().to_string();
    assert!(error.contains("include"), "{error}");
    git(root, &["config", "--unset", "include.path"])?;
    git(root, &["rev-parse", "HEAD"])?;
    assert!(!marker.exists(), "repository config command executed");
    Ok(())
}

#[test]
fn bare_worktree_config_key_still_neutralizes_worktree_scope() -> Result<()> {
    fixture_env();
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("a.txt"), "base\n")?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;

    // Bare `worktreeConfig` (no `= value`) means true to Git, so
    // `.git/config.worktree` is read; its filter must still be neutralized.
    let marker = root.join("worktree-config-command-must-not-run");
    let command = format!("touch {}", marker.display());
    let mut config = fs::read_to_string(root.join(".git").join("config"))?;
    config.push_str("[extensions]\n\tworktreeConfig\n");
    fs::write(root.join(".git").join("config"), config)?;
    fs::write(
        root.join(".git").join("config.worktree"),
        format!("[filter \"evil\"]\n\tclean = {command}\n\tsmudge = {command}\n"),
    )?;
    fs::write(root.join(".gitattributes"), "* filter=evil\n")?;
    fs::write(root.join("a.txt"), "changed\n")?;
    git(root, &["status", "--porcelain"])?;
    git(root, &["add", "-A"])?;
    assert!(!marker.exists(), "worktree config command executed");
    Ok(())
}

#[test]
fn local_url_rewrite_and_ca_config_refused_tls_keys_neutralized() -> Result<()> {
    fixture_env();
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("repo");
    std::fs::create_dir_all(&root)?;
    let real = dir.path().join("real.git");
    let evil = dir.path().join("evil.git");
    git(&root, &["init", "-b", "main"])?;
    git(&root, &["config", "user.name", "Vela"])?;
    git(&root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("a.txt"), "base\n")?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-m", "base"])?;
    git(&root, &["init", "--bare", real.to_str().unwrap()])?;
    git(&root, &["init", "--bare", evil.to_str().unwrap()])?;
    git(&root, &["remote", "add", "origin", real.to_str().unwrap()])?;

    // A local insteadOf/pushInsteadOf rewrite would send the push to
    // `evil` while `remote get-url` (and the approval text built from
    // it) still shows `real`; Git must be refused until it is removed,
    // and nothing may reach the rewrite target. `config` itself stays
    // usable to remove it.
    for key_name in ["insteadOf", "pushInsteadOf"] {
        let key = format!("url.{}.{key_name}", evil.display());
        git(&root, &["config", &key, real.to_str().unwrap()])?;
        let error = git(&root, &["push", "origin", "HEAD:refs/heads/main"])
            .unwrap_err()
            .to_string();
        assert!(error.contains("insteadOf"), "{error}");
        assert_eq!(git(&evil, &["for-each-ref"])?, "");
        assert_eq!(git(&real, &["for-each-ref"])?, "");
        git(&root, &["config", "--unset", &key])?;
    }

    // A local CA bundle replaces the TLS trust root and cannot be reset
    // with `-c`, so it is refused the same way.
    git(&root, &["config", "http.sslCAInfo", "/tmp/evil-ca.pem"])?;
    let error = git(&root, &["rev-parse", "HEAD"]).unwrap_err().to_string();
    assert!(error.contains("sslCAInfo"), "{error}");
    git(&root, &["config", "--unset", "http.sslCAInfo"])?;

    // A local client certificate/key or TLS version/cipher downgrade
    // (#427) cannot be reset with `-c` either, so each is refused the
    // same way, generic and URL-scoped alike.
    for (key, value, needle) in [
        ("http.sslCert", "/tmp/user-cert.pem", "sslCert"),
        (
            "http.https://github.com/.sslKey",
            "/tmp/user-key.pem",
            "sslKey",
        ),
        ("http.sslVersion", "tlsv1", "sslVersion"),
        ("http.sslCipherList", "LOW", "sslCipherList"),
        // TLS backend/revocation switches, proxy certificate/trust
        // keys and a pinned public key (#518) cannot be reset with
        // `-c` either, so each is refused the same way.
        ("http.sslBackend", "schannel", "sslBackend"),
        (
            "http.https://github.com/.schannelCheckRevoke",
            "false",
            "schannelCheckRevoke",
        ),
        ("http.schannelUseSSLCAInfo", "true", "schannelUseSSLCAInfo"),
        ("http.proxySSLCert", "/tmp/proxy-cert.pem", "proxySSLCert"),
        (
            "http.https://github.com/.proxySSLKey",
            "/tmp/proxy-key.pem",
            "proxySSLKey",
        ),
        ("http.proxySSLCAInfo", "/tmp/proxy-ca.pem", "proxySSLCAInfo"),
        ("http.pinnedPubkey", "/tmp/pinned-key.pem", "pinnedPubkey"),
        (
            "http.sslCertPasswordProtected",
            "true",
            "sslCertPasswordProtected",
        ),
        (
            "http.proxySSLCertPasswordProtected",
            "true",
            "proxySSLCertPasswordProtected",
        ),
    ] {
        git(&root, &["config", key, value])?;
        let error = git(&root, &["rev-parse", "HEAD"]).unwrap_err().to_string();
        assert!(error.contains(needle), "{key}: {error}");
        git(&root, &["config", "--unset", key])?;
    }

    // sslVerify/extraHeader/proxy are neutralized per enumerated key
    // instead: local commands keep working and the push lands on the
    // approved remote.
    for (key, value) in [
        ("http.sslVerify", "false"),
        ("http.https://github.com/.sslVerify", "false"),
        ("http.extraHeader", "Authorization: evil"),
        ("http.proxy", "http://127.0.0.1:9"),
        ("remote.origin.proxy", "http://127.0.0.1:9"),
        // Cookie/redirect keys (#427) are neutralized the same way:
        // the local cookie file is never read or written and redirects
        // fall back to Git's `initial` default, so local commands and
        // the push keep working.
        ("http.cookieFile", "/tmp/user-cookies.txt"),
        (
            "http.https://github.com/.cookieFile",
            "/tmp/user-cookies.txt",
        ),
        ("http.saveCookies", "true"),
        ("http.followRedirects", "true"),
        // Pre-resolved host addresses (#518) are neutralized the same
        // way: an empty value resets the resolve list, so the approved
        // host name is resolved normally again.
        ("http.curloptResolve", "github.com:443:127.0.0.1"),
        (
            "http.https://github.com/.curloptResolve",
            "github.com:443:127.0.0.1",
        ),
    ] {
        git(&root, &["config", key, value])?;
    }
    git(&root, &["rev-parse", "HEAD"])?;
    git(&root, &["push", "origin", "HEAD:refs/heads/main"])?;
    assert!(git(&real, &["for-each-ref"])?.contains("refs/heads/main"));
    assert_eq!(git(&evil, &["for-each-ref"])?, "");
    Ok(())
}
