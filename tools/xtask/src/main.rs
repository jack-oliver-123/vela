use anyhow::{bail, Context, Result};
use regex::{Captures, Regex, RegexBuilder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{self, Command};
use std::sync::LazyLock;

static HTML_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static MARKDOWN_LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").unwrap());
static INLINE_CODE_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`([^`]*)`").unwrap());
static INVALID_SLUG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\p{M}\s_-]").unwrap());
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^#{1,6}\s+(.+?)\s*#*\s*$").unwrap());
static HTML_ANCHOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)<a\s+[^>]*(?:id|name)=["']([^"']+)["']"#).unwrap());
static INLINE_CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`+[^`]*`+").unwrap());
static MARKDOWN_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"!?\[[^\]]*\]\(\s*(<[^>]+>|(?:[^()\s]|\([^()]*\))+)(?:\s+(?:"[^"]*"|'[^']*'))?\s*\)"#,
    )
    .unwrap()
});
static LINK_DEFINITION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^\s*\[[^\]]+\]:\s*(<[^>]+>|\S+)"#).unwrap());
static EXTERNAL_SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9+.-]*:").unwrap());

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    match command.as_str() {
        "version" => println!("{}", workspace_version()?),
        "check-docs-links" => check_docs_links()?,
        "check-release-workflow" => check_release_workflow()?,
        "check-versions" => check_versions()?,
        "smoke-native-preview" => {
            let folder = args
                .next()
                .context("usage: xtask smoke-native-preview <folder>")?;
            smoke_native_preview(Path::new(&folder))?;
        }
        "build-portable" => build_portable(args.collect())?,
        "help" | "-h" | "--help" => print_help(),
        other => bail!("unknown xtask command: {other}"),
    }
    Ok(())
}

fn print_help() {
    println!("cargo run --locked -p xtask -- <command>");
    println!("  version");
    println!("  check-docs-links");
    println!("  check-release-workflow");
    println!("  check-versions");
    println!("  smoke-native-preview <folder>");
    println!("  build-portable [--label <label>] [--win-only]");
}

fn workspace_root() -> Result<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .context("resolve workspace root")?;
    #[cfg(windows)]
    if let Some(stripped) = path.to_string_lossy().strip_prefix(r"\\?\") {
        return Ok(PathBuf::from(stripped));
    }
    Ok(path)
}

fn workspace_version() -> Result<String> {
    let text = fs::read_to_string(workspace_root()?.join("Cargo.toml"))?;
    parse_workspace_version(&text)
}

fn parse_workspace_version(text: &str) -> Result<String> {
    let mut in_workspace_package = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_workspace_package = trimmed == "[workspace.package]";
            continue;
        }
        if !in_workspace_package {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("version") else {
            continue;
        };
        // Reject lookalike keys such as `versioned = "..."`.
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let quoted = (value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
            || (value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2);
        if !quoted {
            bail!("Cargo.toml [workspace.package] version is not a quoted string: {value}");
        }
        let version = &value[1..value.len() - 1];
        if version.is_empty() {
            bail!("Cargo.toml [workspace.package] version is empty");
        }
        return Ok(version.to_owned());
    }
    bail!("Cargo.toml has no [workspace.package] version")
}

fn json_version(text: &str, label: &str) -> Result<String> {
    let value: Value =
        serde_json::from_str(text).with_context(|| format!("parse {label} as JSON"))?;
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .with_context(|| format!("{label} has no string \"version\" field"))?;
    if version.is_empty() {
        bail!("{label} \"version\" field is empty");
    }
    Ok(version.to_owned())
}

/// The version is written in three places (Cargo workspace, Tauri config,
/// web package.json) but the release preflight only ever read Cargo.toml,
/// so a missed bump shipped a package whose parts disagreed on its own
/// version. Fail loudly listing all three values instead.
fn check_versions_text(cargo_toml: &str, tauri_conf: &str, web_package: &str) -> Result<String> {
    let cargo = parse_workspace_version(cargo_toml)?;
    let tauri = json_version(tauri_conf, "apps/desktop/tauri.conf.json")?;
    let web = json_version(web_package, "apps/web/package.json")?;
    if cargo != tauri || cargo != web {
        bail!(
            "version mismatch: Cargo.toml [workspace.package] = {cargo}, \
             apps/desktop/tauri.conf.json = {tauri}, \
             apps/web/package.json = {web}; all three must be identical"
        );
    }
    Ok(cargo)
}

fn check_versions() -> Result<()> {
    let root = workspace_root()?;
    let read = |relative: &str| -> Result<String> {
        let path = root.join(relative);
        fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    };
    let version = check_versions_text(
        &read("Cargo.toml")?,
        &read("apps/desktop/tauri.conf.json")?,
        &read("apps/web/package.json")?,
    )?;
    println!("versions consistent: {version}");
    Ok(())
}

fn cargo_target_dir(root: &Path) -> Result<PathBuf> {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(root)
        .output()
        .context("run cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    Ok(PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .context("cargo metadata omitted target_directory")?,
    ))
}

fn slugify(text: &str) -> String {
    let text = HTML_TAG.replace_all(text, "");
    let text = MARKDOWN_LABEL.replace_all(&text, "$1");
    let text = INLINE_CODE_TEXT.replace_all(&text, "$1");
    let text = text.replace(['*', '_', '~'], "");
    let lower = text.trim().to_lowercase();
    let filtered = INVALID_SLUG.replace_all(&lower, "");
    filtered.replace(' ', "-")
}

fn anchors(file: &Path) -> Result<HashSet<String>> {
    let mut found = HashSet::new();
    let mut counts = HashMap::new();
    let mut fence: Option<char> = None;
    for line in fs::read_to_string(file)?.lines() {
        let trimmed = line.trim_start();
        let marker = trimmed.chars().next().filter(|ch| *ch == '`' || *ch == '~');
        if let Some(ch) = marker {
            if trimmed.chars().take_while(|item| *item == ch).count() >= 3 {
                if fence.is_none() {
                    fence = Some(ch);
                } else if fence == Some(ch) {
                    fence = None;
                }
                continue;
            }
        }
        if fence.is_some() {
            continue;
        }
        if let Some(captures) = HEADING.captures(line) {
            let base = slugify(&captures[1]);
            let count = *counts.get(&base).unwrap_or(&0);
            counts.insert(base.clone(), count + 1);
            found.insert(if count == 0 {
                base
            } else {
                format!("{base}-{count}")
            });
        }
        for captures in HTML_ANCHOR.captures_iter(line) {
            found.insert(captures[1].to_owned());
        }
    }
    Ok(found)
}

fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push("..");
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn percent_decode(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                bail!("malformed URL encoding");
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3])?;
            decoded.push(u8::from_str_radix(hex, 16).context("malformed URL encoding")?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Ok(String::from_utf8(decoded)?)
}

/// The release workflow must keep the repository write token out of every
/// job that runs dependency or build-script code. Only the `publish` job
/// may hold `contents: write`, and no checkout may persist credentials into
/// `.git/config` where a poisoned build script could read them.
fn check_release_workflow() -> Result<()> {
    let path = workspace_root()?.join(".github/workflows/release.yml");
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    check_release_workflow_text(&text)
}

fn check_release_workflow_text(text: &str) -> Result<()> {
    let lines: Vec<&str> = text.lines().collect();
    let jobs_at = lines
        .iter()
        .position(|line| *line == "jobs:")
        .context("release.yml has no top-level jobs:")?;
    let top = &lines[..jobs_at];
    if top.iter().any(|line| line.trim() == "contents: write") {
        bail!("release.yml top-level permissions must not grant contents: write");
    }
    if !top.iter().any(|line| line.trim() == "contents: read") {
        bail!("release.yml top-level permissions must grant contents: read");
    }

    let mut jobs: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in &lines[jobs_at + 1..] {
        let is_job_header = line.starts_with("  ")
            && !line.starts_with("   ")
            && line.trim_end().ends_with(':')
            && !line.trim_start().starts_with('#');
        if is_job_header {
            jobs.push((line.trim().trim_end_matches(':'), Vec::new()));
        } else if let Some((_, body)) = jobs.last_mut() {
            body.push(line);
        }
    }
    if !jobs.iter().any(|(name, _)| *name == "publish") {
        bail!("release.yml has no publish job");
    }
    for (name, body) in &jobs {
        let has_write = body.iter().any(|line| line.trim() == "contents: write");
        if has_write && *name != "publish" {
            bail!("release.yml job {name} must not grant contents: write");
        }
        if *name == "publish" {
            if !has_write {
                bail!("release.yml publish job must grant contents: write");
            }
            if body
                .iter()
                .any(|line| line.contains("cargo ") || line.contains("pnpm "))
            {
                bail!("release.yml publish job must not run build tooling");
            }
        } else if body.iter().any(|line| {
            line.contains("GH_TOKEN") || line.contains("github.token") || line.contains("secrets.")
        }) {
            bail!("release.yml job {name} must not receive a GitHub token");
        }
    }

    let mut checkouts = 0;
    for (index, line) in lines.iter().enumerate() {
        if line.contains("actions/checkout@") {
            checkouts += 1;
            let persisted_off = lines[index + 1..]
                .iter()
                .take(3)
                .any(|next| next.trim() == "persist-credentials: false");
            if !persisted_off {
                bail!(
                    "release.yml checkout at line {} must set persist-credentials: false",
                    index + 1
                );
            }
        }
    }
    if checkouts == 0 {
        bail!("release.yml has no actions/checkout step");
    }

    // A fresh runner has an empty profile, so a bare `vela-native.exe
    // doctor` always exits 1 on the unconfigured ACP/MCP/login checks.
    // Every tag must smoke through the empty-profile assertion instead;
    // branching the smoke on the tag name is what made non-preview
    // releases unpublishable.
    if !lines
        .iter()
        .any(|line| line.contains("smoke-native-preview"))
    {
        bail!("release.yml must smoke the packaged build with xtask smoke-native-preview");
    }
    if lines.iter().any(|line| {
        line.contains("vela-native.exe\" doctor") || line.contains("vela-native.exe doctor")
    }) {
        bail!(
            "release.yml must not run a bare vela-native.exe doctor; \
             use the empty-profile smoke assertion for every tag"
        );
    }
    if lines.iter().any(|line| line.contains("*-native-preview")) {
        bail!("release.yml smoke must not depend on a native-preview tag name");
    }

    // The packaged vela-wsl is a Linux ELF that the Windows job cannot
    // execute, so the Linux job must actually run it and compare its
    // --version output; a bare `test -f` on Windows let a wrong-arch or
    // stale core ship unnoticed.
    if !lines
        .iter()
        .any(|line| line.contains("vela-wsl --version") || line.contains("vela-wsl\" --version"))
    {
        bail!(
            "release.yml linux-core job must execute vela-wsl --version and compare \
             it with the workspace version"
        );
    }

    // The preflight must verify all three version declarations agree;
    // reading only Cargo.toml let a missed Tauri/web bump ship silently.
    if !lines.iter().any(|line| line.contains("check-versions")) {
        bail!(
            "release.yml preflight must run xtask check-versions so Cargo.toml, \
             tauri.conf.json and apps/web/package.json versions cannot drift"
        );
    }

    // Only the exact version label is a formal release; any "-<suffix>"
    // (rc, uppercase PREVIEW, native-preview, ...) must publish as a
    // prerelease. Keying --prerelease on a lowercase "preview" substring
    // let candidate tags publish as Latest.
    if lines.iter().any(|line| line.contains("*preview*)")) {
        bail!(
            "release.yml must not key --prerelease on a preview substring; \
             any suffixed label is a prerelease"
        );
    }
    if !lines
        .iter()
        .any(|line| line.contains("*-*)") && line.contains("--prerelease"))
    {
        bail!(
            "release.yml must mark every suffixed label (\"*-*\") as --prerelease; \
             only the exact version label is a formal release"
        );
    }
    Ok(())
}

fn check_docs_links() -> Result<()> {
    let root = workspace_root()?;
    let output = Command::new("git")
        .args(["ls-files", "-z", "--", "*.md"])
        .current_dir(&root)
        .output()
        .context("list Markdown files with git")?;
    if !output.status.success() {
        bail!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let files: Vec<String> = String::from_utf8(output.stdout)?
        .split('\0')
        .filter(|file| {
            !file.is_empty()
                && root.join(file).is_file()
                && !file.split('/').any(|part| {
                    matches!(part, "node_modules" | "dist" | "build" | "target" | ".git")
                })
        })
        .map(str::to_owned)
        .collect();

    let mut errors = Vec::new();
    let mut anchor_cache: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut link_count = 0usize;

    for file in &files {
        let file_path = root.join(file);
        let mut fence: Option<char> = None;
        for (index, raw_line) in fs::read_to_string(&file_path)?.lines().enumerate() {
            let trimmed = raw_line.trim_start();
            let marker = trimmed.chars().next().filter(|ch| *ch == '`' || *ch == '~');
            if let Some(ch) = marker {
                if trimmed.chars().take_while(|item| *item == ch).count() >= 3 {
                    if fence.is_none() {
                        fence = Some(ch);
                    } else if fence == Some(ch) {
                        fence = None;
                    }
                    continue;
                }
            }
            if fence.is_some() {
                continue;
            }
            let line = INLINE_CODE_SPAN.replace_all(raw_line, |captures: &Captures<'_>| {
                " ".repeat(captures[0].chars().count())
            });
            for captures in MARKDOWN_LINK.captures_iter(&line) {
                check_link(
                    &root,
                    file,
                    index + 1,
                    &captures[1],
                    &mut anchor_cache,
                    &mut link_count,
                    &mut errors,
                )?;
            }
            if let Some(captures) = LINK_DEFINITION.captures(&line) {
                check_link(
                    &root,
                    file,
                    index + 1,
                    &captures[1],
                    &mut anchor_cache,
                    &mut link_count,
                    &mut errors,
                )?;
            }
        }
    }

    if !errors.is_empty() {
        for error in &errors {
            eprintln!("{error}");
        }
        bail!(
            "{} broken link(s) in {} Markdown files",
            errors.len(),
            files.len()
        );
    }
    println!(
        "OK: {} relative links checked in {} Markdown files",
        link_count,
        files.len()
    );
    Ok(())
}

fn check_link(
    root: &Path,
    file: &str,
    line_number: usize,
    raw_target: &str,
    anchor_cache: &mut HashMap<PathBuf, HashSet<String>>,
    link_count: &mut usize,
    errors: &mut Vec<String>,
) -> Result<()> {
    let target = raw_target.trim_start_matches('<').trim_end_matches('>');
    if target.is_empty() || target.starts_with("//") || EXTERNAL_SCHEME.is_match(target) {
        return Ok(());
    }
    *link_count += 1;
    let (path_part, anchor) = target.split_once('#').unwrap_or((target, ""));
    let path_part = match percent_decode(path_part) {
        Ok(value) => value,
        Err(_) => {
            errors.push(format!(
                "{file}:{line_number}: malformed URL encoding -> {target}"
            ));
            return Ok(());
        }
    };
    let anchor = match percent_decode(anchor) {
        Ok(value) => value,
        Err(_) => {
            errors.push(format!(
                "{file}:{line_number}: malformed URL encoding -> {target}"
            ));
            return Ok(());
        }
    };
    let current = root.join(file);
    let absolute = if path_part.is_empty() {
        current.clone()
    } else if let Some(stripped) = path_part.strip_prefix('/') {
        root.join(stripped)
    } else {
        current
            .parent()
            .context("Markdown file has no parent directory")?
            .join(&path_part)
    };
    let normalized = normalize(&absolute);
    if !normalized.starts_with(root) {
        errors.push(format!(
            "{file}:{line_number}: link escapes repository -> {target}"
        ));
        return Ok(());
    }
    if !normalized.exists() {
        errors.push(format!("{file}:{line_number}: missing target -> {target}"));
        return Ok(());
    }
    if !anchor.is_empty()
        && normalized
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    {
        let known = if let Some(cached) = anchor_cache.get(&normalized) {
            cached.clone()
        } else {
            let computed = anchors(&normalized)?;
            anchor_cache.insert(normalized.clone(), computed.clone());
            computed
        };
        if !known.contains(&anchor) {
            errors.push(format!(
                "{file}:{line_number}: missing anchor #{anchor} -> {target}"
            ));
        }
    }
    Ok(())
}

fn smoke_native_preview(folder: &Path) -> Result<()> {
    let folder = folder.canonicalize().context("resolve packaged folder")?;
    let temp = tempfile::Builder::new()
        .prefix("vela-smoke-")
        .tempdir()
        .context("create isolated smoke profile")?;
    let home = temp.path().join("profile");
    let mut command = Command::new(folder.join("vela-native.exe"));
    command.arg("doctor").env("VELA_HOME", &home);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output().context("run vela-native.exe doctor")?;
    if output.status.code() != Some(1) {
        bail!(
            "an empty profile must report unconfigured ACP and MCP, got {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout)
        );
    }
    if home.exists() {
        bail!("doctor must not initialize the user profile");
    }

    let wsl_configured =
        std::env::var_os("VELA_WSL_CORE").is_some() || std::env::var_os("VELA_WSL_HOME").is_some();
    let wsl_pattern = if wsl_configured {
        r#"^WSL2: OK \(.+"wsl2":true.*\)$"#
    } else {
        r#"^WSL2: (OK \(.+"wsl2":true.*\)|FAILED \(.+\))$"#
    };
    let checks = [
        r"^Windows 11: OK \(\d+\)$".to_owned(),
        r"^Credential Manager: OK \(read/write/delete\)$".to_owned(),
        r"^Job Object: OK \(kill-on-close\)$".to_owned(),
        wsl_pattern.to_owned(),
        r"^ACP profiles: FAILED \(unconfigured \[\]\)$".to_owned(),
        r"^MCP profiles: FAILED \(unconfigured \[\]\)$".to_owned(),
        r"^MCP runtimes: (OK \(uvx=true npx=true\)|FAILED \(PATH uvx=(false npx=(true|false)|true npx=false)\))$".to_owned(),
        r"^Claude login: (OK \(logged_in\)|FAILED \((Claude ACP CLI 未配置|未确认登录，请检查该 ACP 使用的账号)\))$".to_owned(),
        r"^Codex login: FAILED \((ACP CLI 未配置|Codex ACP 独立目录尚未初始化)\)$".to_owned(),
    ];
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.len() != checks.len() {
        bail!("unexpected doctor output:\n{stdout}");
    }
    for (index, (line, pattern)) in lines.iter().zip(checks).enumerate() {
        let regex = Regex::new(&pattern)?;
        if !regex.is_match(line) {
            bail!("unexpected doctor line {}: {line}", index + 1);
        }
    }
    println!(
        "Packaged smoke: Windows, credential store, Job Object and read-only empty profile checks passed."
    );
    Ok(())
}

struct PortableLock(PathBuf);

impl PortableLock {
    fn acquire(dir: &Path, name: &str) -> Result<Self> {
        let path = dir.join(format!(".{name}.packaging-lock"));
        fs::create_dir(&path)
            .with_context(|| format!("acquire packaging lock {}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for PortableLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

// Each rename is same-volume. Multiple paths do not form an atomic filesystem
// transaction. Roll back completed renames if an ordinary promotion fails.
fn promote_portable_outputs(pending: &Path, release: &Path, names: &[&str]) -> Result<()> {
    let backup = tempfile::Builder::new()
        .prefix(".vela-backup-")
        .tempdir_in(release)?;
    let mut saved = Vec::new();
    let mut placed = Vec::new();
    let result = (|| -> Result<()> {
        for name in names {
            let final_path = release.join(name);
            if final_path.try_exists()? {
                fs::rename(&final_path, backup.path().join(name))
                    .with_context(|| format!("preserve old output {}", final_path.display()))?;
                saved.push(*name);
            }
        }
        for name in names {
            fs::rename(pending.join(name), release.join(name))
                .with_context(|| format!("promote new portable output {name}"))?;
            placed.push(*name);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut rollback_failed = false;
        for name in placed.into_iter().rev() {
            rollback_failed |= fs::rename(release.join(name), pending.join(name)).is_err();
        }
        for name in saved.into_iter().rev() {
            let final_path = release.join(name);
            let free = matches!(final_path.try_exists(), Ok(false));
            rollback_failed |= !free || fs::rename(backup.path().join(name), final_path).is_err();
        }
        if rollback_failed {
            let retained = backup.keep();
            bail!(
                "{error:#}; portable rollback incomplete, preserved backup at {}",
                retained.display()
            );
        }
        return Err(error);
    }
    Ok(())
}

// Keep previous generations available to readers that captured an older pointer.
fn snapshot_portable_generation(pending: &Path, release: &Path) -> Result<tempfile::TempDir> {
    let generation = tempfile::Builder::new()
        .prefix(".vela-generation-")
        .tempdir_in(release)?;
    let mut files = Vec::new();
    collect_files(pending, pending, &mut files)?;
    for file in files {
        let destination = generation.path().join(&file);
        fs::create_dir_all(destination.parent().context("generation file parent")?)?;
        fs::copy(pending.join(&file), destination)?;
    }
    Ok(generation)
}

fn publish_portable_pointer(
    generation: tempfile::TempDir,
    release: &Path,
    name: &str,
) -> Result<()> {
    use std::io::Write;
    let path = generation
        .path()
        .file_name()
        .and_then(OsStr::to_str)
        .context("generation basename")?;
    let mut pointer = tempfile::NamedTempFile::new_in(release)?;
    serde_json::to_writer(
        &mut pointer,
        &serde_json::json!({"version": 1, "directory": path, "folder": name,
                           "zip": format!("{name}.zip"), "checksum": format!("{name}.zip.sha256")}),
    )?;
    pointer.flush()?;
    pointer.as_file().sync_all()?;
    // Retain the generation even if the final rename fails. In particular,
    // no destructor can remove it after the pointer has become visible.
    let retained = generation.keep();
    pointer
        .persist(release.join(format!("{name}.current.json")))
        .with_context(|| {
            format!(
                "publish generation pointer; complete generation retained at {}",
                retained.display()
            )
        })?;
    Ok(())
}

/// Validate the Linux core that is about to be packaged. Checking only the
/// 4-byte ELF magic let arm64/32-bit/object/truncated files and stale
/// `target/wsl/vela-wsl` copies from an older release into the portable
/// package. Parse the ELF header and program headers instead: the file must
/// be a complete 64-bit little-endian x86_64 executable (EXEC or PIE/DYN,
/// never a relocatable .o), every file-backed segment must lie inside the
/// file, a PT_INTERP interpreter (when present; static builds have none)
/// must be a NUL-terminated absolute path, and the binary must carry the
/// `vela-wsl <version>` stamp printed by `vela-wsl --version` for exactly
/// the workspace version being packaged.
fn validate_wsl_elf(bytes: &[u8], expected_version: &str) -> Result<()> {
    const ELF_HEADER_LEN: usize = 64;
    const PROGRAM_HEADER_LEN: usize = 56;
    if bytes.len() < ELF_HEADER_LEN {
        bail!(
            "vela-wsl is truncated: {} bytes, smaller than a 64-bit ELF header",
            bytes.len()
        );
    }
    if bytes[..4] != [0x7f, b'E', b'L', b'F'] {
        bail!("vela-wsl is not an ELF file (bad magic)");
    }
    if bytes[4] != 2 {
        bail!("vela-wsl is not a 64-bit ELF (EI_CLASS={})", bytes[4]);
    }
    if bytes[5] != 1 {
        bail!(
            "vela-wsl is not a little-endian ELF (EI_DATA={}); x86_64 requires little-endian",
            bytes[5]
        );
    }
    if bytes[6] != 1 {
        bail!("vela-wsl has unsupported EI_VERSION={}", bytes[6]);
    }
    if !matches!(bytes[7], 0 | 3) {
        bail!(
            "vela-wsl has unsupported EI_OSABI={} (expected System V or GNU/Linux)",
            bytes[7]
        );
    }
    let u16_at = |offset: usize| u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
    let u32_at = |offset: usize| {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };
    let u64_at = |offset: usize| {
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&bytes[offset..offset + 8]);
        u64::from_le_bytes(raw)
    };
    let e_type = u16_at(16);
    if !matches!(e_type, 2 | 3) {
        bail!(
            "vela-wsl e_type={e_type} is not an executable (expected EXEC=2 or DYN=3; \
             relocatable objects must not be packaged)"
        );
    }
    let e_machine = u16_at(18);
    if e_machine != 62 {
        bail!("vela-wsl e_machine={e_machine} is not x86_64 (62)");
    }
    if u32_at(20) != 1 {
        bail!("vela-wsl e_version={} is not 1", u32_at(20));
    }
    if u64_at(24) == 0 {
        bail!("vela-wsl has a zero ELF entry point");
    }
    if usize::from(u16_at(52)) != ELF_HEADER_LEN {
        bail!("vela-wsl e_ehsize={} is not 64", u16_at(52));
    }
    if usize::from(u16_at(54)) != PROGRAM_HEADER_LEN {
        bail!("vela-wsl e_phentsize={} is not 56", u16_at(54));
    }
    let phnum = usize::from(u16_at(56));
    if phnum == 0 || phnum == 0xffff {
        bail!("vela-wsl has an unsupported program header count ({phnum})");
    }
    let phoff = usize::try_from(u64_at(32)).context("vela-wsl e_phoff overflows usize")?;
    let table_end = phnum
        .checked_mul(PROGRAM_HEADER_LEN)
        .and_then(|len| phoff.checked_add(len))
        .context("vela-wsl program header table overflows")?;
    if phoff < ELF_HEADER_LEN || table_end > bytes.len() {
        bail!(
            "vela-wsl is truncated: program header table [{phoff}, {table_end}) \
             exceeds file size {}",
            bytes.len()
        );
    }
    let mut has_executable_load = false;
    for index in 0..phnum {
        let header = &bytes[phoff + index * PROGRAM_HEADER_LEN..][..PROGRAM_HEADER_LEN];
        let p_type = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let p_flags = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let field = |offset: usize| {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&header[offset..offset + 8]);
            u64::from_le_bytes(raw)
        };
        let p_offset = field(8);
        let p_filesz = field(32);
        if p_type != 0 && p_filesz > 0 {
            let end = p_offset
                .checked_add(p_filesz)
                .context("vela-wsl segment range overflows")?;
            if end > bytes.len() as u64 {
                bail!(
                    "vela-wsl is truncated: segment type {p_type} spans \
                     [{p_offset}, {end}) but the file is {} bytes",
                    bytes.len()
                );
            }
        }
        match p_type {
            // PT_LOAD with PF_X: there must be real executable code.
            1 if p_flags & 1 != 0 && p_filesz > 0 => has_executable_load = true,
            // PT_INTERP: a dynamic binary must name a usable interpreter.
            // Static binaries legitimately have no PT_INTERP at all.
            3 => {
                let start = usize::try_from(p_offset).context("PT_INTERP offset overflows")?;
                let len = usize::try_from(p_filesz).context("PT_INTERP size overflows")?;
                let interp = &bytes[start..start + len];
                if len < 2 || interp[len - 1] != 0 || interp[..len - 1].contains(&0) {
                    bail!("vela-wsl PT_INTERP is not a single NUL-terminated string");
                }
                if interp[0] != b'/' {
                    bail!(
                        "vela-wsl PT_INTERP {:?} is not an absolute interpreter path",
                        String::from_utf8_lossy(&interp[..len - 1])
                    );
                }
            }
            _ => {}
        }
    }
    if !has_executable_load {
        bail!("vela-wsl has no executable PT_LOAD segment");
    }
    // Freshness: the exact `--version` line for the version being packaged
    // must be embedded, with a boundary after it so that e.g. a 0.1.10101
    // binary cannot satisfy a 0.1.1010 package by prefix match.
    let stamp = format!("vela-wsl {expected_version}");
    let stamped = bytes.windows(stamp.len()).enumerate().any(|(at, window)| {
        window == stamp.as_bytes()
            && bytes
                .get(at + stamp.len())
                .is_none_or(|next| {
                    !next.is_ascii_alphanumeric() && !matches!(*next, b'.' | b'-' | b'+')
                })
    });
    if !stamped {
        bail!(
            "vela-wsl does not carry the version stamp {stamp:?}; it is stale or \
             built from another release - rebuild it in WSL2 and copy it to \
             target/wsl/vela-wsl"
        );
    }
    Ok(())
}

fn build_portable(args: Vec<String>) -> Result<()> {
    let root = workspace_root()?;
    let version = workspace_version()?;
    let mut label = format!("{version}-preview.1");
    let mut win_only = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--label" => {
                index += 1;
                label = args.get(index).context("--label requires a value")?.clone();
            }
            "--win-only" => win_only = true,
            other => bail!("unknown build-portable argument: {other}"),
        }
        index += 1;
    }
    let label_re = RegexBuilder::new(r"^\d+\.\d+\.\d+(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?$")
        .case_insensitive(true)
        .build()?;
    if !label_re.is_match(&label) {
        bail!("invalid version label: {label}");
    }
    if !cfg!(target_os = "windows") || !cfg!(target_arch = "x86_64") {
        bail!("build the native package on Windows x64");
    }

    let target_dir = cargo_target_dir(&root)?;
    let wsl_candidates = [
        root.join("target/wsl/vela-wsl"),
        target_dir.join("wsl/vela-wsl"),
    ];
    let wsl = wsl_candidates
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned();
    if !win_only {
        let wsl_path = wsl.as_ref().context(
            "Build the Linux core in WSL2 and copy the ELF to target/wsl/vela-wsl, or pass --win-only",
        )?;
        let bytes = fs::read(wsl_path)?;
        validate_wsl_elf(&bytes, &version)
            .with_context(|| format!("{} is not a usable Linux core", wsl_path.display()))?;
    }
    if !label.starts_with(&format!("{version}-")) && label != version {
        bail!("Version label does not match Cargo.toml version {version}");
    }

    // Tauri embeds apps/web/dist at cargo build time; beforeBuildCommand only
    // runs under the Tauri CLI, so build the frontend here or a stale dist
    // would be packaged silently under the new label.
    build_web_ui(&root)?;

    run_cargo(
        &root,
        &[
            "+nightly",
            "build",
            "--release",
            "--locked",
            "-p",
            "vela-desktop",
            "-p",
            "vela-native",
        ],
    )?;
    run_cargo(
        &root,
        &[
            "+nightly",
            "build",
            "--release",
            "--locked",
            "-p",
            "vela-core",
            "--bin",
            "vela-mcp",
        ],
    )?;
    let helper = target_dir.join("release/vela-native.exe");
    if !helper.is_file() {
        bail!("cargo build completed without producing vela-native.exe");
    }

    let release_dir = root.join("release");
    let name = format!("vela-{label}-win-x64");
    fs::create_dir_all(&release_dir)?;
    let _lock = PortableLock::acquire(&release_dir, &name)?;
    let pending = tempfile::Builder::new()
        .prefix(".vela-package-")
        .tempdir_in(&release_dir)?;
    let stage = pending.path().join(&name);
    fs::create_dir(&stage)?;
    fs::copy(
        target_dir.join("release/vela-desktop.exe"),
        stage.join("Vela.exe"),
    )?;
    let webview_loader = target_dir.join("release/WebView2Loader.dll");
    if webview_loader.is_file() {
        fs::copy(&webview_loader, stage.join("WebView2Loader.dll"))?;
    }
    fs::copy(&helper, stage.join("vela-native.exe"))?;
    fs::copy(
        target_dir.join("release/vela-mcp.exe"),
        stage.join("vela-mcp.exe"),
    )?;
    if !win_only {
        fs::copy(wsl.context("missing WSL core")?, stage.join("vela-wsl"))?;
    }
    fs::write(
        stage.join("README.txt"),
        format!(
            "Vela {label} — Windows x64{}\n\nUses the Windows WebView2 runtime; no Node.js runtime is bundled.\n\n  Vela.exe                 Tauri 2 + React workspace\n  vela-native.exe doctor   Check Windows, credentials, Job, ACP and MCP{}\n  vela-mcp.exe             Read-only stdio MCP server for external agents\n{}\nData: %USERPROFILE%\\.vela\\native.db and .vela\\wt\nOverride the profile with VELA_HOME.\n\nClosing the window hides Vela when the tray is available. Use Quit in the\ntray menu to exit. Managed tasks use a Windows Job Object. On restart,\ninterrupted writes and commands are never replayed automatically.\n\nMock is a simulator. The built-in kernel runs local tools unless a trusted\nJSONL model is configured. External ACP and MCP programs require verification.\n",
            if win_only { " (Windows only)" } else { "" },
            if win_only {
                ""
            } else {
                "\n  vela-wsl                 Optional Linux x64 core for WSL2 (Ubuntu 24.04)"
            },
            if win_only {
                String::new()
            } else {
                "From the unpacked directory in PowerShell, install the optional Linux core:\n  wsl -d Ubuntu --exec bash -c 'install -Dm755 ./vela-wsl \"$HOME/.local/bin/vela-wsl\"'\n  .\\vela-native.exe doctor\nUse Ctrl+K to select a distribution. Use Linux repository paths under /home,\nnot /mnt/c or UNC shares. Linux data is stored in ~/.vela inside that distribution.\n"
                    .to_owned()
            }
        ),
    )?;

    let mut files = Vec::new();
    collect_files(&stage, &stage, &mut files)?;
    files.sort();
    let mut lines = Vec::new();
    for file in &files {
        lines.push(format!(
            "{}  {}",
            sha256(&stage.join(file))?,
            file.to_string_lossy().replace('\\', "/")
        ));
    }
    fs::write(stage.join("SHA256SUMS.txt"), lines.join("\r\n") + "\r\n")?;

    let zip = pending.path().join(format!("{name}.zip"));
    let source = stage.join("*").to_string_lossy().replace('\'', "''");
    let destination = zip.to_string_lossy().replace('\'', "''");
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$ErrorActionPreference='Stop'; Compress-Archive -Path '{source}' -DestinationPath '{destination}' -CompressionLevel Optimal -Force"
            ),
        ])
        .status()
        .context("run PowerShell Compress-Archive")?;
    if !status.success() {
        bail!("PowerShell Compress-Archive failed");
    }
    fs::write(
        zip.with_extension("zip.sha256"),
        format!("{}  {name}.zip\n", sha256(&zip)?),
    )?;
    let generation = snapshot_portable_generation(pending.path(), &release_dir)?;
    promote_portable_outputs(
        pending.path(),
        &release_dir,
        &[&name, &format!("{name}.zip"), &format!("{name}.zip.sha256")],
    )?;
    publish_portable_pointer(generation, &release_dir, &name)?;
    let stage = release_dir.join(&name);
    let zip = release_dir.join(format!("{name}.zip"));
    println!("folder: {}", stage.display());
    println!(
        "zip: {} ({:.1} MB)",
        zip.display(),
        fs::metadata(&zip)?.len() as f64 / 1024.0 / 1024.0
    );
    Ok(())
}

fn build_web_ui(root: &Path) -> Result<()> {
    // pnpm ships as a .cmd shim under npm/corepack on Windows and as a plain
    // executable from the standalone installer; try both before giving up.
    let candidates: &[&str] = if cfg!(windows) {
        &["pnpm.cmd", "pnpm"]
    } else {
        &["pnpm"]
    };
    let mut last_error = None;
    for candidate in candidates {
        match Command::new(candidate)
            .args(["--dir", "apps/web", "build"])
            .current_dir(root)
            .status()
        {
            Ok(status) if status.success() => return ensure_web_dist(root).map(|_| ()),
            Ok(_) => bail!(
                "pnpm --dir apps/web build failed; fix the frontend build (missing dependencies? run `pnpm --dir apps/web install --frozen-lockfile`) and retry"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                last_error = Some(error);
            }
            Err(error) => return Err(error).context("run pnpm --dir apps/web build"),
        }
    }
    Err(last_error.expect("at least one pnpm candidate"))
        .context("pnpm not found; install pnpm to build the web UI before packaging")
}

fn ensure_web_dist(root: &Path) -> Result<PathBuf> {
    let index = root.join("apps/web/dist/index.html");
    if !index.is_file() {
        bail!(
            "frontend build did not produce {}; refusing to package a missing or stale UI",
            index.display()
        );
    }
    Ok(index)
}

fn run_cargo(root: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()
        .context("run cargo")?;
    if !status.success() {
        bail!("cargo {} failed", args.join(" "));
    }
    Ok(())
}

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files)?;
        } else {
            files.push(
                path.strip_prefix(root)
                    .context("stage file escaped stage directory")?
                    .to_path_buf(),
            );
        }
    }
    Ok(())
}

fn sha256(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    digest.update(fs::read(path)?);
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_matches_markdown_heading_rules() {
        assert_eq!(slugify("Hello, **World**"), "hello-world");
        assert_eq!(slugify("`Code` 标题"), "code-标题");
    }

    const RELEASE_WORKFLOW_OK: &str = "permissions:\n  contents: read\n\njobs:\n  build:\n    steps:\n      - uses: actions/checkout@v4\n        with:\n          persist-credentials: false\n      - run: cargo build\n      - run: cargo run -p xtask -- check-versions\n      - run: ./target/release/vela-wsl --version\n      - run: cargo run -p xtask -- smoke-native-preview release/folder\n  publish:\n    permissions:\n      contents: write\n    steps:\n      - uses: actions/checkout@v4\n        with:\n          persist-credentials: false\n      - run: |\n          case \"$label\" in\n            *-*) prerelease=\"--prerelease\" ;;\n          esac\n          gh release create $prerelease\n        env:\n          GH_TOKEN: token\n";

    #[test]
    fn release_workflow_check_accepts_publish_only_write() {
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK).is_ok());
    }

    #[test]
    fn release_workflow_check_rejects_top_level_write() {
        let bad = RELEASE_WORKFLOW_OK.replacen("contents: read", "contents: write", 1);
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_persisted_checkout_credentials() {
        let bad = RELEASE_WORKFLOW_OK.replacen("persist-credentials: false\n", "", 1);
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_packaged_smoke() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: cargo run -p xtask -- smoke-native-preview release/folder\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_bare_doctor_smoke() {
        // The pre-#101 shape: preview tags smoke, other tags run a bare
        // doctor that always fails on a fresh runner's empty profile.
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: cargo run -p xtask -- smoke-native-preview release/folder\n",
            "      - run: |\n          case \"$GITHUB_REF_NAME\" in\n            v*-native-preview.*) cargo run -p xtask -- smoke-native-preview release/folder ;;\n            *) \"release/folder/vela-native.exe\" doctor ;;\n          esac\n",
            1,
        );
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_preview_keyed_prerelease() {
        // The pre-#111 shape: only lowercase "preview" labels were
        // prereleases, so rc/uppercase-PREVIEW tags published as Latest.
        let bad = RELEASE_WORKFLOW_OK.replacen("*-*)", "*preview*)", 1);
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_prerelease_marking() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "            *-*) prerelease=\"--prerelease\" ;;\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_token_in_build_job() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "- run: cargo build",
            "- run: cargo build\n        env:\n          GH_TOKEN: token",
            1,
        );
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_version_consistency_check() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: cargo run -p xtask -- check-versions\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad).is_err());
    }

    const CARGO_TOML_OK: &str = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.1.1010\"\nedition = \"2021\"\n";

    #[test]
    fn versions_check_accepts_consistent_versions() -> Result<()> {
        let version = check_versions_text(
            CARGO_TOML_OK,
            "{\"version\": \"0.1.1010\"}",
            "{\"name\": \"@vela/web\", \"version\": \"0.1.1010\"}",
        )?;
        assert_eq!(version, "0.1.1010");
        Ok(())
    }

    #[test]
    fn versions_check_rejects_stale_tauri_version() {
        let error = check_versions_text(
            CARGO_TOML_OK,
            "{\"version\": \"0.1.1009\"}",
            "{\"version\": \"0.1.1010\"}",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("0.1.1010"), "{error}");
        assert!(error.contains("0.1.1009"), "{error}");
    }

    #[test]
    fn versions_check_rejects_stale_web_version() {
        assert!(check_versions_text(
            CARGO_TOML_OK,
            "{\"version\": \"0.1.1010\"}",
            "{\"version\": \"0.1.1008\"}",
        )
        .is_err());
    }

    #[test]
    fn versions_check_rejects_missing_version_fields() {
        assert!(check_versions_text(CARGO_TOML_OK, "{}", "{\"version\": \"0.1.1010\"}").is_err());
        assert!(check_versions_text(
            "[workspace.package]\nedition = \"2021\"\n",
            "{\"version\": \"0.1.1010\"}",
            "{\"version\": \"0.1.1010\"}",
        )
        .is_err());
        // A version under another table is not the workspace version.
        assert!(check_versions_text(
            "[package]\nversion = \"0.1.1010\"\n",
            "{\"version\": \"0.1.1010\"}",
            "{\"version\": \"0.1.1010\"}",
        )
        .is_err());
    }

    /// Minimal synthetic ELF64: header + PT_LOAD(R+X) + optional PT_INTERP,
    /// followed by the interpreter string and the version stamp.
    fn fake_wsl_elf(e_type: u16, stamp: &str, interp: Option<&str>) -> Vec<u8> {
        let phnum: u16 = if interp.is_some() { 2 } else { 1 };
        let interp_at = 64 + usize::from(phnum) * 56;
        let interp_bytes: Vec<u8> = interp
            .map(|path| {
                let mut raw = path.as_bytes().to_vec();
                raw.push(0);
                raw
            })
            .unwrap_or_default();
        let stamp_at = interp_at + interp_bytes.len();
        let total = stamp_at + stamp.len() + 1;
        let mut bytes = vec![0u8; total];
        bytes[..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
        bytes[4] = 2; // EI_CLASS = 64-bit
        bytes[5] = 1; // EI_DATA = little-endian
        bytes[6] = 1; // EI_VERSION
        bytes[16..18].copy_from_slice(&e_type.to_le_bytes());
        bytes[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86_64
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        bytes[24..32].copy_from_slice(&0x401000u64.to_le_bytes()); // entry
        bytes[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        bytes[52..54].copy_from_slice(&64u16.to_le_bytes());
        bytes[54..56].copy_from_slice(&56u16.to_le_bytes());
        bytes[56..58].copy_from_slice(&phnum.to_le_bytes());
        let phdr =
            |bytes: &mut [u8],
             index: usize,
             p_type: u32,
             flags: u32,
             offset: u64,
             filesz: u64| {
                let at = 64 + index * 56;
                bytes[at..at + 4].copy_from_slice(&p_type.to_le_bytes());
                bytes[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
                bytes[at + 8..at + 16].copy_from_slice(&offset.to_le_bytes());
                bytes[at + 32..at + 40].copy_from_slice(&filesz.to_le_bytes());
                bytes[at + 40..at + 48].copy_from_slice(&filesz.to_le_bytes());
            };
        phdr(&mut bytes, 0, 1, 5, 0, total as u64); // PT_LOAD R+X over whole file
        if interp.is_some() {
            phdr(
                &mut bytes,
                1,
                3,
                4,
                interp_at as u64,
                interp_bytes.len() as u64,
            );
            bytes[interp_at..stamp_at].copy_from_slice(&interp_bytes);
        }
        bytes[stamp_at..stamp_at + stamp.len()].copy_from_slice(stamp.as_bytes());
        bytes
    }

    #[test]
    fn wsl_elf_check_accepts_dynamic_and_static_x86_64() {
        let dynamic = fake_wsl_elf(3, "vela-wsl 0.1.1010", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&dynamic, "0.1.1010").is_ok());
        let exec = fake_wsl_elf(2, "vela-wsl 0.1.1010", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&exec, "0.1.1010").is_ok());
        let static_elf = fake_wsl_elf(2, "vela-wsl 0.1.1010", None);
        assert!(validate_wsl_elf(&static_elf, "0.1.1010").is_ok());
    }

    #[test]
    fn wsl_elf_check_rejects_wrong_arch_class_and_object() {
        let ok = fake_wsl_elf(3, "vela-wsl 0.1.1010", Some("/lib64/ld-linux-x86-64.so.2"));
        let mut arm64 = ok.clone();
        arm64[18..20].copy_from_slice(&183u16.to_le_bytes());
        assert!(validate_wsl_elf(&arm64, "0.1.1010").is_err());
        let mut class32 = ok.clone();
        class32[4] = 1;
        assert!(validate_wsl_elf(&class32, "0.1.1010").is_err());
        let mut big_endian = ok.clone();
        big_endian[5] = 2;
        assert!(validate_wsl_elf(&big_endian, "0.1.1010").is_err());
        // A relocatable .o carries the same magic and machine.
        let object = fake_wsl_elf(1, "vela-wsl 0.1.1010", None);
        assert!(validate_wsl_elf(&object, "0.1.1010").is_err());
        assert!(
            validate_wsl_elf(b"not an elf at all, padded to pass length.......", "0.1.1010")
                .is_err()
        );
    }

    #[test]
    fn wsl_elf_check_rejects_truncation() {
        let ok = fake_wsl_elf(3, "vela-wsl 0.1.1010", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&ok[..4], "0.1.1010").is_err());
        assert!(validate_wsl_elf(&ok[..63], "0.1.1010").is_err());
        // Header intact but the program header table is cut off.
        assert!(validate_wsl_elf(&ok[..100], "0.1.1010").is_err());
        // Segment claims bytes past EOF.
        let mut past_eof = ok.clone();
        past_eof[64 + 32..64 + 40].copy_from_slice(&((ok.len() as u64) + 4096).to_le_bytes());
        assert!(validate_wsl_elf(&past_eof, "0.1.1010").is_err());
    }

    #[test]
    fn wsl_elf_check_rejects_bad_interpreter() {
        let relative = fake_wsl_elf(3, "vela-wsl 0.1.1010", Some("ld-linux.so.2"));
        assert!(validate_wsl_elf(&relative, "0.1.1010").is_err());
        let mut unterminated = fake_wsl_elf(3, "vela-wsl 0.1.1010", Some("/lib64/ld.so"));
        let nul = unterminated
            .windows(8)
            .position(|window| window == b"ld.so\0ve")
            .expect("interp terminator");
        unterminated[nul + 5] = b'X';
        assert!(validate_wsl_elf(&unterminated, "0.1.1010").is_err());
    }

    #[test]
    fn wsl_elf_check_rejects_stale_or_missing_version_stamp() {
        let stale = fake_wsl_elf(3, "vela-wsl 0.1.1009", Some("/lib64/ld-linux-x86-64.so.2"));
        let error = validate_wsl_elf(&stale, "0.1.1010").unwrap_err().to_string();
        assert!(error.contains("vela-wsl 0.1.1010"), "{error}");
        // A longer version must not satisfy the package by prefix match.
        let longer = fake_wsl_elf(3, "vela-wsl 0.1.10101", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&longer, "0.1.1010").is_err());
        let unstamped = fake_wsl_elf(3, "some other core", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&unstamped, "0.1.1010").is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_wsl_version_smoke() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: ./target/release/vela-wsl --version\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad).is_err());
    }

    #[test]
    fn ensure_web_dist_requires_built_index() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert!(ensure_web_dist(root.path()).is_err());
        let dist = root.path().join("apps/web/dist");
        fs::create_dir_all(&dist)?;
        assert!(ensure_web_dist(root.path()).is_err());
        fs::write(dist.join("index.html"), "<html></html>")?;
        assert_eq!(ensure_web_dist(root.path())?, dist.join("index.html"));
        Ok(())
    }

    #[test]
    fn normalize_removes_parent_components() {
        assert_eq!(
            normalize(Path::new("C:/Code/vela/docs/../README.md")),
            PathBuf::from("C:/Code/vela/README.md")
        );
    }
}

#[cfg(test)]
mod portable_promotion_tests {
    use super::*;

    #[test]
    fn pointer_switches_generations_without_invalidating_old_readers() -> Result<()> {
        let release = tempfile::tempdir()?;
        let pending = tempfile::tempdir_in(release.path())?;
        let name = "fixture";
        let pointer = release.path().join("fixture.current.json");
        for text in ["old", "new"] {
            fs::write(pending.path().join("fixture.zip"), text)?;
            let generation = snapshot_portable_generation(pending.path(), release.path())?;
            if text == "new" {
                assert_eq!(current_zip(release.path(), &pointer)?, "old");
            }
            publish_portable_pointer(generation, release.path(), name)?;
            assert_eq!(current_zip(release.path(), &pointer)?, text);
            if text == "old" {
                fs::copy(&pointer, release.path().join("old-pointer.json"))?;
            }
        }
        assert_eq!(
            current_zip(release.path(), &release.path().join("old-pointer.json"))?,
            "old"
        );
        assert_eq!(current_zip(release.path(), &pointer)?, "new");
        Ok(())
    }

    fn current_zip(release: &Path, pointer: &Path) -> Result<String> {
        let data: Value = serde_json::from_slice(&fs::read(pointer)?)?;
        let dir = data["directory"].as_str().context("directory")?;
        let zip = data["zip"].as_str().context("zip")?;
        Ok(fs::read_to_string(release.join(dir).join(zip))?)
    }

    #[test]
    fn preserves_complete_previous_generation_on_failed_promotion() -> Result<()> {
        let release = tempfile::tempdir()?;
        let pending = tempfile::tempdir_in(release.path())?;
        let names = ["stage", "package.zip", "package.zip.sha256"];
        fs::create_dir(release.path().join("stage"))?;
        fs::write(release.path().join("stage/version"), "old stage")?;
        fs::create_dir(pending.path().join("stage"))?;
        fs::write(pending.path().join("stage/version"), "new stage")?;
        for name in &names[1..] {
            fs::write(release.path().join(name), format!("old {name}"))?;
        }
        fs::write(pending.path().join(names[1]), "new zip")?;
        let lock = PortableLock::acquire(release.path(), "fixture")?;
        assert!(PortableLock::acquire(release.path(), "fixture").is_err());
        assert!(promote_portable_outputs(pending.path(), release.path(), &names).is_err());
        assert_eq!(
            fs::read_to_string(release.path().join("stage/version"))?,
            "old stage"
        );
        for name in &names[1..] {
            assert_eq!(
                fs::read_to_string(release.path().join(name))?,
                format!("old {name}")
            );
        }
        fs::write(pending.path().join(names[2]), "new checksum")?;
        promote_portable_outputs(pending.path(), release.path(), &names)?;
        assert_eq!(
            fs::read_to_string(release.path().join("stage/version"))?,
            "new stage"
        );
        assert_eq!(
            fs::read_to_string(release.path().join(names[1]))?,
            "new zip"
        );
        assert_eq!(
            fs::read_to_string(release.path().join(names[2]))?,
            "new checksum"
        );
        drop(lock);
        assert!(PortableLock::acquire(release.path(), "fixture").is_ok());
        Ok(())
    }
}
