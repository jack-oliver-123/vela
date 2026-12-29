use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::Value;
use serde_yaml::Value as YamlValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    let rest: Vec<String> = args.collect();
    match command.as_str() {
        "version" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            println!("{}", workspace_version()?)
        }
        "check-versions" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            check_versions()?
        }
        "check-release-workflow" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            check_release_workflow()?
        }
        "check-workflow-pins" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            check_workflow_pins()?
        }
        "check-ipc-contract" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            check_ipc_contract()?
        }
        "check-verify-config" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            check_verify_config()?
        }
        "resolve-release" => {
            let parsed = parse_args(
                &command,
                &rest,
                &["--channel", "--base", "--existing-tags"],
                &[],
                0,
            )?;
            let channel = parsed.required("--channel")?;
            let base = parsed.optional("--base");
            let existing = parsed.optional("--existing-tags").unwrap_or_default();
            let tags: Vec<String> = existing
                .split(|ch: char| ch == ',' || ch.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let base_version = match base {
                Some(b) => b,
                None => workspace_version()?,
            };
            let (tag, version, channel_name) =
                compute_release_label(&channel, &base_version, &tags)?;
            println!(
                "{}",
                serde_json::json!({
                    "tag": tag,
                    "version": version,
                    "channel": channel_name,
                })
            );
        }
        "tauri-config" => {
            let parsed = parse_args(&command, &rest, &["--version"], &[], 0)?;
            let label = parsed.required("--version")?;
            let channel = channel_from_label(&label)?;
            println!("{}", tauri_config_override(&label, channel));
        }
        "smoke" => {
            let parsed = parse_args(&command, &rest, &["--version", "--channel"], &[], 1)?;
            let folder = parsed
                .positionals
                .first()
                .context("usage: xtask smoke <folder> [--version <label> --channel <channel>]")?;
            let label = parsed.optional("--version");
            let channel = parsed.optional("--channel");
            match (label, channel) {
                (Some(v), Some(c)) => {
                    if channel_from_label(&v)? != c {
                        bail!("label {v} does not match channel {c}");
                    }
                    smoke_package(Path::new(folder), Some((&v, &c)))?;
                }
                (None, None) => smoke_package(Path::new(folder), None)?,
                _ => bail!("--version and --channel must be provided together"),
            }
        }
        "verify-zip" => {
            let parsed = parse_args(&command, &rest, &["--version", "--channel"], &[], 1)?;
            let zip = parsed
                .positionals
                .first()
                .context("usage: xtask verify-zip <zip> [--version <label> --channel <channel>]")?;
            let label = parsed.optional("--version");
            let channel = parsed.optional("--channel");
            match (label, channel) {
                (Some(v), Some(c)) => {
                    verify_zip(Path::new(zip), Some((&v, &c)))?;
                }
                (None, None) => verify_zip(Path::new(zip), None)?,
                _ => bail!("--version and --channel must be provided together"),
            }
        }
        "build-portable" => build_portable(&rest)?,
        "help" | "-h" | "--help" => {
            parse_args(&command, &rest, &[], &[], 0)?;
            print_help()
        }
        other => bail!("unknown xtask command: {other}"),
    }
    Ok(())
}

fn print_help() {
    println!("cargo run --locked -p xtask -- <command>");
    println!("  version");
    println!("  check-versions");
    println!("  check-release-workflow");
    println!("  check-workflow-pins");
    println!("  check-ipc-contract");
    println!("  check-verify-config");
    println!("  resolve-release --channel <beta|stable> [--base <x.y.z>] [--existing-tags <list>]");
    println!("  tauri-config --version <label>");
    println!("  smoke <folder> [--version <label> --channel <stable|preview>]");
    println!("  verify-zip <zip> [--version <label> --channel <stable|preview>]");
    println!("  build-portable [--label <label>] [--win-only]");
}

/// Strictly parsed xtask arguments. Unknown options, extra
/// positionals, and repeated options/flags are errors rather than
/// silently ignored: a mistyped invocation (extra folder, repeated
/// `--label`) must not run against the wrong target and report
/// success.
struct ParsedArgs {
    positionals: Vec<String>,
    options: HashMap<String, String>,
    flags: BTreeSet<String>,
}

impl ParsedArgs {
    fn required(&self, key: &str) -> Result<String> {
        self.optional(key)
            .with_context(|| format!("{key} is required"))
    }

    fn optional(&self, key: &str) -> Option<String> {
        self.options.get(key).cloned()
    }
}

fn parse_args(
    command: &str,
    args: &[String],
    value_options: &[&str],
    flag_options: &[&str],
    max_positionals: usize,
) -> Result<ParsedArgs> {
    let mut parsed = ParsedArgs {
        positionals: Vec::new(),
        options: HashMap::new(),
        flags: BTreeSet::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if value_options.contains(&arg.as_str()) {
            let value = args
                .get(index + 1)
                .filter(|value| !value.starts_with("--"))
                .with_context(|| format!("{arg} requires a value"))?;
            if parsed.options.insert(arg.clone(), value.clone()).is_some() {
                bail!("duplicate argument {arg} for {command}");
            }
            index += 2;
        } else if flag_options.contains(&arg.as_str()) {
            if !parsed.flags.insert(arg.clone()) {
                bail!("duplicate argument {arg} for {command}");
            }
            index += 1;
        } else if arg.starts_with('-') && arg.len() > 1 {
            bail!("unknown argument {arg} for {command}");
        } else {
            if parsed.positionals.len() >= max_positionals {
                bail!("unexpected argument {arg:?} for {command}");
            }
            parsed.positionals.push(arg.clone());
            index += 1;
        }
    }
    Ok(parsed)
}

fn version_re() -> Regex {
    Regex::new(r"^\d+\.\d+\.\d+(?:-beta\.\d+)?$").unwrap()
}

fn base_version_re() -> Regex {
    Regex::new(r"^\d+\.\d+\.\d+$").unwrap()
}

fn channel_from_label(label: &str) -> Result<&'static str> {
    if base_version_re().is_match(label) {
        return Ok("stable");
    }
    if version_re().is_match(label) && label.contains("-beta.") {
        return Ok("preview");
    }
    bail!("invalid release label {label:?}; expected x.y.z (stable) or x.y.z-beta.N (preview)")
}

fn compute_release_label(
    channel: &str,
    base: &str,
    tags: &[String],
) -> Result<(String, String, &'static str)> {
    if !base_version_re().is_match(base) {
        bail!("base version must be x.y.z, got {base:?}");
    }
    match channel {
        "beta" => {
            let prefix = format!("v{base}-beta.");
            let mut max_n = 0u64;
            for raw in tags {
                let name = raw.trim().trim_start_matches("refs/tags/");
                if let Some(rest) = name.strip_prefix(&prefix) {
                    if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                        let n: u64 = rest.parse()?;
                        max_n = max_n.max(n);
                    }
                }
            }
            let version = format!("{base}-beta.{}", max_n + 1);
            Ok((format!("v{version}"), version, "preview"))
        }
        "stable" => {
            let tag = format!("v{base}");
            if tags
                .iter()
                .any(|existing| existing.trim().trim_start_matches("refs/tags/") == tag)
            {
                bail!("stable tag {tag} already exists; bump Cargo.toml version before releasing stable");
            }
            Ok((tag, base.to_owned(), "stable"))
        }
        other => bail!("channel must be 'beta' or 'stable', got {other:?}"),
    }
}

fn tauri_config_override(label: &str, channel: &str) -> String {
    if channel == "preview" {
        serde_json::json!({
            "productName": "Vela Preview",
            "version": label,
            "identifier": "dev.vela.desktop.preview",
            "app": {
                "windows": [
                    {
                        "label": "main",
                        "title": "Vela Preview",
                        "width": 1280,
                        "height": 820,
                        "minWidth": 840,
                        "minHeight": 540,
                        "resizable": true,
                        "center": true,
                        "decorations": false,
                        "shadow": true
                    }
                ]
            }
        })
        .to_string()
    } else {
        serde_json::json!({ "version": label }).to_string()
    }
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

fn relative_slash(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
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

/// IPC command names and argument keys are plain strings on the
/// frontend and plain identifiers on the desktop side, so renaming
/// either side alone used to pass typecheck, vitest, cargo and the
/// ade-browser mock (which answers by the old name) and only fail at
/// runtime with "command not found" (issue #148). This check compares
/// the three declarations that must agree:
///
/// - the operation catalog (`crates/vela-core/src/operations.rs`),
///   which generates most desktop commands, plus the explicit
///   `#[tauri::command]` functions registered in
///   `apps/desktop/src/commands.rs`;
/// - every literal `invoke('vela_...', { ... })` in `apps/web/src`,
///   including argument keys against the Rust parameter names under
///   Tauri's camelCase convention (`run_id` is sent as `runId`);
///   `Option<...>` parameters may be omitted, required ones may not,
///   and unknown keys are rejected; a required argument only counts
///   as sent when every branch of a conditional spread provides it
///   (issue #329), so `...(cond ? { task } : {})` does not satisfy
///   a required `task`; member calls (`core.invoke(...)`,
///   `core?.['invoke'](...)`), import aliases
///   (`import { invoke as call }`), namespace imports, dynamic
///   import / `require` destructuring and local alias assignments
///   (`const call = invoke`) are checked the same way, while forms
///   the text scanner cannot follow (passing, storing, returning or
///   exporting `invoke` itself, `invoke.call` / `.apply` / `.bind`,
///   dynamic computed access on the Tauri namespace) are rejected
///   instead of skipped (issue #330);
/// - the command names the ade-browser fixture mocks, which must all
///   still exist on the desktop side.
///
/// Handler commands the frontend no longer calls directly (the
/// snapshot command superseded their wrappers in issue #93) are
/// listed in `IPC_RETAINED_COMMANDS`. The list is a ratchet: a newly
/// uncalled command fails until it is listed with the others, and a
/// listed command that gains a caller or is removed fails until the
/// entry is deleted.
const IPC_RETAINED_COMMANDS: &[&str] = &[
    "vela_environment",
    "vela_mcp_servers",
    "vela_mcp_templates",
    "vela_repositories",
    "vela_tasks",
];

/// (camelCase argument name, may be omitted because it is `Option`).
type IpcParams = Vec<(String, bool)>;

/// Argument keys of an invoke object or spread expression:
/// (keys it can contribute, keys it always contributes). Unknown-key
/// and duplicate checks use the first list, so a misspelled key in
/// any conditional branch is caught; the required-argument check
/// uses the second, so a key that only some branches provide does
/// not satisfy a required parameter (issue #329).
type IpcKeys = (Vec<String>, Vec<String>);

fn check_ipc_contract() -> Result<()> {
    let root = workspace_root()?;
    let read = |relative: &str| -> Result<String> {
        let path = root.join(relative);
        fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    };
    let mut frontend = collect_all_frontend_sources(&root)?;
    frontend.sort();
    let commands = check_ipc_contract_texts(
        &read("crates/vela-core/src/operations.rs")?,
        &read("apps/desktop/src/commands.rs")?,
        &read("apps/desktop/src/github_checks.rs")?,
        &frontend,
        &read("apps/web/tests/ade-browser.cjs")?,
        IPC_RETAINED_COMMANDS,
    )?;
    println!("ipc contract check passed ({commands} desktop commands)");
    Ok(())
}

/// Source extensions the IPC contract scanner reads. Every
/// JavaScript/TypeScript flavour a bundler would happily ship is
/// covered, case-insensitively, so renaming a file to `.js` or
/// `.mts` cannot move its invokes out of the check (issue #330).
const FRONTEND_SOURCE_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"];

/// Extensions that cannot issue an invoke: styles, data and binary
/// assets. Anything else under `apps/web/src` is read and rejected
/// when it contains an invoke call shape, instead of being skipped
/// silently (issue #330).
const FRONTEND_IGNORED_EXTENSIONS: &[&str] = &[
    "css", "scss", "sass", "less", "json", "jsonc", "png", "jpg", "jpeg", "gif", "svg", "ico",
    "webp", "avif", "bmp", "woff", "woff2", "ttf", "otf", "eot", "mp3", "wav", "ogg", "mp4",
    "webm", "mov", "pdf", "zip", "gz", "wasm", "map",
];

fn frontend_extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, extension)) => extension.to_ascii_lowercase(),
        None => String::new(),
    }
}

fn is_frontend_test_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains(".test.") || lower.contains(".spec.")
}

/// Whether `name` is a shipped frontend source the IPC contract
/// scanner must read. Test files may quote command names in
/// fixtures and error strings; only shipped sources issue real
/// invokes.
fn is_frontend_source_file(name: &str) -> bool {
    !is_frontend_test_file(name)
        && FRONTEND_SOURCE_EXTENSIONS.contains(&frontend_extension(name).as_str())
}

fn is_frontend_ignored_file(name: &str) -> bool {
    is_frontend_test_file(name)
        || FRONTEND_IGNORED_EXTENSIONS.contains(&frontend_extension(name).as_str())
}

fn collect_frontend_sources(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, String)>,
) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("read {}", dir.display()))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<_>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_frontend_sources(root, &path, out)?;
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if is_frontend_source_file(&name) {
            let label = relative_slash(root, &path);
            let text =
                fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
            out.push((label, text));
        } else if !is_frontend_ignored_file(&name) {
            // An uncovered extension (`.vue`, `.html`, no extension,
            // ...) must not become a hiding place for invokes: if
            // the file contains an invoke call shape, fail loudly
            // instead of skipping it (issue #330).
            let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
            let text = String::from_utf8_lossy(&bytes);
            if contains_invoke_call_shape(&text) {
                bail!(
                    "ipc contract: {} contains an invoke call but its extension \
                     is not scanned; rename it to one of {} or remove the call",
                    relative_slash(root, &path),
                    FRONTEND_SOURCE_EXTENSIONS
                        .iter()
                        .map(|extension| format!(".{extension}"))
                        .collect::<Vec<_>>()
                        .join("/")
                );
            }
        }
    }
    Ok(())
}

/// `<script>` tags in an HTML entry page as (src attribute, inline
/// body). A script with a `src` attribute normally ignores its
/// inline body, but the body is still scanned fail-closed: an
/// inline module script is shipped code exactly like a file under
/// `apps/web/src` (issue #330).
fn script_tags(html: &str) -> Vec<(Option<String>, String)> {
    let lower = html.to_ascii_lowercase();
    let mut scripts = Vec::new();
    let mut cursor = 0usize;
    while let Some(offset) = lower[cursor..].find("<script") {
        let tag_start = cursor + offset;
        // The tag name must end here (`<scriptx>` is another tag).
        let after_name = tag_start + "<script".len();
        if lower[after_name..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        {
            cursor = after_name;
            continue;
        }
        // End of the opening tag, respecting quoted attributes.
        let bytes = html.as_bytes();
        let mut index = after_name;
        let mut quote: Option<u8> = None;
        while index < bytes.len() {
            match quote {
                Some(active) if bytes[index] == active => quote = None,
                Some(_) => {}
                None if matches!(bytes[index], b'\'' | b'"') => quote = Some(bytes[index]),
                None if bytes[index] == b'>' => break,
                None => {}
            }
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let body_start = index + 1;
        // An unclosed script still loads its `src`; scan to EOF
        // instead of skipping the tag entirely.
        let body_end = lower[body_start..]
            .find("</script")
            .map(|close_offset| body_start + close_offset)
            .unwrap_or(html.len());
        let body = &html[body_start..body_end];
        // `src` attribute of the opening tag, quoted or bare.
        // A `src=` inside another attribute's quoted value
        // (`data-x="src=/src/main.tsx "`) is not the attribute
        // the browser uses, so quoted regions are skipped.
        let tag = &lower[after_name..index];
        let mut src = None;
        let mut search = 0usize;
        while let Some(offset) = tag[search..].find("src") {
            let at = search + offset;
            let mut quote: Option<u8> = None;
            for byte in tag[..at].bytes() {
                match quote {
                    Some(active) if byte == active => quote = None,
                    Some(_) => {}
                    None if matches!(byte, b'\'' | b'"') => quote = Some(byte),
                    None => {}
                }
            }
            if quote.is_some() {
                search = at + 3;
                continue;
            }
            let boundary = at == 0
                || !tag.as_bytes()[at - 1].is_ascii_alphanumeric()
                    && !matches!(tag.as_bytes()[at - 1], b'-' | b'_');
            let rest = tag[at + 3..].trim_start();
            if boundary && rest.starts_with('=') {
                let value = rest[1..].trim_start();
                let value_start = index - value.len();
                src = Some(match value.as_bytes().first() {
                    Some(quote @ (b'\'' | b'"')) => {
                        let inner = &html[value_start + 1..index];
                        match inner.find(*quote as char) {
                            Some(end) => inner[..end].to_string(),
                            None => inner.to_string(),
                        }
                    }
                    _ => value
                        .split(|ch: char| ch.is_whitespace() || ch == '>')
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                });
                break;
            }
            search = at + 3;
        }
        scripts.push((src, body.to_string()));
        cursor = body_end;
    }
    scripts
}

/// A `<script src>` in `apps/web/index.html` must resolve to a
/// scanned source under `apps/web/src` (already collected from
/// there); an escaping or external script would ship code the IPC
/// contract scanner never reads (issue #330).
fn check_script_src(src: &str) -> Result<()> {
    let src = src.trim();
    let lower = src.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("//")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
    {
        bail!(
            "ipc contract: index.html loads external script '{src}', which the \
             scanner cannot read; ship it under apps/web/src"
        );
    }
    let path = src
        .split(['?', '#'])
        .next()
        .unwrap_or(src)
        .replace('\\', "/")
        .replace("%2e", ".")
        .replace("%2E", ".")
        .replace("%2f", "/")
        .replace("%2F", "/")
        .replace("%5c", "/")
        .replace("%5C", "/");
    let mut resolved: Vec<String> = if let Some(rest) = path.strip_prefix("@/") {
        let mut base = vec!["apps".to_string(), "web".to_string(), "src".to_string()];
        base.extend(rest.split('/').map(str::to_string));
        base
    } else if let Some(rest) = path.strip_prefix('/') {
        let mut base = vec!["apps".to_string(), "web".to_string()];
        base.extend(rest.split('/').map(str::to_string));
        base
    } else {
        // Relative to apps/web, where index.html lives.
        let mut base = vec!["apps".to_string(), "web".to_string()];
        base.extend(path.split('/').map(str::to_string));
        base
    };
    let mut normalized: Vec<String> = Vec::new();
    for segment in resolved.drain(..) {
        match segment.as_str() {
            "" | "." => {}
            ".." => {
                if normalized.last().is_some_and(|last| last != "..") {
                    normalized.pop();
                } else {
                    normalized.push(segment);
                }
            }
            _ => normalized.push(segment),
        }
    }
    let inside_src = normalized.len() > 3
        && normalized[0] == "apps"
        && normalized[1] == "web"
        && normalized[2] == "src";
    if !inside_src {
        bail!(
            "ipc contract: index.html script src '{src}' resolves outside \
             apps/web/src, where the scanner does not read; move it under \
             apps/web/src"
        );
    }
    let name = normalized.last().cloned().unwrap_or_default();
    if !is_frontend_source_file(&name) {
        bail!(
            "ipc contract: index.html script src '{src}' is not a scanned \
             frontend source; point it at a source file under apps/web/src"
        );
    }
    Ok(())
}

/// Every shipped frontend source the IPC contract scanner reads:
/// the files under `apps/web/src` plus inline scripts in the
/// `apps/web/index.html` entry page, which Vite ships just the
/// same (issue #330).
fn collect_all_frontend_sources(root: &Path) -> Result<Vec<(String, String)>> {
    let mut frontend = Vec::new();
    collect_frontend_sources(root, &root.join("apps/web/src"), &mut frontend)?;
    let index_path = root.join("apps/web/index.html");
    let index_html = fs::read_to_string(&index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    for (src, script) in script_tags(&index_html) {
        if let Some(src) = &src {
            check_script_src(src)?;
        }
        if !script.trim().is_empty() {
            frontend.push(("apps/web/index.html (inline script)".to_string(), script));
        }
    }
    Ok(frontend)
}

fn check_ipc_contract_texts(
    catalog: &str,
    commands_rs: &str,
    github_rs: &str,
    frontend: &[(String, String)],
    mock: &str,
    retained: &[&str],
) -> Result<usize> {
    let mut handler = parse_catalog_commands(catalog)?;
    let explicit = parse_explicit_commands(commands_rs, github_rs)?;
    for (name, params) in &explicit {
        if handler.insert(name.clone(), params.clone()).is_some() {
            bail!("ipc contract: {name} is declared both in the catalog and explicitly");
        }
    }
    let mut errors: Vec<String> = Vec::new();
    let registered = parse_registered_explicit(commands_rs);
    for name in explicit.keys() {
        if !registered.contains(name) {
            errors.push(format!(
                "{name} is a #[tauri::command] but is not in the generate_handler list"
            ));
        }
    }
    for name in &registered {
        if !explicit.contains_key(name) {
            errors.push(format!(
                "{name} is in the generate_handler list but has no #[tauri::command] function"
            ));
        }
    }

    let mut invoked: BTreeSet<String> = BTreeSet::new();
    for (source, text) in frontend {
        for (name, (possible, guaranteed)) in parse_frontend_invokes(source, text)? {
            invoked.insert(name.clone());
            let Some(params) = handler.get(&name) else {
                errors.push(format!(
                    "{source}: invoke('{name}') has no matching desktop command"
                ));
                continue;
            };
            let sent: BTreeSet<&str> = possible.iter().map(String::as_str).collect();
            if sent.len() != possible.len() {
                errors.push(format!(
                    "{source}: invoke('{name}') sends a duplicate argument"
                ));
            }
            for key in &possible {
                if !params.iter().any(|(param, _)| param == key) {
                    errors.push(format!(
                        "{source}: invoke('{name}') sends unknown argument '{key}'"
                    ));
                }
            }
            let always: BTreeSet<&str> = guaranteed.iter().map(String::as_str).collect();
            for (param, optional) in params {
                if !optional && !always.contains(param.as_str()) {
                    if sent.contains(param.as_str()) {
                        errors.push(format!(
                            "{source}: invoke('{name}') only sends required \
                             argument '{param}' conditionally"
                        ));
                    } else {
                        errors.push(format!(
                            "{source}: invoke('{name}') omits required argument '{param}'"
                        ));
                    }
                }
            }
        }
    }

    let uncalled: BTreeSet<&str> = handler
        .keys()
        .map(String::as_str)
        .filter(|name| !invoked.contains(*name))
        .collect();
    let retained: BTreeSet<&str> = retained.iter().copied().collect();
    for name in uncalled.difference(&retained) {
        errors.push(format!(
            "{name} is registered but never invoked from apps/web/src; \
             call it, remove it, or list it in IPC_RETAINED_COMMANDS"
        ));
    }
    for name in retained.difference(&uncalled) {
        errors.push(format!(
            "IPC_RETAINED_COMMANDS lists {name}, but it is invoked or no longer \
             registered; remove the stale entry"
        ));
    }

    for name in parse_mock_command_names(mock) {
        if !handler.contains_key(&name) {
            errors.push(format!(
                "apps/web/tests/ade-browser.cjs mocks {name}, which is not a desktop command"
            ));
        }
    }

    if errors.is_empty() {
        Ok(handler.len())
    } else {
        bail!("ipc contract drift:\n  {}", errors.join("\n  "))
    }
}

/// Inner text of the bracket pair opening at `start`, plus the index
/// just past the closing bracket. Quoted strings are skipped so
/// brackets inside them do not count.
fn balanced_inner(text: &str, start: usize, open: u8, close: u8) -> Option<(&str, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&open) {
        return None;
    }
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(active) => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == active {
                    quote = None;
                }
            }
            None => {
                if byte == b'\'' || byte == b'"' || byte == b'`' {
                    quote = Some(byte);
                } else if byte == open {
                    depth += 1;
                } else if byte == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((&text[start + 1..index], index + 1));
                    }
                }
            }
        }
        index += 1;
    }
    None
}

/// Split on commas that are not nested in brackets or strings.
fn split_top_level(text: &str) -> Vec<String> {
    split_top_level_spans(text)
        .into_iter()
        .map(|(start, end)| text[start..end].to_string())
        .collect()
}

/// Byte spans of the top-level comma-separated segments of `text`.
fn split_top_level_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(active) => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == active {
                    quote = None;
                }
            }
            None => match byte {
                b'\'' | b'"' | b'`' => quote = Some(byte),
                // `=>` in catalog entries and arrow values is not a
                // generic bracket.
                b'=' if bytes.get(index + 1) == Some(&b'>') => index += 1,
                b'(' | b'[' | b'{' | b'<' => depth += 1,
                b')' | b']' | b'}' | b'>' => depth -= 1,
                b',' if depth == 0 => {
                    parts.push((start, index));
                    start = index + 1;
                }
                _ => {}
            },
        }
        index += 1;
    }
    parts.push((start, text.len()));
    parts
}

fn camel_case(snake: &str) -> String {
    let mut camel = String::new();
    let mut upper = false;
    for ch in snake.chars() {
        if ch == '_' {
            upper = true;
        } else if upper {
            camel.extend(ch.to_uppercase());
            upper = false;
        } else {
            camel.push(ch);
        }
    }
    camel
}

/// Rust parameter list to frontend argument names. In catalog entries
/// each argument is `name: EndpointType => OwnedType`, and the owned
/// type is what crosses IPC; in explicit commands it is `name: Type`.
fn parse_ipc_params(text: &str, catalog_style: bool) -> IpcParams {
    let mut params = Vec::new();
    for segment in split_top_level(text) {
        let segment = segment.trim();
        let Some((name, rest)) = segment.split_once(':') else {
            continue;
        };
        let name = name.trim().strip_prefix("mut ").unwrap_or(name.trim());
        if name.is_empty() || name == "app" {
            continue;
        }
        let transported = if catalog_style {
            rest.split("=>").nth(1).unwrap_or(rest)
        } else {
            rest
        };
        let optional = transported.trim_start().starts_with("Option<");
        params.push((camel_case(name), optional));
    }
    params
}

fn parse_catalog_commands(text: &str) -> Result<HashMap<String, IpcParams>> {
    let mut commands = HashMap::new();
    let mut rest = text;
    while let Some(at) = rest.find("[vela_") {
        rest = &rest[at + 1..];
        let Some(end) = rest.find(']') else { break };
        let name = &rest[..end];
        if !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            continue;
        }
        let after = rest[end + 1..].trim_start();
        // Method name, then its parameter list.
        let method_len = after
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .unwrap_or(after.len());
        let params_at = after[method_len..].trim_start();
        let Some((params, _)) = balanced_inner(params_at, 0, b'(', b')') else {
            bail!("ipc contract: cannot parse catalog entry for {name}");
        };
        if commands
            .insert(name.to_string(), parse_ipc_params(params, true))
            .is_some()
        {
            bail!("ipc contract: {name} is declared twice in the operation catalog");
        }
        rest = &rest[end + 1..];
    }
    Ok(commands)
}

fn parse_explicit_commands(
    commands_rs: &str,
    github_rs: &str,
) -> Result<HashMap<String, IpcParams>> {
    let mut commands = HashMap::new();
    for text in [commands_rs, github_rs] {
        let mut rest = text;
        while let Some(at) = rest.find("#[tauri::command]") {
            rest = &rest[at + "#[tauri::command]".len()..];
            let Some(fn_at) = rest.find("fn ") else { break };
            let after = rest[fn_at + 3..].trim_start();
            // The macro templates in commands.rs declare
            // `fn $name(...)` / `fn $command(...)`; the real
            // generated commands come from the catalog.
            if after.starts_with('$') {
                continue;
            }
            let name_len = after
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .unwrap_or(after.len());
            let name = &after[..name_len];
            if !name.starts_with("vela_") {
                bail!(
                    "ipc contract: #[tauri::command] {name} does not follow the \
                     vela_ naming the checker understands"
                );
            }
            let params_at = after[name_len..].trim_start();
            let Some((params, _)) = balanced_inner(params_at, 0, b'(', b')') else {
                bail!("ipc contract: cannot parse parameters of {name}");
            };
            if commands
                .insert(name.to_string(), parse_ipc_params(params, false))
                .is_some()
            {
                bail!("ipc contract: {name} is declared twice as a desktop command");
            }
            rest = after;
        }
    }
    Ok(commands)
}

fn parse_registered_explicit(commands_rs: &str) -> BTreeSet<String> {
    let mut registered = BTreeSet::new();
    let Some(at) = commands_rs.find("generate_handler![") else {
        return registered;
    };
    let open = at + "generate_handler!".len();
    let Some((inner, _)) = balanced_inner(commands_rs, open, b'[', b']') else {
        return registered;
    };
    for line in inner.lines() {
        let entry = line.trim().trim_end_matches(',');
        let entry = entry.strip_prefix("github_checks::").unwrap_or(entry);
        if entry.starts_with("vela_")
            && entry
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            registered.insert(entry.to_string());
        }
    }
    registered
}

/// Frontend source with comments, string/template contents and
/// regex literals blanked to spaces (newlines and delimiters kept,
/// byte length unchanged), plus the value of every plain string or
/// interpolation-free template literal. The invoke scanner works on
/// the masked text so `invoke('vela_gone')` quoted in a string or
/// comment is not mistaken for a call, and reads command names and
/// module specifiers back from the literal table (issue #330).
/// (start, end, value) of a plain string/template literal.
type FrontendLiteral = (usize, usize, String);

struct MaskedFrontend {
    masked: String,
    literals: Vec<FrontendLiteral>,
}

impl MaskedFrontend {
    fn literal_at(&self, start: usize) -> Option<&FrontendLiteral> {
        self.literals.iter().find(|(at, _, _)| *at == start)
    }
}

fn blank_range(out: &mut [u8], from: usize, to: usize) {
    let end = to.min(out.len());
    for byte in &mut out[from..end] {
        if *byte != b'\n' && *byte != b'\r' {
            *byte = b' ';
        }
    }
}

/// Value of a string/template literal body with escapes resolved, so
/// `'inv\x6fke'` and `'invoke'` compare equal.
fn unescape_literal(raw: &str) -> String {
    let mut value = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            value.push(ch);
            continue;
        }
        match chars.next() {
            None => value.push('\\'),
            Some('n') => value.push('\n'),
            Some('r') => value.push('\r'),
            Some('t') => value.push('\t'),
            Some('b') => value.push('\u{8}'),
            Some('f') => value.push('\u{c}'),
            Some('v') => value.push('\u{b}'),
            Some('0') => value.push('\0'),
            Some('\n') => {}
            Some('\r') => {
                if chars.as_str().starts_with('\n') {
                    chars.next();
                }
            }
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(decoded) => value.push(decoded),
                    None => {
                        value.push('x');
                        value.push_str(&hex);
                    }
                }
            }
            Some('u') => {
                let mut rest = chars.as_str();
                let decoded = if let Some(braced) = rest.strip_prefix('{') {
                    braced.split_once('}').and_then(|(hex, tail)| {
                        rest = tail;
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    })
                } else {
                    let hex: String = rest.chars().take(4).collect();
                    let parsed = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32);
                    if parsed.is_some() {
                        rest = &rest[hex.len()..];
                    }
                    parsed
                };
                match decoded {
                    Some(decoded) => {
                        value.push(decoded);
                        chars = rest.chars();
                    }
                    None => value.push('u'),
                }
            }
            Some(other) => value.push(other),
        }
    }
    value
}

const FRONTEND_KEYWORDS: &[&str] = &[
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "of",
    "return",
    "switch",
    "throw",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "yield",
];

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
}

fn is_ident_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

fn frontend_identifiers(masked: &str) -> Vec<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut identifiers = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if is_ident_start(bytes[index]) && (index == 0 || !is_ident_char(bytes[index - 1])) {
            let start = index;
            while index < bytes.len() && is_ident_char(bytes[index]) {
                index += 1;
            }
            identifiers.push((start, index));
        } else {
            index += 1;
        }
    }
    identifiers
}

fn skip_ws(masked: &str, mut at: usize) -> usize {
    let bytes = masked.as_bytes();
    while at < bytes.len() && bytes[at].is_ascii_whitespace() {
        at += 1;
    }
    at
}

fn next_significant(masked: &str, at: usize) -> Option<usize> {
    let at = skip_ws(masked, at);
    (at < masked.len()).then_some(at)
}

fn prev_significant(masked: &str, at: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let mut index = at;
    while index > 0 {
        index -= 1;
        if !bytes[index].is_ascii_whitespace() {
            return Some(index);
        }
    }
    None
}

/// Identifier immediately before `at` (only whitespace between).
fn prev_word(masked: &str, at: usize) -> Option<(usize, usize)> {
    let end = prev_significant(masked, at)? + 1;
    let bytes = masked.as_bytes();
    if !is_ident_char(bytes[end - 1]) {
        return None;
    }
    let mut start = end;
    while start > 0 && is_ident_char(bytes[start - 1]) {
        start -= 1;
    }
    is_ident_start(bytes[start]).then_some((start, end))
}

/// Identifier immediately at or after `at` (only whitespace before).
fn next_word(masked: &str, at: usize) -> Option<(usize, usize)> {
    let start = next_significant(masked, at)?;
    let bytes = masked.as_bytes();
    if !is_ident_start(bytes[start]) {
        return None;
    }
    let mut end = start;
    while end < bytes.len() && is_ident_char(bytes[end]) {
        end += 1;
    }
    Some((start, end))
}

fn word_is(masked: &str, span: Option<(usize, usize)>, word: &str) -> bool {
    span.is_some_and(|(start, end)| &masked[start..end] == word)
}

/// Whether a `/` at `at` can start a regex literal rather than a
/// division, from the previous significant token. `<` is excluded
/// so JSX closing tags (`</div>`) are never read as regexes.
fn regex_allowed(text: &str, at: usize) -> bool {
    // A block comment between the previous token and this slash
    // (`total /* bytes */ / count`) is not itself a token: judge
    // by what precedes the comment, or the division slash is read
    // as a regex opener and swallows the rest of the line.
    let mut at = at;
    loop {
        let Some(prev) = prev_significant(text, at) else {
            return true;
        };
        // Byte comparison, not a slice: `prev` can be the last
        // byte of a multi-byte character (JSX text), where
        // `prev - 1` is not a char boundary.
        if prev >= 1 && text.as_bytes()[prev] == b'/' && text.as_bytes()[prev - 1] == b'*' {
            if let Some(open) = text[..prev - 1].rfind("/*") {
                at = open;
                continue;
            }
        }
        // A line comment between the previous token and this
        // slash (`total // return` then `/ count` on the next
        // line): judge by what precedes the comment, not by a
        // keyword inside it. Only when the comment line carries
        // no quote before the `//`, so a string containing `//`
        // is not mistaken for a comment.
        let line_start = text[..prev].rfind('\n').map(|index| index + 1).unwrap_or(0);
        if let Some(comment) = text[line_start..prev].find("//") {
            let comment = line_start + comment;
            if !text[line_start..comment].contains(['\'', '"', '`'])
                && text[comment..at].contains('\n')
            {
                at = comment;
                continue;
            }
        }
        break;
    }
    let Some(prev) = prev_significant(text, at) else {
        return true;
    };
    let byte = text.as_bytes()[prev];
    if is_ident_char(byte) {
        // A keyword used as a property name (`obj.return / count`)
        // is a value, so the slash divides.
        if let Some((word_start, _)) = prev_word(text, at) {
            // The dot may sit before a block comment
            // (`obj./*c*/return / count`).
            let mut before = word_start;
            loop {
                let Some(prev) = prev_significant(text, before) else {
                    break;
                };
                if prev >= 1 && text.as_bytes()[prev] == b'/' && text.as_bytes()[prev - 1] == b'*' {
                    if let Some(open) = text[..prev - 1].rfind("/*") {
                        before = open;
                        continue;
                    }
                }
                if text.as_bytes()[prev] == b'.' {
                    return false;
                }
                break;
            }
        }
        return prev_word(text, at).is_some_and(|(start, end)| {
            matches!(
                &text[start..end],
                "return"
                    | "typeof"
                    | "case"
                    | "delete"
                    | "void"
                    | "in"
                    | "of"
                    | "instanceof"
                    | "new"
                    | "yield"
                    | "await"
                    | "else"
                    | "do"
                    | "throw"
            )
        });
    }
    if matches!(byte, b')' | b']' | b'}' | b'\'' | b'"' | b'`' | b'<') {
        return false;
    }
    if (byte == b'+' || byte == b'-') && prev > 0 && text.as_bytes()[prev - 1] == byte {
        return false;
    }
    true
}

/// Closing slash index and end of flags for a regex literal opening
/// at `at`, when it closes on the same line.
fn scan_regex(text: &str, at: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut index = at + 1;
    let mut in_class = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\n' => return None,
            b'\\' => index += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => {
                let mut end = index + 1;
                while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                    end += 1;
                }
                return Some((index, end));
            }
            _ => {}
        }
        index += 1;
    }
    None
}

enum MaskFrame {
    Template { start: usize, interpolated: bool },
    Interpolation { braces: usize },
}

/// Whether the quote at `at` sits in JSX text rather than opening
/// a string: after a JSX tag close (`<p>'hi {invoke(...)}</p>`,
/// `<p>say "hi" ...`) the quote is prose punctuation, and reading
/// it as a string opener would blank the real call inside the
/// following expression container. A comparison (`a > 'x'`), an
/// attribute value (`title='hi'`) or a string inside an expression
/// container (`{'hi'}`) is not JSX text.
fn quote_is_jsx_text(text: &str, at: usize) -> bool {
    let bytes = text.as_bytes();
    // Nearest tag close before the quote, with no statement
    // punctuation between it and the quote outside balanced
    // expression containers.
    let mut close = None;
    let mut index = at;
    let mut braces = 0i32;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b'}' => braces += 1,
            b'{' => {
                if braces == 0 {
                    return false;
                }
                braces -= 1;
            }
            b'>' if braces == 0 => {
                close = Some(index);
                break;
            }
            // `;` is ordinary JSX prose punctuation
            // (`<p>hi; 'x {...}'</p>`); a statement boundary
            // still stops the scan through `=`/`(`/`)` and the
            // tag check below.
            b'=' | b'(' | b')' | b'[' | b']' | b'<' if braces == 0 => return false,
            _ => {}
        }
    }
    let Some(close) = close else {
        return false;
    };
    // The `>` must close a tag: a `<` before it on the same
    // statement with only a tag name / attributes between, and no
    // comparison operand directly before the `>`.
    let mut open = None;
    let mut index = close;
    let mut braces = 0i32;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            // Attribute expression containers
            // (`<div data-x={1}>'hi {...}'</div>`) are balanced
            // inside the tag.
            b'}' => braces += 1,
            b'{' => {
                if braces == 0 {
                    return false;
                }
                braces -= 1;
            }
            b'<' if braces == 0 => {
                open = Some(index);
                break;
            }
            b';' | b'(' | b')' if braces == 0 => return false,
            _ => {}
        }
    }
    let Some(open) = open else {
        return false;
    };
    // `<p>`, `</p>`, `<div className="x">`: after `<` (and an
    // optional `/`) comes a tag name; a comparison `a < b > 'x'`
    // has whitespace and a plain operand instead.
    let mut cursor = open + 1;
    if bytes.get(cursor) == Some(&b'/') {
        cursor += 1;
    }
    // A fragment (`<>'hi {...}'</>`) has no tag name.
    cursor == close || (cursor < close && is_ident_start(bytes[cursor]))
}

fn mask_frontend_code(text: &str) -> MaskedFrontend {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut literals = Vec::new();
    let mut stack: Vec<MaskFrame> = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if matches!(stack.last(), Some(MaskFrame::Template { .. })) {
            match bytes[index] {
                b'\\' => {
                    blank_range(&mut out, index, index + 2);
                    index += 2;
                }
                b'`' => {
                    if let Some(MaskFrame::Template {
                        start,
                        interpolated: false,
                    }) = stack.pop()
                    {
                        literals.push((
                            start,
                            index + 1,
                            unescape_literal(&text[start + 1..index]),
                        ));
                    }
                    index += 1;
                }
                b'$' if bytes.get(index + 1) == Some(&b'{') => {
                    if let Some(MaskFrame::Template { interpolated, .. }) = stack.last_mut() {
                        *interpolated = true;
                    }
                    stack.push(MaskFrame::Interpolation { braces: 1 });
                    index += 2;
                }
                _ => {
                    blank_range(&mut out, index, index + 1);
                    index += 1;
                }
            }
            continue;
        }
        match bytes[index] {
            b'{' if matches!(stack.last(), Some(MaskFrame::Interpolation { .. })) => {
                if let Some(MaskFrame::Interpolation { braces }) = stack.last_mut() {
                    *braces += 1;
                }
                index += 1;
            }
            b'}' if matches!(stack.last(), Some(MaskFrame::Interpolation { .. })) => {
                if let Some(MaskFrame::Interpolation { braces }) = stack.last_mut() {
                    *braces -= 1;
                    if *braces == 0 {
                        stack.pop();
                    }
                }
                index += 1;
            }
            // A `//` right after `:` is a URL in JSX text, not a
            // comment; real comments there have whitespace before.
            b'/' if bytes.get(index + 1) == Some(&b'/')
                && (index == 0 || bytes[index - 1] != b':') =>
            {
                let mut end = index;
                while end < bytes.len() && bytes[end] != b'\n' {
                    end += 1;
                }
                blank_range(&mut out, index, end);
                index = end;
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                let mut end = index + 2;
                while end + 1 < bytes.len() && !(bytes[end] == b'*' && bytes[end + 1] == b'/') {
                    end += 1;
                }
                let end = (end + 2).min(bytes.len());
                blank_range(&mut out, index, end);
                index = end;
            }
            b'\'' | b'"' => {
                let quote = bytes[index];
                // An apostrophe inside a JSX text word ("don't") is
                // not a string opener; a real string after a keyword
                // (`return'x'`) still is.
                let apostrophe = quote == b'\''
                    && index > 0
                    && is_ident_char(bytes[index - 1])
                    && !prev_word(text, index)
                        .is_some_and(|(start, end)| FRONTEND_KEYWORDS.contains(&&text[start..end]));
                if apostrophe || quote_is_jsx_text(text, index) {
                    index += 1;
                    continue;
                }
                let mut end = index + 1;
                let mut closed = false;
                while end < bytes.len() && bytes[end] != b'\n' {
                    if bytes[end] == b'\\' {
                        end += 1;
                    } else if bytes[end] == quote {
                        closed = true;
                        break;
                    }
                    end += 1;
                }
                if closed {
                    blank_range(&mut out, index + 1, end);
                    literals.push((index, end + 1, unescape_literal(&text[index + 1..end])));
                    index = end + 1;
                } else {
                    // Unterminated on this line: JSX text quoting,
                    // not a string; leave the text visible.
                    index += 1;
                }
            }
            b'`' => {
                stack.push(MaskFrame::Template {
                    start: index,
                    interpolated: false,
                });
                index += 1;
            }
            b'/' if regex_allowed(text, index) => {
                if let Some((close, end)) = scan_regex(text, index) {
                    blank_range(&mut out, index + 1, close);
                    blank_range(&mut out, close + 1, end);
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    MaskedFrontend {
        masked: String::from_utf8(out).unwrap_or_else(|_| text.to_string()),
        literals,
    }
}

fn is_tauri_core_module(module: &str) -> bool {
    module == "@tauri-apps/api/core"
        || module == "@tauri-apps/api/tauri"
        || module.starts_with("@tauri-apps/api/core/")
}

/// Whether `text` contains an invoke call shape or imports the
/// Tauri core module; used to reject invoke-bearing files whose
/// extension the scanner does not cover (issue #330).
fn contains_invoke_call_shape(text: &str) -> bool {
    let frontend = mask_frontend_code(text);
    if frontend.masked.contains("\\u") {
        return true;
    }
    if frontend
        .literals
        .iter()
        .any(|(_, _, value)| is_tauri_core_module(value))
    {
        return true;
    }
    let masked = &frontend.masked;
    for (start, end) in frontend_identifiers(masked) {
        if &masked[start..end] != "invoke" {
            continue;
        }
        let Some(next) = next_significant(masked, end) else {
            continue;
        };
        if matches!(masked.as_bytes()[next], b'(' | b'<') || masked[next..].starts_with("?.") {
            return true;
        }
    }
    frontend.literals.iter().any(|(start, end, value)| {
        value == "invoke"
            && prev_significant(masked, *start).is_some_and(|prev| masked.as_bytes()[prev] == b'[')
            && next_significant(masked, *end).is_some_and(|next| masked.as_bytes()[next] == b']')
    })
}

/// Names in one frontend file that can reach the Tauri `invoke`
/// function, discovered by text scanning (issue #330):
///
/// - `callees`: plain identifiers that are `invoke` or an alias of
///   it (import alias, destructuring, local assignment chain);
/// - `namespaces`: identifiers bound to the Tauri core module
///   (namespace/default import, `await import(...)`, `require(...)`);
/// - `member_props`: property names that hold `invoke`
///   (`invoke` itself, plus `{ call: invoke }` / `obj.call = invoke`);
/// - `namespace_props`: property names that hold the Tauri
///   namespace (`{ core }` / `{ api: core }` / `obj.core = core`);
/// - `containers`: local names carrying `invoke` or the namespace
///   inside a container (object/array/class assembled by literal,
///   member assignment, destructuring or a default parameter);
/// - `container_props`: property names holding such a container;
/// - `extracted`: names extracted from a container by array/for-of
///   destructuring or a member access, which may themselves be
///   `invoke`, so calling them is checked like a callee while
///   member access on them stays allowed;
/// - `allowed_spans`: occurrences that may mention a callee without
///   calling it (import clause, destructuring binding, pure alias
///   assignment right-hand side, `typeof`, parameter name);
/// - `clause_spans`: import/export clauses, skipped by the call
///   scan and checked through `exported_locals` instead;
/// - `errors`: forms found during discovery that must be rejected.
#[derive(Default)]
struct InvokeBindings {
    callees: BTreeSet<String>,
    namespaces: BTreeSet<String>,
    member_props: BTreeSet<String>,
    namespace_props: BTreeSet<String>,
    containers: BTreeSet<String>,
    container_props: BTreeSet<String>,
    extracted: BTreeSet<String>,
    /// Parameter names: an object handed in by a caller, so
    /// storing `invoke` on it escapes this file.
    params: BTreeSet<String>,
    /// Imported local names: shared objects owned by another
    /// module, likewise already escaped.
    imported_names: BTreeSet<String>,
    allowed_spans: Vec<(usize, usize)>,
    clause_spans: Vec<(usize, usize)>,
    exported_locals: Vec<String>,
    errors: Vec<String>,
}

impl InvokeBindings {
    fn allow(&mut self, span: (usize, usize)) {
        if !self.allowed_spans.contains(&span) {
            self.allowed_spans.push(span);
        }
    }

    fn is_allowed(&self, at: usize) -> bool {
        self.allowed_spans
            .iter()
            .any(|(start, end)| (*start..*end).contains(&at))
    }

    fn in_clause(&self, at: usize) -> bool {
        self.clause_spans
            .iter()
            .any(|(start, end)| (*start..*end).contains(&at))
    }
}

/// Matching close bracket index for the bracket opening at `start`
/// in masked text (string contents already blanked).
fn matching_bracket(masked: &str, start: usize, open: u8, close: u8) -> Option<usize> {
    balanced_inner(masked, start, open, close).map(|(_, after)| after - 1)
}

/// Trimmed span of `masked[start..end]`.
fn trimmed_span(masked: &str, start: usize, end: usize) -> (usize, usize) {
    let bytes = masked.as_bytes();
    let mut start = start;
    let mut end = end;
    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    (start, end)
}

/// End of the statement starting at `start`: the first top-level
/// `;`, or the end of the text.
fn statement_end(masked: &str, start: usize) -> usize {
    let bytes = masked.as_bytes();
    let mut depth = 0i32;
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth <= 0 => return index,
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

/// Parse one import/export specifier segment, returning
/// (original name, local name). Handles `invoke`, `invoke as call`,
/// `type invoke as call` and `'invoke' as call`.
fn parse_specifier(
    frontend: &MaskedFrontend,
    start: usize,
    end: usize,
) -> Option<(String, String)> {
    let masked = &frontend.masked;
    let (start, end) = trimmed_span(masked, start, end);
    if start >= end {
        return None;
    }
    if matches!(masked.as_bytes()[start], b'\'' | b'"') {
        let (_, literal_end, value) = frontend.literal_at(start)?;
        let alias = next_word(masked, *literal_end)
            .filter(|span| word_is(masked, Some(*span), "as"))
            .and_then(|(_, as_end)| next_word(masked, as_end))
            .map(|(alias_start, alias_end)| masked[alias_start..alias_end].to_string())
            .unwrap_or_else(|| value.clone());
        return Some((value.clone(), alias));
    }
    let words: Vec<(usize, usize)> = frontend_identifiers(&masked[start..end])
        .into_iter()
        .map(|(word_start, word_end)| (start + word_start, start + word_end))
        .collect();
    let mut words = words.as_slice();
    // `type invoke as call` is a type-only import of the name; a
    // value import literally named `type` keeps its `as`.
    if words.len() > 1
        && word_is(masked, Some(words[0]), "type")
        && !word_is(masked, Some(words[1]), "as")
    {
        words = &words[1..];
    }
    let (name_start, name_end) = *words.first()?;
    let name = masked[name_start..name_end].to_string();
    let alias = if words.len() >= 3 && word_is(masked, Some(words[1]), "as") {
        masked[words[2].0..words[2].1].to_string()
    } else {
        name.clone()
    };
    Some((name, alias))
}

/// Specifiers inside the brace group opening at `open`.
fn brace_specifiers(frontend: &MaskedFrontend, open: usize) -> Vec<(String, String)> {
    let masked = &frontend.masked;
    let Some(close) = matching_bracket(masked, open, b'{', b'}') else {
        return Vec::new();
    };
    split_top_level_spans(&masked[open + 1..close])
        .into_iter()
        .filter_map(|(start, end)| parse_specifier(frontend, open + 1 + start, open + 1 + end))
        .collect()
}

/// Record parameter-name occurrences in a parameter list span so a
/// parameter shadowing an alias name is not read as a bare
/// reference to the alias. Destructuring parameters are left to
/// the destructuring pass.
fn record_param_names(
    frontend: &MaskedFrontend,
    start: usize,
    end: usize,
    bindings: &mut InvokeBindings,
) {
    let masked = &frontend.masked;
    for (segment_start, segment_end) in split_top_level_spans(&masked[start..end]) {
        let (segment_start, segment_end) =
            trimmed_span(masked, start + segment_start, start + segment_end);
        if segment_start >= segment_end {
            continue;
        }
        if matches!(masked.as_bytes()[segment_start], b'{' | b'[') {
            // Destructuring parameter: its bound names are
            // caller-owned values like plain parameters.
            let close_byte = if masked.as_bytes()[segment_start] == b'{' {
                b'}'
            } else {
                b']'
            };
            if let Some(close) = matching_bracket(
                masked,
                segment_start,
                masked.as_bytes()[segment_start],
                close_byte,
            ) {
                let mut bound = Vec::new();
                collect_pattern_bindings(frontend, segment_start, close, &mut bound);
                bindings.params.extend(bound);
            }
            continue;
        }
        // Names and modifiers sit before the type annotation or
        // default value; identifiers after `:`/`=` are types or
        // values, not bindings.
        let mut limit = segment_end;
        let bytes = masked.as_bytes();
        let mut depth = 0i32;
        let mut index = segment_start;
        while index < segment_end {
            match bytes[index] {
                b'(' | b'[' | b'{' | b'<' => depth += 1,
                b')' | b']' | b'}' | b'>' => depth -= 1,
                b':' | b'=' if depth == 0 => {
                    limit = index;
                    break;
                }
                _ => {}
            }
            index += 1;
        }
        for (word_start, word_end) in frontend_identifiers(&masked[segment_start..limit]) {
            bindings.allow((segment_start + word_start, segment_start + word_end));
            bindings
                .params
                .insert(masked[segment_start + word_start..segment_start + word_end].to_string());
        }
    }
}

/// `import core = require('...')` after the `import` keyword
/// ending at `end`: (local name, clause end, is Tauri core).
fn import_equals_binding(frontend: &MaskedFrontend, end: usize) -> Option<(String, usize, bool)> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let (name_start, name_end) = next_word(masked, end)?;
    let equals = next_significant(masked, name_end).filter(|equals| bytes[*equals] == b'=')?;
    let (_, require_end) =
        next_word(masked, equals + 1).filter(|span| word_is(masked, Some(*span), "require"))?;
    let open = next_significant(masked, require_end).filter(|open| bytes[*open] == b'(')?;
    let literal = next_significant(masked, open + 1)?;
    let (_, literal_end, value) = frontend.literal_at(literal)?;
    Some((
        masked[name_start..name_end].to_string(),
        *literal_end,
        is_tauri_core_module(value),
    ))
}

/// Static discovery: import/export clauses, `typeof` expressions
/// and parameter names. Import aliases and namespaces found here
/// seed the fixpoint passes.
fn discover_static_bindings(frontend: &MaskedFrontend, bindings: &mut InvokeBindings) {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    for (start, end) in frontend_identifiers(masked) {
        let word = &masked[start..end];
        let member = prev_significant(masked, start).is_some_and(|prev| bytes[prev] == b'.');
        if member {
            continue;
        }
        match word {
            "import" => {
                let Some(next) = next_significant(masked, end) else {
                    continue;
                };
                if bytes[next] == b'(' || bytes[next] == b'.' {
                    continue;
                }
                if matches!(bytes[next], b'\'' | b'"') {
                    if let Some((_, literal_end, _)) = frontend.literal_at(next) {
                        bindings.clause_spans.push((start, *literal_end));
                    }
                    continue;
                }
                // `import core = require('@tauri-apps/api/core')`
                let import_equals = import_equals_binding(frontend, end);
                if let Some((name, literal_end, tauri)) = import_equals {
                    bindings.imported_names.insert(name.clone());
                    if tauri {
                        bindings.namespaces.insert(name);
                    }
                    bindings.clause_spans.push((start, literal_end));
                    continue;
                }
                // Find the `from` that introduces the module literal.
                let mut from = None;
                for (word_start, word_end) in frontend_identifiers(&masked[end..]) {
                    let (word_start, word_end) = (end + word_start, end + word_end);
                    if masked[end..word_start].contains(';') {
                        break;
                    }
                    if &masked[word_start..word_end] == "from"
                        && next_significant(masked, word_end)
                            .is_some_and(|next| matches!(bytes[next], b'\'' | b'"'))
                    {
                        from = Some((word_start, word_end));
                        break;
                    }
                }
                let Some((from_start, from_end)) = from else {
                    continue;
                };
                let Some(literal) = next_significant(masked, from_end) else {
                    continue;
                };
                let Some((_, literal_end, module)) = frontend.literal_at(literal) else {
                    continue;
                };
                let tauri = is_tauri_core_module(module);
                let clause = &masked[end..from_start];
                if let Some(open) = clause.find('{') {
                    for (name, alias) in brace_specifiers(frontend, end + open) {
                        bindings.imported_names.insert(alias.clone());
                        if name == "invoke" {
                            bindings.callees.insert(alias);
                        }
                    }
                }
                if let Some(star) = clause.find('*') {
                    let alias = next_word(masked, end + star + 1)
                        .filter(|span| word_is(masked, Some(*span), "as"))
                        .and_then(|(_, as_end)| next_word(masked, as_end));
                    if let Some((alias_start, alias_end)) = alias {
                        bindings
                            .imported_names
                            .insert(masked[alias_start..alias_end].to_string());
                        if tauri {
                            bindings
                                .namespaces
                                .insert(masked[alias_start..alias_end].to_string());
                        }
                    }
                }
                // Default import: first identifier of the clause,
                // when the clause does not open with `{` or `*`.
                let (clause_start, _) = trimmed_span(masked, end, from_start);
                let default_name = next_word(masked, end)
                    .filter(|_| clause_start < from_start && is_ident_start(bytes[clause_start]));
                if let Some((name_start, name_end)) = default_name {
                    bindings
                        .imported_names
                        .insert(masked[name_start..name_end].to_string());
                    if tauri {
                        bindings
                            .namespaces
                            .insert(masked[name_start..name_end].to_string());
                    }
                }
                bindings.clause_spans.push((start, *literal_end));
            }
            "export" => {
                let Some(next) = next_significant(masked, end) else {
                    continue;
                };
                if bytes[next] == b'{' {
                    for (local, _) in brace_specifiers(frontend, next) {
                        bindings.exported_locals.push(local);
                    }
                    if let Some(close) = matching_bracket(masked, next, b'{', b'}') {
                        bindings.clause_spans.push((start, close + 1));
                    }
                } else if bytes[next] == b'*' {
                    let limit = statement_end(masked, end);
                    // `export * [as core] from '@tauri-apps/api/core'`
                    // forwards the namespace (and `invoke`) to another
                    // file, where its property names are unknown.
                    let forwards_tauri =
                        frontend.literals.iter().any(|(literal_start, _, module)| {
                            *literal_start > start
                                && *literal_start < limit
                                && is_tauri_core_module(module)
                                && word_is(masked, prev_word(masked, *literal_start), "from")
                        });
                    if forwards_tauri {
                        let message = "re-exporting the Tauri namespace cannot be \
                             contract-checked; import invoke in the file that \
                             calls it"
                            .to_string();
                        if !bindings.errors.contains(&message) {
                            bindings.errors.push(message);
                        }
                    }
                    bindings.clause_spans.push((start, limit));
                } else if let Some((word_start, word_end)) = next_word(masked, end) {
                    match &masked[word_start..word_end] {
                        "const" | "let" | "var" => {
                            let limit = statement_end(masked, word_end);
                            for (segment_start, segment_end) in
                                split_top_level_spans(&masked[word_end..limit])
                            {
                                let (segment_start, segment_end) = trimmed_span(
                                    masked,
                                    word_end + segment_start,
                                    word_end + segment_end,
                                );
                                if segment_start < segment_end
                                    && matches!(bytes[segment_start], b'{' | b'[')
                                {
                                    // `export const { call: c } = api`:
                                    // every pattern binding is exported.
                                    let close_byte = if bytes[segment_start] == b'{' {
                                        b'}'
                                    } else {
                                        b']'
                                    };
                                    if let Some(close) = matching_bracket(
                                        masked,
                                        segment_start,
                                        bytes[segment_start],
                                        close_byte,
                                    ) {
                                        let mut bound = Vec::new();
                                        collect_pattern_bindings(
                                            frontend,
                                            segment_start,
                                            close,
                                            &mut bound,
                                        );
                                        bindings.exported_locals.extend(bound);
                                    }
                                    continue;
                                }
                                let name = next_word(masked, segment_start)
                                    .filter(|(_, name_end)| *name_end <= segment_end);
                                if let Some((name_start, name_end)) = name {
                                    bindings
                                        .exported_locals
                                        .push(masked[name_start..name_end].to_string());
                                }
                            }
                        }
                        "function" | "class" | "async" | "default" => {
                            // The exported name: after `function` /
                            // `class` / `async function` (also behind
                            // `default`), or the plain identifier of
                            // `export default api;`. An expression
                            // (`export default { ... }`) has no local
                            // name; the escape check rejects it when
                            // it carries invoke.
                            let mut cursor = word_end;
                            if &masked[word_start..word_end] == "default" {
                                if let Some((_, next_end)) =
                                    next_word(masked, cursor).filter(|span| {
                                        matches!(
                                            &masked[span.0..span.1],
                                            "function" | "class" | "async"
                                        )
                                    })
                                {
                                    cursor = next_end;
                                } else if next_significant(masked, cursor)
                                    .is_some_and(|next| is_ident_start(bytes[next]))
                                {
                                    if let Some((name_start, name_end)) = next_word(masked, cursor)
                                    {
                                        bindings
                                            .exported_locals
                                            .push(masked[name_start..name_end].to_string());
                                    }
                                    cursor = masked.len();
                                } else {
                                    cursor = masked.len();
                                }
                            }
                            if cursor < masked.len() {
                                if let Some((_, function_end)) = next_word(masked, cursor)
                                    .filter(|span| word_is(masked, Some(*span), "function"))
                                {
                                    cursor = function_end;
                                }
                                if let Some(star) = next_significant(masked, cursor)
                                    .filter(|star| bytes[*star] == b'*')
                                {
                                    cursor = star + 1;
                                }
                                if next_significant(masked, cursor)
                                    .is_some_and(|next| is_ident_start(bytes[next]))
                                {
                                    if let Some((name_start, name_end)) = next_word(masked, cursor)
                                    {
                                        bindings
                                            .exported_locals
                                            .push(masked[name_start..name_end].to_string());
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "typeof" => {
                // `typeof invoke` / `typeof core.invoke` mention the
                // function as a type, not a value.
                let Some(expr_start) = next_significant(masked, end) else {
                    continue;
                };
                let mut cursor = expr_start;
                if bytes[cursor] == b'(' {
                    if let Some(close) = matching_bracket(masked, cursor, b'(', b')') {
                        cursor = close + 1;
                    }
                } else if let Some((_, word_end)) = next_word(masked, cursor) {
                    cursor = word_end;
                } else {
                    continue;
                }
                while let Some(next) = next_significant(masked, cursor) {
                    if bytes[next] == b'.'
                        || (bytes[next] == b'?' && bytes.get(next + 1) == Some(&b'.'))
                    {
                        let dot = if bytes[next] == b'?' { next + 1 } else { next };
                        if let Some((_, prop_end)) = next_word(masked, dot + 1) {
                            cursor = prop_end;
                            continue;
                        }
                        let computed = next_significant(masked, dot + 1)
                            .filter(|open| bytes[*open] == b'[')
                            .and_then(|open| matching_bracket(masked, open, b'[', b']'));
                        if let Some(close) = computed {
                            cursor = close + 1;
                            continue;
                        }
                        break;
                    }
                    if let Some(close) = (bytes[next] == b'[')
                        .then(|| matching_bracket(masked, next, b'[', b']'))
                        .flatten()
                    {
                        cursor = close + 1;
                        continue;
                    }
                    break;
                }
                bindings.allow((expr_start, cursor));
            }
            "function" => {
                let mut cursor = end;
                if let Some(star) =
                    next_significant(masked, cursor).filter(|star| bytes[*star] == b'*')
                {
                    cursor = star + 1;
                }
                if let Some((_, name_end)) = next_word(masked, cursor) {
                    cursor = name_end;
                }
                let params = next_significant(masked, cursor)
                    .filter(|open| bytes[*open] == b'(')
                    .and_then(|open| {
                        matching_bracket(masked, open, b'(', b')').map(|close| (open, close))
                    });
                if let Some((open, close)) = params {
                    record_param_names(frontend, open + 1, close, bindings);
                }
            }
            _ => {}
        }
    }
    // Arrow parameter lists, method parameter lists and bare arrow
    // parameters.
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'(' {
            continue;
        }
        let Some(close) = matching_bracket(masked, index, b'(', b')') else {
            continue;
        };
        let after = next_significant(masked, close + 1);
        let arrow = after.is_some_and(|next| masked[next..].starts_with("=>"));
        let method = after.is_some_and(|next| matches!(bytes[next], b'{' | b':'))
            && prev_word(masked, index).is_some_and(|(word_start, word_end)| {
                !matches!(
                    &masked[word_start..word_end],
                    "if" | "for" | "while" | "switch" | "catch" | "with"
                ) && (prev_significant(masked, word_start)
                    .is_some_and(|prev| matches!(bytes[prev], b'{' | b';' | b'}' | b','))
                    || prev_word(masked, word_start).is_some_and(
                        |(modifier_start, modifier_end)| {
                            matches!(
                                &masked[modifier_start..modifier_end],
                                "get"
                                    | "set"
                                    | "async"
                                    | "static"
                                    | "public"
                                    | "private"
                                    | "protected"
                                    | "readonly"
                                    | "abstract"
                                    | "override"
                            )
                        },
                    ))
            });
        if arrow || method {
            record_param_names(frontend, index + 1, close, bindings);
        }
    }
    for (start, end) in frontend_identifiers(masked) {
        if prev_significant(masked, start).is_some_and(|prev| bytes[prev] == b'.') {
            continue;
        }
        if next_significant(masked, end).is_some_and(|next| masked[next..].starts_with("=>")) {
            bindings.allow((start, end));
        }
    }
}

enum AliasKind {
    Callee,
    Namespace,
}

/// Classify a right-hand-side expression as a pure alias of
/// `invoke` or of the Tauri namespace: `invoke`, `core.invoke`,
/// `core['invoke']`, `(await import('@tauri-apps/api/core')).invoke`,
/// `require('@tauri-apps/api/core')`, each optionally parenthesised,
/// non-null asserted, generically instantiated or type-asserted.
/// Returns the kind and the occurrence span that may mention the
/// callee. Anything that transforms the value (`invoke || fallback`,
/// `cond ? invoke : other`, `invoke.bind(...)`) is not a pure
/// alias and returns `None`, so the bare-reference check rejects it.
fn classify_alias_rhs(
    frontend: &MaskedFrontend,
    start: usize,
    end: usize,
    bindings: &InvokeBindings,
) -> Option<(AliasKind, (usize, usize))> {
    classify_alias_rhs_depth(frontend, start, end, bindings, 0)
}

/// The `=` of a chained assignment starting at `start`
/// (`b = ...`, `obj.call = ...`, `obj['call'] = ...`), when the
/// left-hand side is a plain identifier or a statically named
/// member. A dynamic computed left-hand side (`obj[method] = ...`)
/// stores the value under a name the scanner cannot see, so it is
/// not a chain link and classification fails closed.
fn chained_assignment_equals(frontend: &MaskedFrontend, start: usize, end: usize) -> Option<usize> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let (word_start, word_end) = next_word(masked, start)?;
    if FRONTEND_KEYWORDS.contains(&&masked[word_start..word_end]) {
        return None;
    }
    let mut cursor = word_end;
    loop {
        let next = next_significant(masked, cursor)?;
        if next >= end {
            return None;
        }
        let optional_dot = bytes[next] == b'?' && bytes.get(next + 1) == Some(&b'.');
        if bytes[next] == b'.' || optional_dot {
            let dot = if optional_dot { next + 1 } else { next };
            if let Some((_, prop_end)) = next_word(masked, dot + 1) {
                cursor = prop_end;
                continue;
            }
            let open = next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')?;
            let close = matching_bracket(masked, open, b'[', b']')?;
            let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
            frontend
                .literal_at(inner_start)
                .filter(|(_, literal_end, _)| *literal_end == inner_end)?;
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'[' {
            let close = matching_bracket(masked, next, b'[', b']')?;
            let (inner_start, inner_end) = trimmed_span(masked, next + 1, close);
            frontend
                .literal_at(inner_start)
                .filter(|(_, literal_end, _)| *literal_end == inner_end)?;
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>')) {
            return Some(next);
        }
        return None;
    }
}

fn classify_alias_rhs_depth(
    frontend: &MaskedFrontend,
    start: usize,
    end: usize,
    bindings: &InvokeBindings,
    depth: usize,
) -> Option<(AliasKind, (usize, usize))> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut cursor = skip_ws(masked, start);
    let mut awaited = false;
    if word_is(masked, next_word(masked, cursor), "await") {
        awaited = true;
        cursor = skip_ws(masked, next_word(masked, cursor)?.1);
    }
    let mut parens = 0usize;
    while cursor < end && bytes[cursor] == b'(' {
        parens += 1;
        cursor = skip_ws(masked, cursor + 1);
        if word_is(masked, next_word(masked, cursor), "await") {
            awaited = true;
            cursor = skip_ws(masked, next_word(masked, cursor)?.1);
        }
    }
    // Chained assignment (`a = b = invoke`, `x = y = core`): the
    // value of the whole expression is the innermost right-hand
    // side, so classify that; every link is bound by its own
    // assignment pass.
    if depth < 32 {
        if let Some(equals) = chained_assignment_equals(frontend, cursor, end) {
            return classify_alias_rhs_depth(frontend, equals + 1, end, bindings, depth + 1);
        }
    }
    let (word_start, word_end) = next_word(masked, cursor)?;
    let word = &masked[word_start..word_end];
    let mut base = if word == "import" || word == "require" {
        let open = next_significant(masked, word_end)?;
        if bytes[open] != b'(' {
            return None;
        }
        let literal = next_significant(masked, open + 1)?;
        let (_, literal_end, module) = frontend.literal_at(literal)?;
        let close = next_significant(masked, *literal_end)?;
        if bytes[close] != b')' {
            return None;
        }
        cursor = close + 1;
        if is_tauri_core_module(module) && (word == "require" || awaited) {
            BaseAlias::Namespace((word_start, word_end))
        } else {
            BaseAlias::Other
        }
    } else if bindings.callees.contains(word) {
        cursor = word_end;
        BaseAlias::Callee((word_start, word_end))
    } else if bindings.namespaces.contains(word) {
        cursor = word_end;
        BaseAlias::Namespace((word_start, word_end))
    } else {
        cursor = word_end;
        BaseAlias::Other
    };
    // Member / computed / call chain on the base value.
    while let Some(next) = next_significant(masked, cursor) {
        if next >= end {
            break;
        }
        let optional_dot = bytes[next] == b'?' && bytes.get(next + 1) == Some(&b'.');
        if bytes[next] == b'.' || optional_dot {
            let dot = if optional_dot { next + 1 } else { next };
            if let Some((prop_start, prop_end)) = next_word(masked, dot + 1) {
                let prop = &masked[prop_start..prop_end];
                base = if bindings.member_props.contains(prop) {
                    BaseAlias::Callee((prop_start, prop_end))
                } else if bindings.namespace_props.contains(prop) {
                    BaseAlias::Namespace((prop_start, prop_end))
                } else {
                    BaseAlias::Other
                };
                cursor = prop_end;
                continue;
            }
            if let Some(open) =
                next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')
            {
                let close = matching_bracket(masked, open, b'[', b']')?;
                base = computed_member_base(frontend, open, close, bindings);
                cursor = close + 1;
                continue;
            }
            break;
        }
        if bytes[next] == b'[' {
            let close = matching_bracket(masked, next, b'[', b']')?;
            base = computed_member_base(frontend, next, close, bindings);
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'(' {
            // A call result: only a following `.invoke` chain can
            // still make this an alias (`getCore().invoke`).
            let close = matching_bracket(masked, next, b'(', b')')?;
            base = BaseAlias::Other;
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'<' && matches!(base, BaseAlias::Callee(_)) {
            // Generic instantiation `invoke<T>` without a call.
            let close = matching_angle_bracket(masked, next)?;
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'!' && bytes.get(next + 1) != Some(&b'=') {
            cursor = next + 1;
            continue;
        }
        break;
    }
    // Trailing tokens must end the expression: grouping parens, a
    // type assertion, a terminator, or a new statement after a
    // newline (ASI). An operator means the value is transformed.
    let primary_end = cursor;
    cursor = skip_ws(masked, cursor);
    for _ in 0..parens {
        if cursor < bytes.len() && bytes[cursor] == b')' {
            cursor = skip_ws(masked, cursor + 1);
        } else {
            break;
        }
    }
    let trailing_ok = cursor >= end
        // Type assertion: the alias value is unchanged.
        || word_is(masked, next_word(masked, cursor), "as")
        || word_is(masked, next_word(masked, cursor), "satisfies")
        // Terminator inside a larger span.
        || matches!(bytes[cursor], b';' | b',' | b')' | b']' | b'}')
        // Next statement after ASI.
        || (masked[primary_end..cursor].contains('\n') && is_ident_start(bytes[cursor]));
    if !trailing_ok {
        return None;
    }
    match base {
        BaseAlias::Callee(span) => Some((AliasKind::Callee, span)),
        BaseAlias::Namespace(span) => Some((AliasKind::Namespace, span)),
        BaseAlias::Other => None,
    }
}

/// Base kind after a computed member access `['invoke']`.
fn computed_member_base(
    frontend: &MaskedFrontend,
    open: usize,
    close: usize,
    bindings: &InvokeBindings,
) -> BaseAlias {
    let masked = &frontend.masked;
    let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
    let literal = frontend
        .literal_at(inner_start)
        .filter(|(_, literal_end, _)| *literal_end == inner_end);
    match literal {
        Some((_, _, value)) if bindings.member_props.contains(value) => {
            BaseAlias::Callee((open, close + 1))
        }
        Some((_, _, value)) if bindings.namespace_props.contains(value) => {
            BaseAlias::Namespace((open, close + 1))
        }
        _ => BaseAlias::Other,
    }
}

enum BaseAlias {
    Callee((usize, usize)),
    Namespace((usize, usize)),
    Other,
}

/// First top-level `:` or `=` in a brace-group segment, as
/// (index, is_colon). `=>`, `==`, `>=`, `<=`, `!=` and ternary
/// colons after an `=` do not count.
fn segment_key_separator(masked: &str, start: usize, end: usize) -> Option<(usize, bool)> {
    let bytes = masked.as_bytes();
    let mut depth = 0i32;
    let mut index = start;
    while index < end {
        match bytes[index] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b':' if depth == 0 => return Some((index, true)),
            b'=' if depth == 0
                && !matches!(bytes.get(index + 1), Some(b'=' | b'>'))
                && (index == start || !matches!(bytes[index - 1], b'=' | b'!' | b'<' | b'>')) =>
            {
                return Some((index, false));
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Key name of a brace-group segment key span: an identifier, a
/// quoted literal, or a computed literal `['invoke']`. `None` for
/// dynamic computed keys and anything else.
fn segment_key_name(frontend: &MaskedFrontend, start: usize, end: usize) -> Option<String> {
    let masked = &frontend.masked;
    let (start, end) = trimmed_span(masked, start, end);
    if start >= end {
        return None;
    }
    match masked.as_bytes()[start] {
        b'\'' | b'"' | b'`' => {
            let (_, literal_end, value) = frontend.literal_at(start)?;
            (*literal_end == end).then(|| value.clone())
        }
        b'[' => {
            let close = matching_bracket(masked, start, b'[', b']')?;
            if close + 1 != end {
                return None;
            }
            let (inner_start, inner_end) = trimmed_span(masked, start + 1, close);
            let (_, literal_end, value) = frontend.literal_at(inner_start)?;
            (*literal_end == inner_end).then(|| value.clone())
        }
        _ => {
            let (word_start, word_end) = next_word(masked, start)?;
            (word_start == start && word_end == end)
                .then(|| masked[word_start..word_end].to_string())
        }
    }
}

/// Brace groups in the file as (open, close) spans.
fn brace_groups(masked: &str) -> Vec<(usize, usize)> {
    masked
        .bytes()
        .enumerate()
        .filter(|(_, byte)| *byte == b'{')
        .filter_map(|(open, _)| {
            matching_bracket(masked, open, b'{', b'}').map(|close| (open, close))
        })
        .collect()
}

/// Destructuring pass: `{ invoke: call }`, `{ 'invoke': call }`,
/// `{ ['invoke']: call }` bind `call` to `invoke` wherever the
/// pattern appears (declaration, assignment, parameter, nested
/// pattern, dynamic-import / `require` result). A computed key
/// destructured from the Tauri namespace cannot be checked and is
/// recorded as an error instead of skipped.
fn discover_destructuring(frontend: &MaskedFrontend, bindings: &mut InvokeBindings) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut changed = false;
    for (open, close) in brace_groups(masked) {
        if bindings.in_clause(open) {
            continue;
        }
        // Pattern contexts only: after `(`, `=`, `,`, `:`, `{`, `[`
        // or a declaration keyword, and followed by `=`, `)`, `,`,
        // `:`, `}` or `]`. Object literals in argument position
        // match too and are treated fail-closed (the bound name
        // becomes a callee name whose calls are checked).
        let prev_ok = match prev_significant(masked, open) {
            None => true,
            Some(prev) => {
                matches!(bytes[prev], b'(' | b'=' | b',' | b':' | b'{' | b'[')
                    || prev_word(masked, open).is_some_and(|(word_start, word_end)| {
                        matches!(
                            &masked[word_start..word_end],
                            "const" | "let" | "var" | "return"
                        )
                    })
            }
        };
        let next_ok = match next_significant(masked, close + 1) {
            None => true,
            // `for (const { call } of apis)` / `for ({ call } in obj)`.
            Some(next) => {
                matches!(bytes[next], b'=' | b')' | b',' | b':' | b'}' | b']')
                    || word_is(masked, next_word(masked, close + 1), "of")
                    || word_is(masked, next_word(masked, close + 1), "in")
            }
        };
        if !prev_ok || !next_ok {
            continue;
        }
        // Destructuring directly from the namespace: a dynamic
        // computed key could be 'invoke' at runtime.
        let from_namespace = next_significant(masked, close + 1).is_some_and(|equals| {
            bytes[equals] == b'='
                && bytes.get(equals + 1) != Some(&b'=')
                && classify_alias_rhs(
                    frontend,
                    equals + 1,
                    statement_end(masked, equals + 1),
                    bindings,
                )
                .is_some_and(|(kind, _)| matches!(kind, AliasKind::Namespace))
        });
        for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
            let (segment_start, segment_end) =
                trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
            if segment_start >= segment_end || masked[segment_start..segment_end].starts_with("...")
            {
                continue;
            }
            let Some((separator, is_colon)) =
                segment_key_separator(masked, segment_start, segment_end)
            else {
                // Shorthand `{ call }`: storing a callee/namespace
                // under its own name, or binding it in a pattern
                // (`const { call } = api` where `call` is a known
                // invoke property, parameter and for-of patterns
                // included).
                if let Some((word_start, word_end)) = next_word(masked, segment_start)
                    .filter(|(_, word_end)| *word_end == segment_end)
                {
                    let name = masked[word_start..word_end].to_string();
                    if bindings.callees.contains(&name) {
                        changed |= bindings.member_props.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.member_props.contains(&name) {
                        changed |= bindings.callees.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.namespaces.contains(&name) {
                        changed |= bindings.namespace_props.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.namespace_props.contains(&name) {
                        changed |= bindings.namespaces.insert(name);
                        bindings.allow((word_start, word_end));
                    }
                }
                continue;
            };
            if !is_colon {
                // Shorthand with default `{ call = fallback }`.
                if let Some((word_start, word_end)) =
                    next_word(masked, segment_start).filter(|(_, word_end)| *word_end <= separator)
                {
                    let name = masked[word_start..word_end].to_string();
                    if bindings.callees.contains(&name) {
                        changed |= bindings.member_props.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.member_props.contains(&name) {
                        changed |= bindings.callees.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.namespaces.contains(&name) {
                        changed |= bindings.namespace_props.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.namespace_props.contains(&name) {
                        changed |= bindings.namespaces.insert(name);
                        bindings.allow((word_start, word_end));
                    }
                }
                continue;
            }
            let key = segment_key_name(frontend, segment_start, separator);
            if key.is_none() && from_namespace {
                let message = "destructuring the Tauri namespace with a dynamic \
                     computed key cannot be contract-checked; destructure \
                     'invoke' by name"
                    .to_string();
                if !bindings.errors.contains(&message) {
                    bindings.errors.push(message);
                }
                continue;
            }
            let Some(key) = key else {
                continue;
            };
            // Any known invoke/namespace property binds like
            // `invoke` itself: `{ call: c }`, `{ 'call': c }` and
            // `{ [`call`]: c }` after `{ call: invoke }` must not
            // launder the callee through destructuring.
            let key_is_callee = bindings.member_props.contains(&key);
            let key_is_namespace = bindings.namespace_props.contains(&key);
            if !key_is_callee && !key_is_namespace {
                continue;
            }
            let (value_start, value_end) = trimmed_span(masked, separator + 1, segment_end);
            if value_start >= value_end {
                continue;
            }
            if matches!(bytes[value_start], b'{' | b'[') {
                // Destructuring the function/namespace itself into
                // a nested pattern cannot be followed.
                let message = format!(
                    "destructuring '{key}' into a nested pattern cannot be \
                     contract-checked; bind it to a local name"
                );
                if !bindings.errors.contains(&message) {
                    bindings.errors.push(message);
                }
                continue;
            }
            let Some((name_start, name_end)) = next_word(masked, value_start) else {
                continue;
            };
            if name_start != value_start
                || FRONTEND_KEYWORDS.contains(&&masked[name_start..name_end])
            {
                continue;
            }
            // Bare binding name, optionally with a default value:
            // `{ call: c }`, `{ call: c = fallback }`.
            let rest = trimmed_span(masked, name_end, value_end);
            if rest.0 >= rest.1
                || (bytes[rest.0] == b'=' && !matches!(bytes.get(rest.0 + 1), Some(b'=' | b'>')))
            {
                let name = masked[name_start..name_end].to_string();
                if key_is_callee {
                    changed |= bindings.callees.insert(name);
                } else {
                    changed |= bindings.namespaces.insert(name);
                }
                bindings.allow((name_start, name_end));
                continue;
            }
            // Member target: `({ invoke: obj.call } = core)`,
            // `({ call: obj['run'] } = api)`. The final property
            // now holds the value, so record it like an assignment
            // to that property. A dynamic computed target stores
            // it under an unknown name and is rejected.
            let mut cursor = name_end;
            let mut target: Option<(String, (usize, usize))> = None;
            let mut segments: Vec<String> = Vec::new();
            let mut dynamic = false;
            while let Some(next) = next_significant(masked, cursor) {
                if next >= value_end {
                    break;
                }
                let optional_dot = bytes[next] == b'?' && bytes.get(next + 1) == Some(&b'.');
                if bytes[next] == b'.' || optional_dot {
                    let dot = if optional_dot { next + 1 } else { next };
                    if let Some((prop_start, prop_end)) = next_word(masked, dot + 1) {
                        segments.push(masked[prop_start..prop_end].to_string());
                        target = Some((
                            masked[prop_start..prop_end].to_string(),
                            (prop_start, prop_end),
                        ));
                        cursor = prop_end;
                        continue;
                    }
                    let Some(open) =
                        next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')
                    else {
                        break;
                    };
                    let Some(close) = matching_bracket(masked, open, b'[', b']') else {
                        break;
                    };
                    let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
                    match frontend
                        .literal_at(inner_start)
                        .filter(|(_, literal_end, _)| *literal_end == inner_end)
                    {
                        Some((_, _, prop)) => {
                            segments.push(prop.clone());
                            target = Some((prop.clone(), (open, close + 1)));
                        }
                        None => dynamic = true,
                    }
                    cursor = close + 1;
                    continue;
                }
                if bytes[next] == b'[' {
                    let Some(close) = matching_bracket(masked, next, b'[', b']') else {
                        break;
                    };
                    let (inner_start, inner_end) = trimmed_span(masked, next + 1, close);
                    match frontend
                        .literal_at(inner_start)
                        .filter(|(_, literal_end, _)| *literal_end == inner_end)
                    {
                        Some((_, _, prop)) => {
                            segments.push(prop.clone());
                            target = Some((prop.clone(), (next, close + 1)));
                        }
                        None => dynamic = true,
                    }
                    cursor = close + 1;
                    continue;
                }
                break;
            }
            let rest = trimmed_span(masked, cursor, value_end);
            let rest_ok = rest.0 >= rest.1
                || (bytes[rest.0] == b'=' && !matches!(bytes.get(rest.0 + 1), Some(b'=' | b'>')));
            if dynamic && rest_ok {
                let message = format!(
                    "destructuring '{key}' into a dynamic computed member \
                     cannot be contract-checked; use a static property name"
                );
                if !bindings.errors.contains(&message) {
                    bindings.errors.push(message);
                }
            } else if let Some((prop, span)) = target.filter(|_| rest_ok) {
                if !prop.bytes().all(|byte| byte.is_ascii_digit()) {
                    if key_is_callee {
                        changed |= bindings.member_props.insert(prop);
                    } else {
                        changed |= bindings.namespace_props.insert(prop);
                    }
                }
                // Receiver root and intermediate properties are
                // containers now, as with a member assignment.
                for segment in segments.iter().take(segments.len().saturating_sub(1)) {
                    if !segment.bytes().all(|byte| byte.is_ascii_digit()) {
                        changed |= bindings.container_props.insert(segment.clone());
                    }
                }
                let root = &masked[name_start..name_end];
                if !matches!(root, "this" | "super") {
                    changed |= bindings.containers.insert(root.to_string());
                }
                bindings.allow(span);
            }
        }
    }
    changed
}

/// Object-property pass: `{ call: invoke }` / `{ call: core.invoke }`
/// store `invoke` under `call`, so `obj.call(...)` is checked.
fn discover_object_properties(frontend: &MaskedFrontend, bindings: &mut InvokeBindings) -> bool {
    let masked = &frontend.masked;
    let mut changed = false;
    for (open, close) in brace_groups(masked) {
        if bindings.in_clause(open) {
            continue;
        }
        for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
            let (segment_start, segment_end) =
                trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
            if segment_start >= segment_end {
                continue;
            }
            let Some((separator, true)) = segment_key_separator(masked, segment_start, segment_end)
            else {
                // Shorthand property `{ call }` / `{ core }` stores
                // the value under its own name. (In a destructuring
                // pattern the same shape binds instead; recording
                // the property name is fail-closed either way.)
                if let Some((word_start, word_end)) = next_word(masked, segment_start)
                    .filter(|(_, word_end)| *word_end == segment_end)
                {
                    let name = masked[word_start..word_end].to_string();
                    if bindings.callees.contains(&name) {
                        changed |= bindings.member_props.insert(name);
                        bindings.allow((word_start, word_end));
                    } else if bindings.namespaces.contains(&name) {
                        changed |= bindings.namespace_props.insert(name);
                        bindings.allow((word_start, word_end));
                    }
                }
                continue;
            };
            let Some(key) = segment_key_name(frontend, segment_start, separator) else {
                continue;
            };
            // An assignment expression as the value
            // (`{ call: x = invoke }`) also escapes through the
            // assignment result, so its right-hand side is not
            // allowed here; the assignment pass judges purity.
            let (value_start, _) = trimmed_span(masked, separator + 1, segment_end);
            let mut probe = value_start;
            while probe < segment_end && masked.as_bytes()[probe] == b'(' {
                probe = skip_ws(masked, probe + 1);
            }
            let assignment_value =
                chained_assignment_equals(frontend, probe, segment_end).is_some();
            match classify_alias_rhs(frontend, separator + 1, segment_end, bindings) {
                Some((AliasKind::Callee, span)) => {
                    changed |= bindings.member_props.insert(key);
                    if !assignment_value {
                        bindings.allow(span);
                    }
                }
                Some((AliasKind::Namespace, span)) => {
                    changed |= bindings.namespace_props.insert(key);
                    if !assignment_value {
                        bindings.allow(span);
                    }
                }
                None => {}
            }
        }
    }
    changed
}

/// Assignment operator after a plain identifier ending at `end`:
/// `name = ...` or a typed declaration/field `name: Type = ...`.
fn assignment_operator(masked: &str, end: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let next = next_significant(masked, end)?;
    if bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>')) {
        return Some(next);
    }
    if bytes[next] != b':' {
        return None;
    }
    // Type annotation: find the top-level `=` before the
    // declaration ends. Bracket depth covers object/function/
    // generic types; `=>` inside a function type is skipped.
    let mut depth = 0i32;
    let mut index = next + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            b'>' => depth -= 1,
            b';' | b',' if depth <= 0 => return None,
            b'=' if depth <= 0
                && !matches!(bytes.get(index + 1), Some(b'=' | b'>'))
                && !matches!(bytes[index - 1], b'=' | b'!' | b'<' | b'>') =>
            {
                return Some(index);
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// The `=` of a plain assignment/declaration whose left-hand side
/// is the identifier spanning `start..end`, when it is in a
/// position that can bind that name. A typed left-hand side only
/// counts in declaration position, so object values and ternary
/// branches are not read as declarations.
fn plain_assignment_equals(
    masked: &str,
    start: usize,
    end: usize,
    bindings: &InvokeBindings,
) -> Option<(usize, usize, AssignOp)> {
    let bytes = masked.as_bytes();
    if bindings.in_clause(start) {
        return None;
    }
    let prev = prev_significant(masked, start);
    if prev.is_some_and(|prev| bytes[prev] == b'.') {
        return None;
    }
    // Logical assignment (`x ||= invoke`) binds like `=` when the
    // current value is falsy/nullish.
    if let Some(next) = next_significant(masked, end) {
        if let Some((length, AssignOp::Logical)) = assign_op_at(masked, next) {
            return Some((next, length, AssignOp::Logical));
        }
    }
    let equals = assignment_operator(masked, end)?;
    let typed = next_significant(masked, end).is_some_and(|next| bytes[next] == b':');
    if typed {
        let declaration = prev
            .is_some_and(|prev| matches!(bytes[prev], b'(' | b',' | b';' | b'{' | b'}'))
            || prev_word(masked, start).is_some_and(|(word_start, word_end)| {
                matches!(
                    &masked[word_start..word_end],
                    "const"
                        | "let"
                        | "var"
                        | "private"
                        | "public"
                        | "protected"
                        | "readonly"
                        | "static"
                        | "declare"
                        | "abstract"
                        | "override"
                        | "accessor"
                )
            });
        if !declaration {
            return None;
        }
    }
    Some((equals, 1, AssignOp::Plain))
}

/// Matching open bracket for the close bracket at `close`.
fn matching_open_bracket(masked: &str, close: usize, open: u8, close_byte: u8) -> Option<usize> {
    let bytes = masked.as_bytes();
    let mut depth = 0i32;
    let mut index = close + 1;
    while index > 0 {
        index -= 1;
        if bytes[index] == close_byte {
            depth += 1;
        } else if bytes[index] == open {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// Whether the brace/bracket group `open..close` is a
/// destructuring pattern (declaration, assignment, parameter,
/// for-of or nested pattern) rather than an object/array literal.
fn pattern_group_is_pattern(masked: &str, open: usize, close: usize) -> bool {
    let bytes = masked.as_bytes();
    if let Some(next) = next_significant(masked, close + 1) {
        if bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>')) {
            return true;
        }
        if word_is(masked, next_word(masked, close + 1), "of")
            || word_is(masked, next_word(masked, close + 1), "in")
        {
            return true;
        }
    }
    match enclosing_pair(masked, open) {
        Some((b'(', paren_open, _)) => paren_is_param_list(masked, paren_open),
        Some((open_byte, group_open, group_close)) => {
            // Nested pattern: `{ nested: { x } } = api`,
            // `[[x]] = arr`. The enclosing group must itself be a
            // pattern, which an object/array literal is not.
            let _ = open_byte;
            pattern_group_is_pattern(masked, group_open, group_close)
        }
        None => false,
    }
}

/// Whether the brace group opening at `open` is an object literal
/// rather than a block, class body or pattern.
fn brace_is_object_literal(masked: &str, open: usize) -> bool {
    let bytes = masked.as_bytes();
    if let Some((word_start, word_end)) = prev_word(masked, open) {
        if matches!(
            &masked[word_start..word_end],
            "return"
                | "yield"
                | "throw"
                | "case"
                | "default"
                | "typeof"
                | "void"
                | "delete"
                | "new"
                | "in"
                | "instanceof"
                | "await"
        ) {
            return true;
        }
    }
    match prev_significant(masked, open) {
        None => false,
        Some(prev) => {
            if bytes[prev] == b'>' && prev > 0 && bytes[prev - 1] == b'=' {
                return false; // arrow body block
            }
            matches!(
                bytes[prev],
                b'=' | b'('
                    | b','
                    | b':'
                    | b'['
                    | b'?'
                    | b'!'
                    | b'&'
                    | b'|'
                    | b'+'
                    | b'-'
                    | b'*'
                    | b'/'
                    | b'%'
                    | b'<'
                    | b'>'
            )
        }
    }
}

/// Start of the left-hand side of the assignment whose operator
/// starts at `equals`: a plain identifier, a member chain root, a
/// destructuring pattern, or a typed declaration name
/// (`call: Type = ...` in declaration/field position, not an
/// object-literal segment).
fn assignment_lhs_start(frontend: &MaskedFrontend, equals: usize) -> Option<usize> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut cursor = prev_significant(masked, equals)?;
    let start = loop {
        match bytes[cursor] {
            byte if is_ident_char(byte) => {
                let (word_start, _) = prev_word(masked, cursor + 1)?;
                match prev_significant(masked, word_start) {
                    Some(dot) if bytes[dot] == b'.' => {
                        cursor = prev_significant(masked, dot)?;
                    }
                    Some(question)
                        if bytes[question] == b'?' && bytes.get(question + 1) == Some(&b'.') =>
                    {
                        cursor = prev_significant(masked, question)?;
                    }
                    _ => break word_start,
                }
            }
            b']' => {
                let open = matching_open_bracket(masked, cursor, b'[', b']')?;
                match prev_significant(masked, open) {
                    Some(before)
                        if is_ident_char(bytes[before])
                            || matches!(bytes[before], b']' | b')' | b'\'' | b'"' | b'`') =>
                    {
                        cursor = before;
                    }
                    Some(dot) if bytes[dot] == b'.' => {
                        cursor = prev_significant(masked, dot)?;
                    }
                    _ => break open,
                }
            }
            b'}' => break matching_open_bracket(masked, cursor, b'{', b'}')?,
            b')' => break matching_open_bracket(masked, cursor, b'(', b')')?,
            b'\'' | b'"' | b'`' => {
                let quote = bytes[cursor];
                let mut index = cursor;
                while index > 0 {
                    index -= 1;
                    if bytes[index] == quote {
                        break;
                    }
                }
                break index;
            }
            _ => break cursor + 1,
        }
    };
    // Typed declaration/field: `call: Type = ...`. An object
    // literal segment (`{ call: x = invoke }`) is not typed.
    if let Some(colon) = prev_significant(masked, start).filter(|colon| bytes[*colon] == b':') {
        let object_segment = match enclosing_pair(masked, colon) {
            Some((b'{', group_open, group_close)) => {
                brace_is_object_literal(masked, group_open)
                    && !pattern_group_is_pattern(masked, group_open, group_close)
            }
            _ => false,
        };
        if !object_segment {
            if let Some((name_start, _)) = prev_word(masked, colon) {
                return Some(name_start);
            }
        }
    }
    Some(start)
}

/// Whether an assignment whose left-hand side starts at `start`
/// sits in a pure declaration/assignment-statement position, so
/// its value only reaches the tracked binding. An assignment
/// expression in an escaping position (`register(x = invoke)`,
/// `return x = invoke`, `[y = invoke]`, `{ call: y = invoke }`,
/// a comma sequence or a ternary/logical branch) is not pure:
/// the value also reaches the enclosing expression, which the
/// scanner cannot follow.
/// Whether the brace opening at `brace` is a JSX expression
/// container (`<Comp handler={...} />`, `<p>{...}</p>`) rather
/// than a block, object literal or destructuring pattern. A
/// value inside a JSX container is handed to the component, so
/// an assignment or extraction there escapes local tracking
/// exactly like an argument pass.
fn brace_is_jsx_container(frontend: &MaskedFrontend, brace: usize) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    if matching_bracket(masked, brace, b'{', b'}')
        .is_some_and(|close| pattern_group_is_pattern(masked, brace, close))
    {
        return false;
    }
    let Some(prev) = prev_significant(masked, brace) else {
        return false;
    };
    match bytes[prev] {
        // JSX children container; an arrow body (`=> {`) is a block.
        b'>' => !(prev > 0 && bytes[prev - 1] == b'='),
        // Attribute container (`handler={...}`): the `=` is not a
        // pure assignment, unlike `const api = { ... }` or a
        // default parameter.
        b'=' if !matches!(bytes.get(prev + 1), Some(b'=' | b'>'))
            && !(prev > 0 && matches!(bytes[prev - 1], b'=' | b'!' | b'<' | b'>')) =>
        {
            assignment_lhs_start(frontend, prev)
                .is_some_and(|lhs_start| !assignment_is_pure(frontend, lhs_start))
        }
        _ => false,
    }
}

fn assignment_is_pure(frontend: &MaskedFrontend, start: usize) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let Some(prev) = prev_significant(masked, start) else {
        return true;
    };
    if let Some((word_start, word_end)) = prev_word(masked, start) {
        return match &masked[word_start..word_end] {
            "const" | "let" | "var" | "else" | "do" | "private" | "public" | "protected"
            | "readonly" | "static" | "declare" | "abstract" | "override" | "accessor" => true,
            "return" | "yield" | "throw" | "case" | "default" | "export" | "new" | "typeof"
            | "void" | "delete" | "in" | "instanceof" | "of" | "await" | "if" | "while" | "for"
            | "switch" | "catch" | "with" | "function" | "class" | "extends" => false,
            // An ordinary word before the assignment is a previous
            // statement separated by ASI, or JSX text.
            _ => masked[word_end..start].contains('\n'),
        };
    }
    match bytes[prev] {
        b';' | b'}' | b')' => true,
        b'{' => !brace_is_jsx_container(frontend, prev),
        b'[' => matching_bracket(masked, prev, b'[', b']')
            .is_some_and(|close| pattern_group_is_pattern(masked, prev, close)),
        b'(' => {
            if paren_is_param_list(masked, prev) {
                return true;
            }
            if paren_is_call(masked, prev) {
                return false;
            }
            if let Some((word_start, word_end)) = prev_word(masked, prev) {
                return match &masked[word_start..word_end] {
                    "for" => true,
                    "if" | "while" | "switch" | "catch" | "with" => false,
                    _ => assignment_is_pure(frontend, prev),
                };
            }
            // Grouping paren: judge by its own position.
            assignment_is_pure(frontend, prev)
        }
        b',' => match enclosing_pair(masked, start) {
            Some((b'(', paren_open, _)) => {
                paren_is_param_list(masked, paren_open)
                    || word_is(masked, prev_word(masked, paren_open), "for")
            }
            Some((open_byte, group_open, group_close)) => {
                let _ = open_byte;
                if pattern_group_is_pattern(masked, group_open, group_close) {
                    return true;
                }
                // Declaration list in a block: `const a = 1, x = ...`.
                let boundary = masked[..start]
                    .rfind([';', '{', '}'])
                    .map(|index| index + 1)
                    .unwrap_or(0);
                let segment = masked[boundary..start].trim_start();
                segment.starts_with("const ")
                    || segment.starts_with("let ")
                    || segment.starts_with("var ")
                    || segment.starts_with("export const ")
                    || segment.starts_with("export let ")
                    || segment.starts_with("export var ")
            }
            None => {
                let boundary = masked[..start]
                    .rfind([';', '{', '}'])
                    .map(|index| index + 1)
                    .unwrap_or(0);
                let segment = masked[boundary..start].trim_start();
                segment.starts_with("const ")
                    || segment.starts_with("let ")
                    || segment.starts_with("var ")
                    || segment.starts_with("export const ")
                    || segment.starts_with("export let ")
                    || segment.starts_with("export var ")
            }
        },
        b'=' => {
            // Chained assignment: purity is the outermost link's.
            match assignment_lhs_start(frontend, prev) {
                Some(lhs_start) if lhs_start < start => assignment_is_pure(frontend, lhs_start),
                _ => false,
            }
        }
        b':' => {
            // Pattern default (`{ call: c = invoke } = api`) or a
            // label statement; an object value / ternary branch is
            // an escaping position.
            if let Some((b'{', group_open, group_close)) = enclosing_pair(masked, start) {
                if pattern_group_is_pattern(masked, group_open, group_close) {
                    return true;
                }
            }
            prev_word(masked, prev).is_some_and(|(label_start, _)| {
                prev_significant(masked, label_start)
                    .is_none_or(|before| matches!(bytes[before], b';' | b'{' | b'}'))
            })
        }
        b']' | b'\'' | b'"' | b'`' => masked[prev + 1..start].contains('\n'),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AssignOp {
    Plain,
    Logical,
    Compound,
}

/// Assignment operator starting at `at`, as (length, kind):
/// `=`, `||=`/`&&=`/`??=`, or a compound operator (`+=`, ...).
fn assign_op_at(masked: &str, at: usize) -> Option<(usize, AssignOp)> {
    let rest = &masked[at..];
    if rest.starts_with("||=") || rest.starts_with("&&=") || rest.starts_with("??=") {
        return Some((3, AssignOp::Logical));
    }
    let bytes = masked.as_bytes();
    if bytes[at] == b'=' && !matches!(bytes.get(at + 1), Some(b'=' | b'>')) {
        return Some((1, AssignOp::Plain));
    }
    for operator in [
        "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>=", ">>>=", "**=",
    ] {
        if rest.starts_with(operator) {
            return Some((operator.len(), AssignOp::Compound));
        }
    }
    None
}

struct MemberSegment {
    name: Option<String>,
    numeric: bool,
}

/// Parse a member chain assignment on the root identifier
/// `root_start..root_end`: `obj.deep.call = ...`,
/// `arr[0] ||= ...`, `obj['call'] ??= ...`. Returns every segment
/// plus the operator (start, length, kind). A dynamic computed
/// segment has no name.
fn parse_member_assignment(
    frontend: &MaskedFrontend,
    root_start: usize,
    root_end: usize,
) -> Option<(Vec<MemberSegment>, usize, usize, AssignOp)> {
    let _ = root_start;
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut segments = Vec::new();
    let mut cursor = root_end;
    loop {
        let next = next_significant(masked, cursor)?;
        let optional_dot = bytes[next] == b'?' && bytes.get(next + 1) == Some(&b'.');
        if bytes[next] == b'.' || optional_dot {
            let dot = if optional_dot { next + 1 } else { next };
            if let Some((prop_start, prop_end)) = next_word(masked, dot + 1) {
                segments.push(MemberSegment {
                    name: Some(masked[prop_start..prop_end].to_string()),
                    numeric: false,
                });
                cursor = prop_end;
                continue;
            }
            let open = next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')?;
            let close = matching_bracket(masked, open, b'[', b']')?;
            segments.push(computed_segment(frontend, open, close));
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'[' {
            let close = matching_bracket(masked, next, b'[', b']')?;
            segments.push(computed_segment(frontend, next, close));
            cursor = close + 1;
            continue;
        }
        break;
    }
    if segments.is_empty() {
        return None;
    }
    let operator = next_significant(masked, cursor)?;
    let (length, kind) = assign_op_at(masked, operator)?;
    Some((segments, operator, length, kind))
}

fn computed_segment(frontend: &MaskedFrontend, open: usize, close: usize) -> MemberSegment {
    let masked = &frontend.masked;
    let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
    let literal = frontend
        .literal_at(inner_start)
        .filter(|(_, literal_end, _)| *literal_end == inner_end)
        .map(|(_, _, value)| value.clone());
    let numeric = literal
        .as_deref()
        .is_some_and(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        || (inner_start < inner_end
            && masked[inner_start..inner_end]
                .bytes()
                .all(|byte| byte.is_ascii_digit()));
    let name = literal.or_else(|| {
        (inner_start < inner_end
            && masked[inner_start..inner_end]
                .bytes()
                .all(|byte| byte.is_ascii_digit()))
        .then(|| masked[inner_start..inner_end].to_string())
    });
    MemberSegment { name, numeric }
}

/// Assignment pass: `const call = invoke`, `call = core.invoke`,
/// `const core = await import('@tauri-apps/api/core')`,
/// `obj.call = invoke`, class fields, default parameters and
/// alias chains (through the fixpoint).
fn discover_assignments(frontend: &MaskedFrontend, bindings: &mut InvokeBindings) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut changed = false;
    for (start, end) in frontend_identifiers(masked) {
        if bindings.in_clause(start) {
            continue;
        }
        let word = &masked[start..end];
        let prev = prev_significant(masked, start);
        if prev.is_some_and(|prev| bytes[prev] == b'.') {
            continue;
        }
        // Member assignment, any depth and logical form:
        // `api.call = invoke`, `obj.deep.call ||= invoke`,
        // `arr[0] = invoke`. The final property holds the value,
        // intermediate properties hold containers, and the
        // receiver root is tainted so exporting or passing it is
        // rejected even though the container was assembled by
        // assignment rather than a literal.
        if let Some(next) = next_significant(masked, end) {
            if bytes[next] == b'.' || bytes[next] == b'[' || masked[next..].starts_with("?.") {
                if let Some((segments, operator, length, op_kind)) =
                    parse_member_assignment(frontend, start, end)
                {
                    if op_kind != AssignOp::Compound {
                        let rhs_start = operator + length;
                        if let Some((kind, span)) = classify_alias_rhs(
                            frontend,
                            rhs_start,
                            statement_end(masked, rhs_start),
                            bindings,
                        ) {
                            let (final_segment, intermediate) =
                                segments.split_last().expect("non-empty segments");
                            for segment in intermediate {
                                if let Some(name) = &segment.name {
                                    if !segment.numeric {
                                        changed |= bindings.container_props.insert(name.clone());
                                    }
                                }
                            }
                            match &final_segment.name {
                                Some(name) if !final_segment.numeric => {
                                    changed |= match kind {
                                        AliasKind::Callee => {
                                            bindings.member_props.insert(name.clone())
                                        }
                                        AliasKind::Namespace => {
                                            bindings.namespace_props.insert(name.clone())
                                        }
                                    };
                                }
                                Some(_) => {}
                                None => {
                                    let message = "storing invoke through a dynamic                                          computed member cannot be contract-checked;                                          use a static property name"
                                        .to_string();
                                    if !bindings.errors.contains(&message) {
                                        bindings.errors.push(message);
                                        changed = true;
                                    }
                                }
                            }
                            if !matches!(word, "this" | "super") {
                                changed |= bindings.containers.insert(word.to_string());
                            }
                            // A parameter or imported receiver is
                            // already outside this file: tainting
                            // its name cannot recall the object
                            // the caller or other module holds.
                            if bindings.params.contains(word)
                                || bindings.imported_names.contains(word)
                            {
                                let message = "storing invoke on a parameter or imported \
                                     object cannot be contract-checked; call invoke \
                                     directly or keep it in a local binding"
                                    .to_string();
                                if !bindings.errors.contains(&message) {
                                    bindings.errors.push(message);
                                    changed = true;
                                }
                            }
                            // Allowed only in pure statement position:
                            // `register(api.call = invoke)` escapes.
                            if assignment_is_pure(frontend, start) {
                                bindings.allow(span);
                            }
                        }
                    }
                    continue;
                }
            }
        }
        let Some((equals, length, _op_kind)) =
            plain_assignment_equals(masked, start, end, bindings)
        else {
            continue;
        };
        let rhs_start = equals + length;
        let Some((kind, span)) = classify_alias_rhs(
            frontend,
            rhs_start,
            statement_end(masked, rhs_start),
            bindings,
        ) else {
            continue;
        };
        // A class field `call = invoke` (or with a modifier) is
        // reached as `this.call(...)`; a plain statement assignment
        // at block level gets the same treatment fail-closed.
        let field_like = prev.is_some_and(|prev| matches!(bytes[prev], b'{' | b';' | b'}'))
            || prev_word(masked, start).is_some_and(|(word_start, word_end)| {
                matches!(
                    &masked[word_start..word_end],
                    "private"
                        | "public"
                        | "protected"
                        | "readonly"
                        | "static"
                        | "declare"
                        | "abstract"
                        | "override"
                        | "accessor"
                )
            });
        match kind {
            AliasKind::Callee => {
                changed |= bindings.callees.insert(word.to_string());
                if field_like {
                    changed |= bindings.member_props.insert(word.to_string());
                }
            }
            AliasKind::Namespace => {
                changed |= bindings.namespaces.insert(word.to_string());
                if field_like {
                    changed |= bindings.namespace_props.insert(word.to_string());
                }
            }
        }
        // `register(x = invoke)` / `return x = invoke`: the
        // assignment expression itself escapes, so the right-hand
        // side mention is not allowed and is rejected as a bare
        // reference. Pure declaration/statement assignments and
        // default parameters stay allowed.
        if assignment_is_pure(frontend, start) {
            bindings.allow(span);
        }
    }
    changed
}

/// Computed property assignment pass: `obj['call'] = invoke`.
fn discover_computed_assignments(frontend: &MaskedFrontend, bindings: &mut InvokeBindings) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut changed = false;
    for (open, byte) in bytes.iter().enumerate() {
        if *byte != b'[' || bindings.in_clause(open) {
            continue;
        }
        let member = prev_significant(masked, open).is_some_and(|prev| {
            is_ident_char(bytes[prev])
                || matches!(bytes[prev], b')' | b']' | b'\'' | b'"' | b'`' | b'.')
        });
        if !member {
            continue;
        }
        let Some(close) = matching_bracket(masked, open, b'[', b']') else {
            continue;
        };
        let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
        let Some((_, literal_end, prop)) = frontend.literal_at(inner_start) else {
            continue;
        };
        if *literal_end != inner_end {
            continue;
        }
        let prop = prop.clone();
        let Some(operator) = next_significant(masked, close + 1) else {
            continue;
        };
        let Some((length, op_kind)) = assign_op_at(masked, operator) else {
            continue;
        };
        if op_kind == AssignOp::Compound {
            continue;
        }
        let rhs_start = operator + length;
        if let Some((kind, span)) = classify_alias_rhs(
            frontend,
            rhs_start,
            statement_end(masked, rhs_start),
            bindings,
        ) {
            if !prop.bytes().all(|byte| byte.is_ascii_digit()) {
                changed |= match kind {
                    AliasKind::Callee => bindings.member_props.insert(prop),
                    AliasKind::Namespace => bindings.namespace_props.insert(prop),
                };
            }
            // Receiver root taint and pure-position allowance, as
            // in the member assignment pass. This pass also covers
            // receivers that are not plain identifiers
            // (`getObj()['call'] = invoke`).
            if let Some(lhs_start) = assignment_lhs_start(frontend, operator) {
                if let Some((root_start, root_end)) = next_word(masked, lhs_start) {
                    if root_start == lhs_start {
                        let root = &masked[root_start..root_end];
                        if !matches!(root, "this" | "super") {
                            changed |= bindings.containers.insert(root.to_string());
                        }
                        if bindings.params.contains(root) || bindings.imported_names.contains(root)
                        {
                            let message = "storing invoke on a parameter or imported \
                                 object cannot be contract-checked; call invoke \
                                 directly or keep it in a local binding"
                                .to_string();
                            if !bindings.errors.contains(&message) {
                                bindings.errors.push(message);
                                changed = true;
                            }
                        }
                    }
                }
                if assignment_is_pure(frontend, lhs_start) {
                    bindings.allow(span);
                }
            }
        }
    }
    changed
}

/// Brace/bracket groups carrying `invoke` or the namespace, plus
/// property names holding a nested container. A group bears when
/// a segment stores a callee/namespace, a tainted container, a
/// nested bearing group, or spreads one; a class body bears when
/// a field or `this.prop` assignment does.
fn bearing_groups(
    frontend: &MaskedFrontend,
    bindings: &InvokeBindings,
) -> (BTreeSet<usize>, BTreeSet<usize>, BTreeSet<String>) {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let classes = class_bodies(frontend, bindings);
    let class_by_open: std::collections::BTreeMap<usize, usize> = classes
        .iter()
        .enumerate()
        .map(|(index, class)| (class.open, index))
        .collect();
    let identifiers = frontend_identifiers(masked);
    let depths = bracket_depths(masked);
    let mut braces = brace_groups(masked);
    braces.sort_by_key(|(open, close)| close - open);
    let mut brackets = bracket_groups(masked);
    brackets.sort_by_key(|(open, close)| close - open);
    let mut bearing_braces: BTreeSet<usize> = BTreeSet::new();
    let mut bearing_brackets: BTreeSet<usize> = BTreeSet::new();
    let mut container_keys: BTreeSet<String> = BTreeSet::new();
    let tainted = &bindings.containers;
    let container_props = &bindings.container_props;
    let nested_bearing = |bearing_braces: &BTreeSet<usize>,
                          bearing_brackets: &BTreeSet<usize>,
                          start: usize,
                          end: usize| {
        bearing_braces
            .iter()
            .chain(bearing_brackets.iter())
            .any(|group| *group >= start && *group < end)
    };
    for &(open, close) in &braces {
        if bindings.in_clause(open) {
            continue;
        }
        let mut bearing = false;
        if class_by_open.contains_key(&open) {
            for &(word_start, word_end) in &identifiers {
                if word_start <= open || word_start >= close {
                    continue;
                }
                if &masked[word_start..word_end] == "this" {
                    let member = next_significant(masked, word_end)
                        .filter(|dot| bytes[*dot] == b'.')
                        .and_then(|dot| next_word(masked, dot + 1))
                        .and_then(|(prop_start, prop_end)| {
                            let operator = next_significant(masked, prop_end)?;
                            let (length, op_kind) = assign_op_at(masked, operator)?;
                            (op_kind != AssignOp::Compound).then_some((
                                prop_start,
                                prop_end,
                                operator + length,
                            ))
                        });
                    if let Some((prop_start, prop_end, rhs_start)) = member {
                        let rhs_end = expression_end(masked, rhs_start);
                        if classify_alias_rhs(frontend, rhs_start, rhs_end, bindings).is_some() {
                            bearing = true;
                        } else if nested_bearing(
                            &bearing_braces,
                            &bearing_brackets,
                            rhs_start,
                            rhs_end,
                        ) || contains_tainted_value(
                            frontend,
                            bindings,
                            tainted,
                            container_props,
                            rhs_start,
                            rhs_end,
                        ) {
                            bearing = true;
                            container_keys.insert(masked[prop_start..prop_end].to_string());
                        }
                    }
                    continue;
                }
                if depths[word_start] != depths[open + 1] {
                    continue;
                }
                let Some((equals, length, op_kind)) =
                    plain_assignment_equals(masked, word_start, word_end, bindings)
                else {
                    continue;
                };
                if op_kind == AssignOp::Compound {
                    continue;
                }
                let rhs_start = equals + length;
                let rhs_end = expression_end(masked, rhs_start);
                if classify_alias_rhs(frontend, rhs_start, rhs_end, bindings).is_some() {
                    bearing = true;
                } else if nested_bearing(&bearing_braces, &bearing_brackets, rhs_start, rhs_end)
                    || contains_tainted_value(
                        frontend,
                        bindings,
                        tainted,
                        container_props,
                        rhs_start,
                        rhs_end,
                    )
                {
                    bearing = true;
                    container_keys.insert(masked[word_start..word_end].to_string());
                }
            }
        } else {
            for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
                let (segment_start, segment_end) =
                    trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
                if segment_start >= segment_end {
                    continue;
                }
                if masked[segment_start..segment_end].starts_with("...") {
                    let rest = segment_start + 3;
                    let spreads_namespace =
                        next_word(masked, rest).is_some_and(|(word_start, word_end)| {
                            bindings.namespaces.contains(&masked[word_start..word_end])
                        });
                    if spreads_namespace
                        || nested_bearing(&bearing_braces, &bearing_brackets, rest, segment_end)
                        || contains_tainted_value(
                            frontend,
                            bindings,
                            tainted,
                            container_props,
                            rest,
                            segment_end,
                        )
                    {
                        bearing = true;
                    }
                    continue;
                }
                // An object method storing on `this`
                // (`{ m() { this.call = invoke; } }`) makes the
                // object carry invoke exactly like a class field;
                // without this the assembled object could be
                // exported with the property name unseen.
                for (word_start, word_end) in
                    frontend_identifiers(&masked[segment_start..segment_end])
                {
                    let (word_start, word_end) =
                        (segment_start + word_start, segment_start + word_end);
                    if &masked[word_start..word_end] != "this" {
                        continue;
                    }
                    let member = next_significant(masked, word_end)
                        .filter(|dot| bytes[*dot] == b'.')
                        .and_then(|dot| next_word(masked, dot + 1))
                        .and_then(|(prop_start, prop_end)| {
                            let operator = next_significant(masked, prop_end)?;
                            let (length, op_kind) = assign_op_at(masked, operator)?;
                            (op_kind != AssignOp::Compound).then_some((
                                prop_start,
                                prop_end,
                                operator + length,
                            ))
                        });
                    if let Some((prop_start, prop_end, rhs_start)) = member {
                        let rhs_end = expression_end(masked, rhs_start);
                        if classify_alias_rhs(frontend, rhs_start, rhs_end, bindings).is_some() {
                            bearing = true;
                        } else if nested_bearing(
                            &bearing_braces,
                            &bearing_brackets,
                            rhs_start,
                            rhs_end,
                        ) || contains_tainted_value(
                            frontend,
                            bindings,
                            tainted,
                            container_props,
                            rhs_start,
                            rhs_end,
                        ) {
                            bearing = true;
                            container_keys.insert(masked[prop_start..prop_end].to_string());
                        }
                    }
                }
                match segment_key_separator(masked, segment_start, segment_end) {
                    Some((separator, true)) => {
                        let value_start = separator + 1;
                        if classify_alias_rhs(frontend, value_start, segment_end, bindings)
                            .is_some()
                        {
                            bearing = true;
                        } else if nested_bearing(
                            &bearing_braces,
                            &bearing_brackets,
                            value_start,
                            segment_end,
                        ) || contains_tainted_value(
                            frontend,
                            bindings,
                            tainted,
                            container_props,
                            value_start,
                            segment_end,
                        ) {
                            bearing = true;
                            if let Some(key) = segment_key_name(frontend, segment_start, separator)
                            {
                                container_keys.insert(key);
                            }
                        }
                    }
                    Some((separator, false)) => {
                        if let Some((word_start, word_end)) = next_word(masked, segment_start)
                            .filter(|(_, word_end)| *word_end <= separator)
                        {
                            let name = &masked[word_start..word_end];
                            if bindings.callees.contains(name)
                                || bindings.namespaces.contains(name)
                                || bindings.member_props.contains(name)
                                || bindings.namespace_props.contains(name)
                                || tainted.contains(name)
                            {
                                bearing = true;
                                if tainted.contains(name) {
                                    container_keys.insert(name.to_string());
                                }
                            }
                        }
                    }
                    None => {
                        if let Some((word_start, word_end)) = next_word(masked, segment_start)
                            .filter(|(_, word_end)| *word_end == segment_end)
                        {
                            let name = &masked[word_start..word_end];
                            if bindings.callees.contains(name)
                                || bindings.namespaces.contains(name)
                                || bindings.member_props.contains(name)
                                || bindings.namespace_props.contains(name)
                                || tainted.contains(name)
                            {
                                bearing = true;
                                if tainted.contains(name) {
                                    container_keys.insert(name.to_string());
                                }
                            }
                        } else if contains_tainted_value(
                            frontend,
                            bindings,
                            tainted,
                            container_props,
                            segment_start,
                            segment_end,
                        ) {
                            bearing = true;
                        }
                    }
                }
            }
        }
        if bearing {
            bearing_braces.insert(open);
        }
    }
    for &(open, close) in &brackets {
        if bindings.in_clause(open) || !bracket_is_array_like(masked, open) {
            continue;
        }
        let mut bearing = false;
        for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
            let (segment_start, segment_end) =
                trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
            if segment_start >= segment_end {
                continue;
            }
            if classify_alias_rhs(frontend, segment_start, segment_end, bindings).is_some()
                || nested_bearing(
                    &bearing_braces,
                    &bearing_brackets,
                    segment_start,
                    segment_end,
                )
                || contains_tainted_value(
                    frontend,
                    bindings,
                    tainted,
                    container_props,
                    segment_start,
                    segment_end,
                )
            {
                bearing = true;
            }
        }
        if bearing {
            bearing_brackets.insert(open);
        }
    }
    (bearing_braces, bearing_brackets, container_keys)
}

/// Whether `masked[start..end]` is a member extraction from a
/// tainted container (`arr[0]`, `api.nested`, `obj.nested.deep`),
/// whose value may itself be `invoke`.
fn is_extraction_rhs(
    frontend: &MaskedFrontend,
    bindings: &InvokeBindings,
    start: usize,
    end: usize,
) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let (start, end) = trimmed_span(masked, start, end);
    let Some((root_start, root_end)) = next_word(masked, start).filter(|(s, _)| *s == start) else {
        return false;
    };
    let root = &masked[root_start..root_end];
    let mut rooted = bindings.containers.contains(root) || bindings.extracted.contains(root);
    let mut cursor = root_end;
    let mut segments = 0usize;
    let mut final_name: Option<String> = None;
    loop {
        let Some(next) = next_significant(masked, cursor) else {
            break;
        };
        if next >= end {
            break;
        }
        let optional_dot = bytes[next] == b'?' && bytes.get(next + 1) == Some(&b'.');
        if bytes[next] == b'.' || optional_dot {
            let dot = if optional_dot { next + 1 } else { next };
            if let Some((prop_start, prop_end)) = next_word(masked, dot + 1) {
                let prop = &masked[prop_start..prop_end];
                if bindings.container_props.contains(prop) {
                    rooted = true;
                }
                final_name = Some(prop.to_string());
                segments += 1;
                cursor = prop_end;
                continue;
            }
            let Some(open) = next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')
            else {
                return false;
            };
            let Some(close) = matching_bracket(masked, open, b'[', b']') else {
                return false;
            };
            final_name = computed_segment(frontend, open, close).name;
            segments += 1;
            cursor = close + 1;
            continue;
        }
        if bytes[next] == b'[' {
            let Some(close) = matching_bracket(masked, next, b'[', b']') else {
                return false;
            };
            final_name = computed_segment(frontend, next, close).name;
            segments += 1;
            cursor = close + 1;
            continue;
        }
        break;
    }
    rooted
        && segments > 0
        && trimmed_span(masked, cursor, end).0 >= end
        && !final_name.is_some_and(|name| {
            bindings.member_props.contains(&name) || bindings.namespace_props.contains(&name)
        })
}

/// Container discovery pass: taint names carrying `invoke` inside
/// a container, however assembled — literal, member assignment,
/// destructuring (including rest), array/for-of extraction,
/// default parameter — so export/pass/return checks and dynamic
/// destructuring rejection have a taint set to work from.
fn discover_containers(frontend: &MaskedFrontend, bindings: &mut InvokeBindings) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut changed = false;
    let (bearing_braces, bearing_brackets, container_keys) = bearing_groups(frontend, bindings);
    for key in container_keys {
        changed |= bindings.container_props.insert(key);
    }
    let bearing_in = |start: usize, end: usize| {
        bearing_braces
            .iter()
            .chain(bearing_brackets.iter())
            .any(|group| *group >= start && *group < end)
    };
    let containers_snapshot = bindings.containers.clone();
    let container_props_snapshot = bindings.container_props.clone();
    for class in class_bodies(frontend, bindings) {
        if bearing_braces.contains(&class.open) {
            if let Some(name) = &class.name {
                changed |= bindings.containers.insert(name.clone());
            }
        }
    }
    let identifiers = frontend_identifiers(masked);
    for &(word_start, word_end) in &identifiers {
        if bindings.in_clause(word_start)
            || prev_significant(masked, word_start).is_some_and(|prev| bytes[prev] == b'.')
        {
            continue;
        }
        let Some((equals, length, op_kind)) =
            plain_assignment_equals(masked, word_start, word_end, bindings)
        else {
            continue;
        };
        if op_kind == AssignOp::Compound {
            continue;
        }
        let rhs_start = equals + length;
        let rhs_end = expression_end(masked, rhs_start);
        if bearing_in(rhs_start, rhs_end)
            || contains_tainted_value(
                frontend,
                bindings,
                &containers_snapshot,
                &container_props_snapshot,
                rhs_start,
                rhs_end,
            )
        {
            let name = masked[word_start..word_end].to_string();
            if !bindings.callees.contains(&name) && !bindings.namespaces.contains(&name) {
                changed |= bindings.containers.insert(name.clone());
                let (rhs_trimmed_start, rhs_trimmed_end) = trimmed_span(masked, rhs_start, rhs_end);
                let extracted_alias =
                    next_word(masked, rhs_trimmed_start).is_some_and(|(alias_start, alias_end)| {
                        alias_start == rhs_trimmed_start
                            && alias_end == rhs_trimmed_end
                            && bindings.extracted.contains(&masked[alias_start..alias_end])
                    });
                if extracted_alias || is_extraction_rhs(frontend, bindings, rhs_start, rhs_end) {
                    changed |= bindings.extracted.insert(name);
                }
            }
        }
    }
    for &(word_start, word_end) in &identifiers {
        if bindings.in_clause(word_start)
            || prev_significant(masked, word_start).is_some_and(|prev| bytes[prev] == b'.')
        {
            continue;
        }
        let Some((segments, operator, length, op_kind)) =
            parse_member_assignment(frontend, word_start, word_end)
        else {
            continue;
        };
        if op_kind == AssignOp::Compound {
            continue;
        }
        let rhs_start = operator + length;
        let rhs_end = expression_end(masked, rhs_start);
        if bearing_in(rhs_start, rhs_end)
            || contains_tainted_value(
                frontend,
                bindings,
                &containers_snapshot,
                &container_props_snapshot,
                rhs_start,
                rhs_end,
            )
        {
            let root = &masked[word_start..word_end];
            if !matches!(root, "this" | "super") {
                changed |= bindings.containers.insert(root.to_string());
            }
            for segment in &segments {
                if let Some(name) = &segment.name {
                    if !segment.numeric {
                        changed |= bindings.container_props.insert(name.clone());
                    }
                }
            }
        }
    }
    let mut groups = brace_groups(masked);
    groups.extend(bracket_groups(masked));
    for (open, close) in groups {
        if bindings.in_clause(open) {
            continue;
        }
        let source = match next_significant(masked, close + 1) {
            Some(next)
                if bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>')) =>
            {
                Some(next + 1)
            }
            _ => next_word(masked, close + 1)
                .filter(|span| word_is(masked, Some(*span), "of"))
                .map(|(_, word_end)| word_end),
        };
        let Some(source_start) = source else {
            continue;
        };
        let source_end = expression_end(masked, source_start);
        let qualified = bearing_in(source_start, source_end)
            || contains_tainted_value(
                frontend,
                bindings,
                &containers_snapshot,
                &container_props_snapshot,
                source_start,
                source_end,
            )
            || classify_alias_rhs(frontend, source_start, source_end, bindings)
                .is_some_and(|(kind, _)| matches!(kind, AliasKind::Namespace));
        if !qualified {
            continue;
        }
        if bytes[open] == b'{' {
            for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
                let (segment_start, segment_end) =
                    trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
                if segment_start >= segment_end {
                    continue;
                }
                if let Some((separator, true)) =
                    segment_key_separator(masked, segment_start, segment_end)
                {
                    if segment_key_name(frontend, segment_start, separator).is_none()
                        && masked[segment_start..separator]
                            .trim_start()
                            .starts_with('[')
                    {
                        let message = "destructuring a value carrying invoke with a \
                             dynamic computed key cannot be contract-checked; \
                             destructure by name"
                            .to_string();
                        if !bindings.errors.contains(&message) {
                            bindings.errors.push(message);
                            changed = true;
                        }
                    }
                }
            }
        }
        let mut bound = Vec::new();
        collect_pattern_bindings(frontend, open, close, &mut bound);
        for name in bound {
            if !bindings.callees.contains(&name) && !bindings.namespaces.contains(&name) {
                changed |= bindings.containers.insert(name.clone());
                changed |= bindings.extracted.insert(name);
            }
        }
    }
    for &(word_start, word_end) in &identifiers {
        if &masked[word_start..word_end] != "of"
            || prev_significant(masked, word_start).is_some_and(|prev| bytes[prev] == b'.')
        {
            continue;
        }
        let Some((name_start, name_end)) = prev_word(masked, word_start) else {
            continue;
        };
        if matches!(&masked[name_start..name_end], "const" | "let" | "var") {
            continue;
        }
        let source_end = expression_end(masked, word_end);
        if bearing_in(word_end, source_end)
            || contains_tainted_value(
                frontend,
                bindings,
                &containers_snapshot,
                &container_props_snapshot,
                word_end,
                source_end,
            )
        {
            let name = masked[name_start..name_end].to_string();
            if !bindings.callees.contains(&name) && !bindings.namespaces.contains(&name) {
                changed |= bindings.containers.insert(name.clone());
                changed |= bindings.extracted.insert(name);
            }
        }
    }
    changed
}

fn discover_invoke_bindings(frontend: &MaskedFrontend) -> InvokeBindings {
    let mut bindings = InvokeBindings::default();
    bindings.callees.insert("invoke".to_string());
    bindings.member_props.insert("invoke".to_string());
    discover_static_bindings(frontend, &mut bindings);
    // Alias chains (`const a = invoke; const b = a;`) and
    // member-property aliases feed each other; iterate to a
    // fixpoint. Each pass only grows the name sets.
    loop {
        let mut changed = false;
        changed |= discover_destructuring(frontend, &mut bindings);
        changed |= discover_object_properties(frontend, &mut bindings);
        changed |= discover_assignments(frontend, &mut bindings);
        changed |= discover_computed_assignments(frontend, &mut bindings);
        changed |= discover_containers(frontend, &mut bindings);
        if !changed {
            break;
        }
    }
    bindings
}

/// End of the expression starting at `start`: the first top-level
/// `,`/`;`, an unmatched closing bracket, or a new statement after
/// a newline (ASI).
fn expression_end(masked: &str, start: usize) -> usize {
    let bytes = masked.as_bytes();
    let mut depth = 0i32;
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    return index;
                }
                depth -= 1;
            }
            b',' | b';' if depth == 0 => return index,
            b'\n' if depth == 0 => {
                let prev = prev_significant(masked, index);
                let operator_before = prev.is_some_and(|prev| {
                    matches!(
                        bytes[prev],
                        b'=' | b','
                            | b'.'
                            | b'?'
                            | b':'
                            | b'|'
                            | b'&'
                            | b'+'
                            | b'-'
                            | b'*'
                            | b'/'
                            | b'%'
                            | b'('
                            | b'['
                            | b'{'
                    )
                });
                if !operator_before
                    && next_word(masked, index).is_some_and(|(word_start, word_end)| {
                        matches!(
                            &masked[word_start..word_end],
                            "const"
                                | "let"
                                | "var"
                                | "export"
                                | "function"
                                | "class"
                                | "return"
                                | "import"
                        )
                    })
                {
                    return index;
                }
            }
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

/// Bracket nesting depth before each byte index.
fn bracket_depths(masked: &str) -> Vec<i32> {
    let mut depths = Vec::with_capacity(masked.len() + 1);
    let mut depth = 0i32;
    for byte in masked.bytes() {
        depths.push(depth);
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    depths.push(depth);
    depths
}

/// Innermost bracket pair enclosing `pos`, as (open byte, open,
/// close).
fn enclosing_pair(masked: &str, pos: usize) -> Option<(u8, usize, usize)> {
    let bytes = masked.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    for (index, byte) in bytes.iter().enumerate().take(pos.min(bytes.len())) {
        match byte {
            b'(' | b'[' | b'{' => stack.push((*byte, index)),
            b')' | b']' | b'}' => {
                let open = match byte {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                if stack.last().is_some_and(|(top, _)| *top == open) {
                    stack.pop();
                }
            }
            _ => {}
        }
    }
    let (open_byte, open) = stack.pop()?;
    let close_byte = match open_byte {
        b'(' => b')',
        b'[' => b']',
        _ => b'}',
    };
    matching_bracket(masked, open, open_byte, close_byte).map(|close| (open_byte, open, close))
}

/// Whether the paren opening at `open` is a parameter list
/// (`f({ call }) { ... }`, `({ call }) => ...`, `catch ({ call })`)
/// rather than a call or grouping paren.
fn paren_is_param_list(masked: &str, open: usize) -> bool {
    let bytes = masked.as_bytes();
    if prev_word(masked, open).is_some_and(|(word_start, word_end)| {
        matches!(
            &masked[word_start..word_end],
            "if" | "for" | "while" | "switch" | "with"
        )
    }) {
        return false;
    }
    let Some(close) = matching_bracket(masked, open, b'(', b')') else {
        return false;
    };
    let Some(after) = next_significant(masked, close + 1) else {
        return false;
    };
    if masked[after..].starts_with("=>") || bytes[after] == b':' {
        return true;
    }
    // A method/function body brace on the same line; a block after
    // a newline is a separate statement, not a body.
    bytes[after] == b'{' && !masked[close..after].contains('\n')
}

/// Whether the paren opening at `open` is a call argument list.
fn paren_is_call(masked: &str, open: usize) -> bool {
    if paren_is_param_list(masked, open) {
        return false;
    }
    let bytes = masked.as_bytes();
    let Some(prev) = prev_significant(masked, open) else {
        return false;
    };
    if is_ident_char(bytes[prev]) {
        return !prev_word(masked, open).is_some_and(|(word_start, word_end)| {
            matches!(
                &masked[word_start..word_end],
                "return"
                    | "typeof"
                    | "case"
                    | "delete"
                    | "void"
                    | "in"
                    | "of"
                    | "instanceof"
                    | "yield"
                    | "await"
                    | "else"
                    | "do"
                    | "throw"
                    | "if"
                    | "for"
                    | "while"
                    | "switch"
                    | "catch"
                    | "with"
                    | "function"
                    | "class"
                    | "new"
            )
        });
    }
    matches!(bytes[prev], b')' | b']' | b'\'' | b'"' | b'`' | b'.')
}

/// Bracket groups in the file as (open, close) spans.
fn bracket_groups(masked: &str) -> Vec<(usize, usize)> {
    masked
        .bytes()
        .enumerate()
        .filter(|(_, byte)| *byte == b'[')
        .filter_map(|(open, _)| {
            matching_bracket(masked, open, b'[', b']').map(|close| (open, close))
        })
        .collect()
}

/// Whether the bracket opening at `open` starts an array literal
/// or destructuring pattern, rather than a computed member access.
fn bracket_is_array_like(masked: &str, open: usize) -> bool {
    let bytes = masked.as_bytes();
    match prev_significant(masked, open) {
        None => true,
        Some(prev) => {
            !is_ident_char(bytes[prev])
                && !matches!(bytes[prev], b')' | b']' | b'\'' | b'"' | b'`' | b'.')
        }
    }
}

struct ClassBody {
    keyword: usize,
    name: Option<String>,
    open: usize,
    close: usize,
    exported: bool,
}

/// Class declarations/expressions in the file with their body
/// spans, so a class field holding `invoke` can be treated as a
/// container carrying it (issue #330).
fn class_bodies(frontend: &MaskedFrontend, bindings: &InvokeBindings) -> Vec<ClassBody> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let mut classes = Vec::new();
    for (start, end) in frontend_identifiers(masked) {
        if &masked[start..end] != "class" || bindings.in_clause(start) {
            continue;
        }
        if prev_significant(masked, start).is_some_and(|prev| bytes[prev] == b'.') {
            continue;
        }
        let name = next_word(masked, end)
            .filter(|(name_start, name_end)| {
                !matches!(&masked[*name_start..*name_end], "extends" | "implements")
            })
            .map(|(name_start, name_end)| masked[name_start..name_end].to_string());
        // Body brace: first top-level `{` after the keyword,
        // skipping heritage expressions and generic parameters.
        let mut depth = 0i32;
        let mut angle = 0i32;
        let mut index = end;
        let mut open = None;
        while index < bytes.len() {
            match bytes[index] {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b'<' if depth == 0
                    && prev_significant(masked, index)
                        .is_some_and(|prev| is_ident_char(bytes[prev]) || bytes[prev] == b'>') =>
                {
                    angle += 1;
                }
                b'>' if depth == 0 && angle > 0 && bytes[index - 1] != b'=' => angle -= 1,
                b'{' if depth == 0 && angle == 0 => {
                    open = Some(index);
                    break;
                }
                b';' if depth == 0 && angle == 0 => break,
                _ => {}
            }
            index += 1;
        }
        let Some(open) = open else {
            continue;
        };
        let Some(close) = matching_bracket(masked, open, b'{', b'}') else {
            continue;
        };
        let exported = [
            prev_word(masked, start),
            prev_word(masked, start).and_then(|(word_start, _)| prev_word(masked, word_start)),
        ]
        .into_iter()
        .flatten()
        .any(|(word_start, word_end)| {
            matches!(&masked[word_start..word_end], "export" | "default")
        });
        classes.push(ClassBody {
            keyword: start,
            name,
            open,
            close,
            exported,
        });
    }
    classes
}

/// Binding names introduced by a destructuring pattern group
/// (`{ api: nested, call, ...rest }`, `[item, { nested }]`).
/// Member targets and default-value expressions bind nothing here.
fn collect_pattern_bindings(
    frontend: &MaskedFrontend,
    open: usize,
    close: usize,
    out: &mut Vec<String>,
) {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
        let (segment_start, segment_end) =
            trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
        if segment_start >= segment_end {
            continue;
        }
        if masked[segment_start..segment_end].starts_with("...") {
            if let Some((name_start, name_end)) = next_word(masked, segment_start + 3) {
                out.push(masked[name_start..name_end].to_string());
            }
            continue;
        }
        if bytes[open] == b'{' {
            match segment_key_separator(masked, segment_start, segment_end) {
                Some((separator, true)) => {
                    let (value_start, value_end) = trimmed_span(masked, separator + 1, segment_end);
                    if value_start < value_end && matches!(bytes[value_start], b'{' | b'[') {
                        let close_byte = if bytes[value_start] == b'{' {
                            b'}'
                        } else {
                            b']'
                        };
                        if let Some(nested_close) =
                            matching_bracket(masked, value_start, bytes[value_start], close_byte)
                        {
                            collect_pattern_bindings(frontend, value_start, nested_close, out);
                        }
                    } else if let Some((name_start, name_end)) = next_word(masked, value_start) {
                        let rest = trimmed_span(masked, name_end, value_end);
                        if rest.0 >= rest.1 || bytes[rest.0] == b'=' {
                            out.push(masked[name_start..name_end].to_string());
                        }
                    }
                }
                Some((separator, false)) => {
                    if let Some((name_start, name_end)) = next_word(masked, segment_start)
                        .filter(|(_, name_end)| *name_end <= separator)
                    {
                        out.push(masked[name_start..name_end].to_string());
                    }
                }
                None => {
                    if let Some((name_start, name_end)) = next_word(masked, segment_start)
                        .filter(|(_, name_end)| *name_end == segment_end)
                    {
                        out.push(masked[name_start..name_end].to_string());
                    }
                }
            }
        } else if matches!(bytes[segment_start], b'{' | b'[') {
            let close_byte = if bytes[segment_start] == b'{' {
                b'}'
            } else {
                b']'
            };
            if let Some(nested_close) =
                matching_bracket(masked, segment_start, bytes[segment_start], close_byte)
            {
                collect_pattern_bindings(frontend, segment_start, nested_close, out);
            }
        } else if let Some((name_start, name_end)) = next_word(masked, segment_start) {
            let rest = trimmed_span(masked, name_end, segment_end);
            if rest.0 >= rest.1 || bytes[rest.0] == b'=' {
                out.push(masked[name_start..name_end].to_string());
            }
        }
    }
}

/// Whether `masked[start..end]` mentions a tainted container as a
/// value: the container itself, a known container property of it
/// (`api.nested`), or an element extracted from it (`arr[0]`).
/// Extracting a checked property (`api.call`, `api['call']`) is
/// not a container value.
fn contains_tainted_value(
    frontend: &MaskedFrontend,
    bindings: &InvokeBindings,
    tainted: &BTreeSet<String>,
    container_props: &BTreeSet<String>,
    start: usize,
    end: usize,
) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    if start >= end {
        return false;
    }
    for (word_start, word_end) in frontend_identifiers(&masked[start..end]) {
        let (word_start, word_end) = (start + word_start, start + word_end);
        let name = &masked[word_start..word_end];
        let member = prev_significant(masked, word_start).is_some_and(|prev| bytes[prev] == b'.');
        if member {
            if container_props.contains(name)
                && !next_significant(masked, word_end).is_some_and(|next| {
                    bytes[next] == b'.' || bytes[next] == b'[' || masked[next..].starts_with("?.")
                })
            {
                return true;
            }
            continue;
        }
        if !tainted.contains(name) || bindings.in_clause(word_start) {
            continue;
        }
        // Boolean/string projections do not transfer the container.
        if prev_word(masked, word_start).is_some_and(|(prev_start, prev_end)| {
            matches!(&masked[prev_start..prev_end], "typeof" | "void")
        }) || prev_significant(masked, word_start).is_some_and(|prev| {
            (bytes[prev] == b'!' && bytes.get(prev + 1) != Some(&b'='))
                || (bytes[prev] == b'='
                    && prev > 0
                    && matches!(bytes[prev - 1], b'=' | b'!' | b'<' | b'>'))
        }) {
            continue;
        }
        let Some(next) = next_significant(masked, word_end) else {
            return true;
        };
        if masked[next..].starts_with("==") || masked[next..].starts_with("!=") {
            continue;
        }
        if bytes[next] == b'.' || masked[next..].starts_with("?.") {
            let dot = if bytes[next] == b'.' { next } else { next + 1 };
            if let Some((prop_start, prop_end)) = next_word(masked, dot + 1) {
                if container_props.contains(&masked[prop_start..prop_end]) {
                    return true;
                }
                continue;
            }
            // `api?.['nested']` / `api?.[0]`: fall through to the
            // computed-access handling below.
            let Some(open) = next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')
            else {
                return true;
            };
            if computed_extraction_is_container(frontend, container_props, open) {
                return true;
            }
            continue;
        }
        if bytes[next] == b'[' {
            if computed_extraction_is_container(frontend, container_props, next) {
                return true;
            }
            continue;
        }
        return true;
    }
    false
}

/// Whether a computed access `['nested']` / `[0]` / `[method]` on
/// a tainted container can extract a nested container, rather
/// than a statically checked property such as `['call']`.
fn computed_extraction_is_container(
    frontend: &MaskedFrontend,
    container_props: &BTreeSet<String>,
    open: usize,
) -> bool {
    let masked = &frontend.masked;
    let Some(close) = matching_bracket(masked, open, b'[', b']') else {
        return true;
    };
    let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
    if let Some((_, literal_end, value)) = frontend.literal_at(inner_start) {
        if *literal_end == inner_end {
            return container_props.contains(value);
        }
    }
    // Numeric index or dynamic key: the element is unknown.
    true
}

/// Whether a module path can carry code the scanner must read:
/// a frontend source/test extension, no extension, or a glob
/// pattern that can match code. Assets (`.css`, `.png`, `.json`)
/// referenced through `new URL(...)` / `import.meta.glob(...)`
/// are not code.
fn specifier_is_code_like(path: &str) -> bool {
    // Vite query suffixes (`worker.ts?worker`, `x.ts?url`) do
    // not change the shipped file's extension.
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let last = path.rsplit('/').next().unwrap_or(path);
    if last.contains('*') {
        // `*.ts`, `*.{ts,tsx}` and bare `*` can match code;
        // `*.css` cannot.
        return !last.contains('.')
            || FRONTEND_SOURCE_EXTENSIONS
                .iter()
                .any(|extension| last.to_ascii_lowercase().contains(extension))
            || last.to_ascii_lowercase().contains("test")
            || last.to_ascii_lowercase().contains("spec");
    }
    let extension = frontend_extension(last);
    extension.is_empty()
        || FRONTEND_SOURCE_EXTENSIONS.contains(&extension.as_str())
        || is_frontend_test_file(last)
        || matches!(extension.as_str(), "test" | "spec")
}

/// Expand the first alternation in a glob pattern
/// (`./{../shared,x}/*.ts`, `./@(a|../b)/*.ts`, `./[.][.]/*.ts`,
/// `./?./*.ts`) into the patterns it can match, so each is
/// resolved on its own instead of judging only the static
/// prefix before the alternation. `None` when the pattern has
/// no alternation this scanner expands.
fn expand_glob_alternative(path: &str) -> Option<Vec<String>> {
    let bytes = path.as_bytes();
    // Brace alternation `{a,b}` (no nesting).
    if let Some(open) = path.find('{') {
        if let Some(close) = path[open..].find('}').map(|offset| open + offset) {
            let inner = &path[open + 1..close];
            if inner.contains(',') && !inner.contains('{') {
                return Some(
                    inner
                        .split(',')
                        .map(|alternative| {
                            format!("{}{}{}", &path[..open], alternative, &path[close + 1..])
                        })
                        .collect(),
                );
            }
        }
    }
    // Extglob alternation `@(a|b)` / `+(a|b)` / `*(a|b)` / `?(a|b)`.
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(byte, b'@' | b'+' | b'*' | b'?') && bytes.get(index + 1) == Some(&b'(') {
            if let Some(close) = path[index + 2..].find(')').map(|offset| index + 2 + offset) {
                let inner = &path[index + 2..close];
                if inner.contains('|') {
                    return Some(
                        inner
                            .split('|')
                            .map(|alternative| {
                                format!("{}{}{}", &path[..index], alternative, &path[close + 1..])
                            })
                            .collect(),
                    );
                }
            }
        }
    }
    // Character class `[abc]` / `[.]`: expand a simple list;
    // a range or negated class is checked as both `.` and a
    // plain name segment.
    if let Some(open) = path.find('[') {
        if let Some(close) = path[open..].find(']').map(|offset| open + offset) {
            let inner = &path[open + 1..close];
            if !inner.is_empty() && !inner.contains('/') {
                let alternatives: Vec<String> =
                    if inner.starts_with(['!', '^']) || inner.contains('-') {
                        vec![".".to_string(), "x".to_string()]
                    } else {
                        inner.chars().map(|ch| ch.to_string()).collect()
                    };
                return Some(
                    alternatives
                        .into_iter()
                        .map(|alternative| {
                            format!("{}{}{}", &path[..open], alternative, &path[close + 1..])
                        })
                        .collect(),
                );
            }
        }
    }
    // A `?` that can complete a `..` segment (`?./`, `.?/`).
    for segment in ["?./", ".?/"] {
        if let Some(at) = path.find(segment) {
            return Some(vec![
                format!("{}../{}", &path[..at], &path[at + 3..]),
                format!("{}x/{}", &path[..at], &path[at + 3..]),
            ]);
        }
    }
    None
}

/// Resolve one module specifier against the importing file and
/// reject it when it leaves `apps/web/src` or ships a test file.
/// Glob patterns are judged by their static directory prefix.
fn check_module_path(source: &str, source_dir: &[&str], module: &str, glob: bool) -> Result<()> {
    let path = module
        .split(['?', '#'])
        .next()
        .unwrap_or(module)
        .replace('\\', "/")
        .replace("%2e", ".")
        .replace("%2E", ".")
        .replace("%2f", "/")
        .replace("%2F", "/")
        .replace("%5c", "/")
        .replace("%5C", "/");
    let relative = path.starts_with("./") || path.starts_with("../") || path == "." || path == "..";
    let absolute = path.starts_with('/');
    let alias = path.starts_with("@/");
    if !relative && !absolute && !alias {
        return Ok(());
    }
    if glob {
        // A negated extglob matches the complement of its list,
        // which this scanner cannot enumerate.
        if path.contains("!(") {
            bail!(
                "{source}: glob '{module}' cannot be contract-checked; use a \
                 literal pattern under apps/web/src"
            );
        }
        if let Some(expanded) = expand_glob_alternative(&path) {
            for alternative in expanded {
                check_module_path(source, source_dir, &alternative, true)?;
            }
            return Ok(());
        }
    }
    if path.split('/').any(|segment| {
        let lower = segment.to_ascii_lowercase();
        lower.contains(".test.")
            || lower.contains(".spec.")
            || lower.ends_with(".test")
            || lower.ends_with(".spec")
    }) {
        bail!(
            "{source}: importing '{module}' ships a test file that the IPC \
             contract scanner does not read; move the shared code out of \
             the test file"
        );
    }
    let mut resolved: Vec<String> = if relative {
        source_dir
            .iter()
            .map(|segment| segment.to_string())
            .collect()
    } else if absolute {
        vec!["apps".to_string(), "web".to_string()]
    } else {
        vec!["apps".to_string(), "web".to_string(), "src".to_string()]
    };
    let segments: Vec<&str> = if alias {
        path[2..].split('/').collect()
    } else {
        path.split('/').collect()
    };
    for segment in segments {
        if glob && segment.contains(['*', '?', '[', '{']) {
            break;
        }
        match segment {
            "" | "." => {}
            ".." => {
                if resolved.last().is_some_and(|last| last != "..") {
                    resolved.pop();
                } else {
                    resolved.push("..".to_string());
                }
            }
            other => resolved.push(other.to_string()),
        }
    }
    // A glob rooted at `apps/web/src` itself (`../*.ts` from
    // `src/lib`) only matches scanned files; a plain specifier
    // must name a file under `src`.
    let inside_src = resolved.len() >= 3
        && resolved[0] == "apps"
        && resolved[1] == "web"
        && resolved[2] == "src"
        && (glob || resolved.len() > 3);
    if !inside_src {
        bail!(
            "{source}: importing '{module}' resolves outside apps/web/src, \
             where the IPC contract scanner does not read; move it under \
             apps/web/src"
        );
    }
    Ok(())
}

/// Top-level `+` operands in `masked[start..end]`.
fn split_top_level_plus(masked: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let bytes = masked.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut part_start = start;
    let mut index = start;
    while index < end {
        match bytes[index] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'+' if depth == 0
                && bytes.get(index + 1) != Some(&b'+')
                && bytes.get(index + 1) != Some(&b'=')
                && (index == start || bytes[index - 1] != b'+') =>
            {
                parts.push((part_start, index));
                part_start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    parts.push((part_start, end));
    parts
}

/// Static value of a specifier expression: a plain literal or a
/// concatenation of literals (`'./' + '../../shared'`). A
/// concatenation or interpolated template with a path-like static
/// part and a dynamic part cannot be checked and is rejected; a
/// wholly dynamic expression keeps the existing behaviour.
fn specifier_expression_value(
    source: &str,
    frontend: &MaskedFrontend,
    text: &str,
    start: usize,
    end: usize,
) -> Result<Option<String>> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let (mut start, mut end) = trimmed_span(masked, start, end);
    while start < end && bytes[start] == b'(' {
        let Some(close) = matching_bracket(masked, start, b'(', b')') else {
            break;
        };
        if close + 1 != end {
            break;
        }
        let trimmed = trimmed_span(masked, start + 1, close);
        start = trimmed.0;
        end = trimmed.1;
    }
    if start >= end {
        return Ok(None);
    }
    if let Some((_, literal_end, value)) = frontend.literal_at(start) {
        if *literal_end == end {
            return Ok(Some(value.clone()));
        }
    }
    if bytes[start] == b'`' && frontend.literal_at(start).is_none() {
        // Interpolated template: `import(`./pages/${name}`)`.
        let original = &text[start..end.min(text.len())];
        if let Some(interpolation) = original.find("${") {
            let static_part = &original[..interpolation];
            if static_part.contains('/') || static_part.contains('.') {
                bail!(
                    "{source}: a dynamic module specifier cannot be \
                     contract-checked; use a string literal under \
                     apps/web/src"
                );
            }
        }
        return Ok(None);
    }
    let parts = split_top_level_plus(masked, start, end);
    if parts.len() > 1 {
        let mut joined = String::new();
        let mut all_literal = true;
        let mut path_like = false;
        for (part_start, part_end) in parts {
            let (part_start, part_end) = trimmed_span(masked, part_start, part_end);
            match frontend
                .literal_at(part_start)
                .filter(|(_, literal_end, _)| *literal_end == part_end)
            {
                Some((_, _, value)) => {
                    path_like |= value.contains('/') || value.contains('.');
                    joined.push_str(value);
                }
                None => all_literal = false,
            }
        }
        if all_literal {
            return Ok(Some(joined));
        }
        if path_like {
            bail!(
                "{source}: a dynamic module specifier cannot be \
                 contract-checked; use a string literal under \
                 apps/web/src"
            );
        }
    }
    Ok(None)
}

/// Module specifiers in one frontend file must stay inside
/// `apps/web/src`: a relative import escaping `src` (or importing
/// a `.test.`/`.spec.` file, which the collector excludes) would
/// ship code the IPC contract scanner never reads (issue #330).
/// The same applies to `import.meta.glob`, worker entry points
/// (`new Worker(...)`, `new URL(..., import.meta.url)`,
/// `importScripts(...)`) and concatenated dynamic specifiers.
fn check_module_specifiers(source: &str, frontend: &MaskedFrontend, text: &str) -> Result<()> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let source_dir: Vec<&str> = match source.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').collect(),
        None => Vec::new(),
    };
    // Static import/export specifiers and side-effect imports.
    for (literal_start, _, module) in &frontend.literals {
        let is_specifier = word_is(masked, prev_word(masked, *literal_start), "from")
            || word_is(masked, prev_word(masked, *literal_start), "import");
        if is_specifier {
            check_module_path(source, &source_dir, module, false)?;
        }
    }
    // Aliases of the worker/URL constructors
    // (`const W = Worker; new W(...)`, `const U = window.URL`):
    // a plain assignment of the constructor name binds an alias
    // that is checked like the constructor itself.
    let mut worker_aliases: BTreeSet<String> = BTreeSet::new();
    let mut url_aliases: BTreeSet<String> = BTreeSet::new();
    for (word_start, word_end) in frontend_identifiers(masked) {
        let word = &masked[word_start..word_end];
        if !matches!(word, "Worker" | "SharedWorker" | "URL") {
            continue;
        }
        // The constructor as a value: preceded by `=` (possibly
        // through a member receiver) and not called or accessed.
        let mut lhs_end = word_start;
        if prev_significant(masked, word_start).is_some_and(|prev| bytes[prev] == b'.') {
            let Some((receiver_start, _)) = prev_word(masked, word_start) else {
                continue;
            };
            lhs_end = receiver_start;
        }
        let Some(equals) = prev_significant(masked, lhs_end)
            .filter(|equals| bytes[*equals] == b'=' && bytes.get(equals + 1) != Some(&b'='))
        else {
            continue;
        };
        if next_significant(masked, word_end)
            .is_some_and(|next| matches!(bytes[next], b'(' | b'.' | b'['))
        {
            continue;
        }
        if let Some((name_start, name_end)) = prev_word(masked, equals) {
            let name = masked[name_start..name_end].to_string();
            if word == "URL" {
                url_aliases.insert(name);
            } else {
                worker_aliases.insert(name);
            }
        }
    }
    // Call-form specifiers.
    for (word_start, word_end) in frontend_identifiers(masked) {
        let word = &masked[word_start..word_end];
        let prev = prev_significant(masked, word_start);
        let member = prev.is_some_and(|prev| bytes[prev] == b'.');
        // `new Worker(...)`, `new window.Worker(...)` and
        // `new globalThis.URL(...)` all construct the same
        // shipped entry point.
        let constructed = word_is(masked, prev_word(masked, word_start), "new")
            || (member
                && prev_word(masked, word_start).is_some_and(|(receiver_start, _)| {
                    word_is(masked, prev_word(masked, receiver_start), "new")
                }));
        enum CallKind {
            Specifier,
            Glob,
            Worker,
            Url,
            ImportScripts,
        }
        let kind = match word {
            "import" | "require" if !member => CallKind::Specifier,
            "glob" | "globEager" | "globLazy" if member => CallKind::Glob,
            "Worker" | "SharedWorker" if constructed => CallKind::Worker,
            "URL" if constructed => CallKind::Url,
            "importScripts" => CallKind::ImportScripts,
            _ if constructed && worker_aliases.contains(word) => CallKind::Worker,
            _ if constructed && url_aliases.contains(word) => CallKind::Url,
            _ => continue,
        };
        let Some(open) = next_significant(masked, word_end).filter(|open| bytes[*open] == b'(')
        else {
            continue;
        };
        let Some(close) = matching_bracket(masked, open, b'(', b')') else {
            continue;
        };
        let args: Vec<(usize, usize)> = split_top_level_spans(&masked[open + 1..close])
            .into_iter()
            .map(|(arg_start, arg_end)| (open + 1 + arg_start, open + 1 + arg_end))
            .collect();
        let Some(&(first_start, first_end)) = args.first() else {
            continue;
        };
        match kind {
            CallKind::Specifier | CallKind::Worker => {
                if let Some(module) =
                    specifier_expression_value(source, frontend, text, first_start, first_end)?
                {
                    check_module_path(source, &source_dir, &module, false)?;
                }
            }
            CallKind::ImportScripts => {
                for (arg_start, arg_end) in &args {
                    if let Some(module) =
                        specifier_expression_value(source, frontend, text, *arg_start, *arg_end)?
                    {
                        check_module_path(source, &source_dir, &module, false)?;
                    }
                }
            }
            CallKind::Glob => {
                let (arg_start, arg_end) = trimmed_span(masked, first_start, first_end);
                let patterns: Vec<(usize, usize)> =
                    if arg_start < arg_end && bytes[arg_start] == b'[' {
                        match matching_bracket(masked, arg_start, b'[', b']') {
                            Some(array_close) => {
                                split_top_level_spans(&masked[arg_start + 1..array_close])
                                    .into_iter()
                                    .map(|(s, e)| (arg_start + 1 + s, arg_start + 1 + e))
                                    .collect()
                            }
                            None => vec![(first_start, first_end)],
                        }
                    } else {
                        vec![(first_start, first_end)]
                    };
                for (pattern_start, pattern_end) in patterns {
                    if let Some(module) = specifier_expression_value(
                        source,
                        frontend,
                        text,
                        pattern_start,
                        pattern_end,
                    )? {
                        if specifier_is_code_like(&module) {
                            check_module_path(source, &source_dir, &module, true)?;
                        }
                    }
                }
            }
            CallKind::Url => {
                // Only module-relative URLs name shipped files;
                // asset URLs are checked only when code-like.
                let module_relative = args.get(1).is_some_and(|(arg_start, arg_end)| {
                    masked[*arg_start..*arg_end]
                        .chars()
                        .filter(|ch| !ch.is_whitespace())
                        .collect::<String>()
                        .contains("import.meta.url")
                });
                if module_relative {
                    if let Some(module) =
                        specifier_expression_value(source, frontend, text, first_start, first_end)?
                    {
                        if specifier_is_code_like(&module) {
                            check_module_path(source, &source_dir, &module, false)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Whether the colon at `colon` is the key separator of an object
/// literal / pattern segment containing `pos`, rather than a
/// ternary or label colon.
fn colon_is_object_segment(frontend: &MaskedFrontend, colon: usize, pos: usize) -> bool {
    let masked = &frontend.masked;
    let Some((b'{', open, close)) = enclosing_pair(masked, pos) else {
        return false;
    };
    for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
        let (segment_start, segment_end) = (open + 1 + segment_start, open + 1 + segment_end);
        if segment_start <= colon && colon < segment_end {
            return segment_key_separator(masked, segment_start, segment_end)
                == Some((colon, true))
                && segment_key_name(frontend, segment_start, colon).is_some();
        }
    }
    false
}

/// Reject a container carrying `invoke` (object/array literal or
/// class) in a position where it leaves the file or the local
/// binding the scanner can follow: exported, returned, passed as
/// an argument, stored on a member, or wrapped in an operator.
/// Local bindings, nested containers and destructuring patterns
/// are allowed; the binding name is taint-tracked instead.
fn check_container_context(
    source: &str,
    frontend: &MaskedFrontend,
    open: usize,
    close: usize,
    statement_ok: bool,
) -> Result<()> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let escape = || {
        anyhow::anyhow!(
            "{source}: a value carrying invoke cannot be exported, returned, \
             passed or stored where the IPC contract scanner cannot follow \
             it; call invoke directly or keep it in a local binding"
        )
    };
    // A destructuring pattern is followed by its source
    // (`({ invoke: obj.call } = core)`, `for ({ call } of apis)`);
    // an object/array literal never is.
    if !statement_ok {
        let pattern_source = match next_significant(masked, close + 1) {
            Some(next) => bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>')),
            None => false,
        } || word_is(masked, next_word(masked, close + 1), "of")
            || word_is(masked, next_word(masked, close + 1), "in");
        if pattern_source {
            return Ok(());
        }
    }
    let mut pos = open;
    let mut group_close = close;
    loop {
        if let Some((word_start, word_end)) = prev_word(masked, pos) {
            match &masked[word_start..word_end] {
                // Destructuring pattern / for-of source.
                "const" | "let" | "var" | "of" => return Ok(()),
                // Function/method/conditional body brace.
                "else" | "do" | "try" | "finally" if !statement_ok => return Ok(()),
                "return" | "yield" | "throw" | "export" | "default" | "case" | "typeof"
                | "void" | "delete" | "new" | "in" | "instanceof" | "await" => {
                    return Err(escape());
                }
                _ => {}
            }
        }
        let Some(prev) = prev_significant(masked, pos) else {
            // Destructuring assignment at the start of the file.
            let pattern = next_significant(masked, group_close + 1).is_some_and(|next| {
                bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>'))
            });
            return if pattern || statement_ok {
                Ok(())
            } else {
                Err(escape())
            };
        };
        match bytes[prev] {
            b';' | b'{' | b'}' => {
                let pattern = next_significant(masked, group_close + 1).is_some_and(|next| {
                    bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>'))
                });
                return if pattern || statement_ok {
                    Ok(())
                } else {
                    Err(escape())
                };
            }
            b'=' => {
                // Compound assignment, or storing on a member
                // (`obj.api = { call: invoke }`, `obj['api'] = ...`):
                // the receiver can escape with the container inside.
                // Logical assignment to a plain binding
                // (`x ||= { call: invoke }`) binds like `=`.
                let logical = prev >= 2
                    && matches!(bytes[prev - 1], b'|' | b'&' | b'?')
                    && bytes[prev - 2] == bytes[prev - 1];
                if !logical
                    && prev > 0
                    && matches!(
                        bytes[prev - 1],
                        b'+' | b'-'
                            | b'*'
                            | b'/'
                            | b'%'
                            | b'&'
                            | b'|'
                            | b'^'
                            | b'='
                            | b'!'
                            | b'<'
                            | b'>'
                            | b'?'
                    )
                {
                    return Err(escape());
                }
                let operator = if logical { prev - 2 } else { prev };
                let member_lhs = match prev_significant(masked, operator) {
                    Some(before) if bytes[before] == b']' => true,
                    Some(before) if is_ident_char(bytes[before]) => prev_word(masked, operator)
                        .is_some_and(|(word_start, _)| {
                            prev_significant(masked, word_start)
                                .is_some_and(|dot| bytes[dot] == b'.')
                        }),
                    _ => false,
                };
                let lhs_start = assignment_lhs_start(frontend, operator);
                let pattern_lhs =
                    lhs_start.is_some_and(|lhs_start| matches!(bytes[lhs_start], b'{' | b'['));
                if member_lhs && !pattern_lhs {
                    return Err(escape());
                }
                // The assignment expression as a whole must sit in
                // pure declaration/statement position:
                // `register(api = { call: invoke })` and
                // `return api = { call: invoke }` escape through
                // the assignment result.
                return match lhs_start {
                    Some(lhs_start) if assignment_is_pure(frontend, lhs_start) => Ok(()),
                    _ => Err(escape()),
                };
            }
            b':' => {
                return if colon_is_object_segment(frontend, prev, pos) {
                    Ok(())
                } else {
                    Err(escape())
                };
            }
            b'[' => {
                return if bracket_is_array_like(masked, prev) {
                    Ok(())
                } else {
                    Err(escape())
                };
            }
            b',' => {
                return match enclosing_pair(masked, pos) {
                    Some((b'[', array_open, _)) if bracket_is_array_like(masked, array_open) => {
                        Ok(())
                    }
                    Some((b'(', paren_open, _)) if paren_is_param_list(masked, paren_open) => {
                        Ok(())
                    }
                    _ => Err(escape()),
                };
            }
            b'(' => {
                if paren_is_param_list(masked, prev) {
                    return Ok(());
                }
                if paren_is_call(masked, prev) {
                    return Err(escape());
                }
                // Grouping paren: judge by what precedes it.
                group_close = matching_bracket(masked, prev, b'(', b')').unwrap_or(group_close);
                pos = prev;
            }
            // Function/method/conditional body brace.
            b')' if !statement_ok => return Ok(()),
            _ => return Err(escape()),
        }
    }
}

/// Whether the comma sequence containing `start` is the operand
/// of a `return`/`yield` without enclosing parens
/// (`return 0, api;`): the sequence value is returned even
/// though no paren group wraps it.
fn comma_sequence_returns(masked: &str, start: usize) -> bool {
    let bytes = masked.as_bytes();
    let boundary = masked[..start]
        .rfind([';', '{', '}'])
        .map(|index| index + 1)
        .unwrap_or(0);
    frontend_identifiers(&masked[boundary..start])
        .into_iter()
        .any(|(word_start, word_end)| {
            let (word_start, word_end) = (boundary + word_start, boundary + word_end);
            matches!(&masked[word_start..word_end], "return" | "yield")
                && !prev_significant(masked, word_start).is_some_and(|prev| bytes[prev] == b'.')
                && !next_significant(masked, word_end).is_some_and(|next| bytes[next] == b':')
        })
}

/// Whether an expression starting at `start` sits in a position
/// where its value escapes local tracking: returned, exported,
/// passed as an argument, stored on a member, or wrapped in an
/// operator/sequence/ternary. Local bindings, container elements
/// and statement positions do not escape.
fn expression_escapes(frontend: &MaskedFrontend, start: usize) -> bool {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    if let Some((word_start, word_end)) = prev_word(masked, start) {
        return match &masked[word_start..word_end] {
            "return" | "yield" | "throw" | "export" | "default" | "case" | "typeof" | "void"
            | "delete" | "new" | "in" | "instanceof" | "await" => true,
            "const" | "let" | "var" | "else" | "do" => false,
            _ => !masked[word_end..start].contains('\n'),
        };
    }
    let Some(prev) = prev_significant(masked, start) else {
        return false;
    };
    match bytes[prev] {
        b';' | b'}' | b')' => false,
        b'{' => brace_is_jsx_container(frontend, prev),
        b'(' => {
            if paren_is_param_list(masked, prev) {
                return false;
            }
            if paren_is_call(masked, prev) {
                return true;
            }
            if word_is(masked, prev_word(masked, prev), "for") {
                return false;
            }
            expression_escapes(frontend, prev)
        }
        b',' => match enclosing_pair(masked, start) {
            Some((b'(', paren_open, _)) => {
                paren_is_call(masked, paren_open)
                    || (!paren_is_param_list(masked, paren_open)
                        && !word_is(masked, prev_word(masked, paren_open), "for")
                        && expression_escapes(frontend, paren_open))
            }
            Some((b'[', array_open, _)) => !bracket_is_array_like(masked, array_open),
            Some((b'{', brace_open, _)) => brace_is_jsx_container(frontend, brace_open),
            // enclosing_pair only yields (, [ or {; anything else
            // is unrecognised, so fail closed and treat it as an
            // escaping position.
            Some(_) => true,
            None => comma_sequence_returns(masked, start),
        },
        b'=' => {
            let operator = if prev >= 2
                && matches!(bytes[prev - 1], b'|' | b'&' | b'?')
                && bytes[prev - 2] == bytes[prev - 1]
            {
                prev - 2
            } else {
                prev
            };
            // Member store or impure assignment expression.
            let member_lhs = match prev_significant(masked, operator) {
                Some(before) if bytes[before] == b']' => true,
                Some(before) if is_ident_char(bytes[before]) => prev_word(masked, operator)
                    .is_some_and(|(lhs_start, _)| {
                        prev_significant(masked, lhs_start).is_some_and(|dot| bytes[dot] == b'.')
                    }),
                _ => false,
            };
            member_lhs
                || !assignment_lhs_start(frontend, operator)
                    .is_some_and(|lhs_start| assignment_is_pure(frontend, lhs_start))
        }
        b':' => {
            !colon_is_object_segment(frontend, prev, start)
                && !enclosing_pair(masked, start).is_some_and(
                    |(open_byte, group_open, group_close)| {
                        open_byte == b'{'
                            && pattern_group_is_pattern(masked, group_open, group_close)
                    },
                )
        }
        b'[' => !bracket_is_array_like(masked, prev),
        b'?' => true,
        b'>' if prev > 0 && bytes[prev - 1] == b'=' => true,
        b'|' | b'&' => {
            let boundary = masked[..start]
                .rfind([';', '{', '}'])
                .map(|index| index + 1)
                .unwrap_or(0);
            let segment = &masked[boundary..start];
            !(segment.contains('=')
                && !frontend_identifiers(segment).into_iter().any(
                    |(segment_start, segment_end)| {
                        matches!(
                            &segment[segment_start..segment_end],
                            "return" | "export" | "throw" | "yield"
                        )
                    },
                ))
        }
        _ => true,
    }
}

/// Containers carrying `invoke` or the Tauri namespace (object
/// properties, class fields, nested containers) must not escape
/// the file or the local binding the scanner can follow, or the
/// property name holding `invoke` is unknown where it lands and a
/// renamed command passes silently (issue #330). Taint-track
/// container names through local assignments and destructuring,
/// then reject exports, returns, argument passes and member
/// stores of tainted names and of bearing containers directly.
fn check_invoke_escapes(
    source: &str,
    frontend: &MaskedFrontend,
    bindings: &InvokeBindings,
) -> Result<()> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let classes = class_bodies(frontend, bindings);
    let class_by_open: std::collections::BTreeMap<usize, usize> = classes
        .iter()
        .enumerate()
        .map(|(index, class)| (class.open, index))
        .collect();
    let mut brace_groups = brace_groups(masked);
    brace_groups.sort_by_key(|(open, close)| close - open);
    let mut bracket_groups = bracket_groups(masked);
    bracket_groups.sort_by_key(|(open, close)| close - open);
    let identifiers = frontend_identifiers(masked);
    // Taint was propagated during discovery (containers assembled
    // by literal, member assignment, destructuring, extraction or
    // default parameter); bearing groups are recomputed once with
    // the final taint set for the context checks below.
    let tainted: BTreeSet<String> = bindings.containers.clone();
    let (bearing_braces, bearing_brackets, container_keys) = bearing_groups(frontend, bindings);
    let mut container_props: BTreeSet<String> = bindings.container_props.clone();
    container_props.extend(container_keys);

    for exported in &bindings.exported_locals {
        if tainted.contains(exported) {
            bail!(
                "{source}: {exported} carries invoke and must not be exported; \
                 import invoke in the file that calls it so the IPC contract \
                 can be checked"
            );
        }
    }
    for &(open, close) in &brace_groups {
        if !bearing_braces.contains(&open) {
            continue;
        }
        if let Some(class) = class_by_open.get(&open).map(|index| &classes[*index]) {
            if class.exported {
                bail!(
                    "{source}: a class carrying invoke must not be exported; \
                     import invoke in the file that calls it so the IPC \
                     contract can be checked"
                );
            }
            check_container_context(source, frontend, class.keyword, class.close, true)?;
        } else {
            check_container_context(source, frontend, open, close, false)?;
        }
    }
    for &(open, close) in &bracket_groups {
        if bearing_brackets.contains(&open) {
            check_container_context(source, frontend, open, close, false)?;
        }
    }

    // Tainted names and container properties must not be passed,
    // returned, exported or stored on a member.
    for &(word_start, word_end) in &identifiers {
        let name = &masked[word_start..word_end];
        let prev = prev_significant(masked, word_start);
        let member = prev.is_some_and(|prev| bytes[prev] == b'.');
        let is_tainted = tainted.contains(name);
        let is_container_prop = member && container_props.contains(name);
        if !is_tainted && !is_container_prop {
            continue;
        }
        if bindings.in_clause(word_start) || bindings.is_allowed(word_start) {
            continue;
        }
        if is_tainted
            && prev_word(masked, word_start).is_some_and(|(prev_start, prev_end)| {
                matches!(
                    &masked[prev_start..prev_end],
                    "const" | "let" | "var" | "function" | "class"
                )
            })
        {
            continue;
        }
        let next = next_significant(masked, word_end);
        // Object key / label, assignment left-hand side.
        if next.is_some_and(|next| bytes[next] == b':')
            && prev.is_some_and(|prev| matches!(bytes[prev], b'{' | b',' | b';' | b'}'))
        {
            continue;
        }
        if next.is_some_and(|next| {
            bytes[next] == b'=' && !matches!(bytes.get(next + 1), Some(b'=' | b'>'))
        }) && !member
        {
            continue;
        }
        // Boolean/string projections do not transfer the container.
        if prev_word(masked, word_start).is_some_and(|(prev_start, prev_end)| {
            matches!(&masked[prev_start..prev_end], "typeof" | "void")
        }) || prev.is_some_and(|prev| bytes[prev] == b'!' && bytes.get(prev + 1) != Some(&b'='))
            || next.is_some_and(|next| {
                masked[next..].starts_with("==") || masked[next..].starts_with("!=")
            })
        {
            continue;
        }
        // Dynamic computed access could extract `call` by a
        // runtime name: `api[method]('vela_gone')`.
        if is_tainted {
            let bracket = next.and_then(|next| {
                if bytes[next] == b'[' {
                    Some(next)
                } else if masked[next..].starts_with("?.") && bytes.get(next + 2) == Some(&b'[') {
                    Some(next + 2)
                } else {
                    None
                }
            });
            if let Some(open) = bracket {
                if let Some(close) = matching_bracket(masked, open, b'[', b']') {
                    let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
                    let literal = frontend
                        .literal_at(inner_start)
                        .is_some_and(|(_, literal_end, _)| *literal_end == inner_end)
                        || (inner_start < inner_end
                            && masked[inner_start..inner_end]
                                .bytes()
                                .all(|byte| byte.is_ascii_digit()));
                    if !literal {
                        bail!(
                            "{source}: dynamic computed access on {name} cannot be \
                             contract-checked; use a static property name"
                        );
                    }
                }
            }
            // Member access extracts a checked property or a nested
            // container. Calling the extraction, storing into it,
            // projecting it (comparison) or binding it locally is
            // followed; extracting it as a value into an escaping
            // position (`register(arr[0])`, `return api['call']`)
            // or wrapping it in an operator (`api.call || x`) is
            // not, even though the root name itself never moves.
            if next.is_some_and(|next| {
                bytes[next] == b'.' || bytes[next] == b'[' || masked[next..].starts_with("?.")
            }) {
                let mut cursor = word_end;
                let mut final_carries = false;
                let mut final_dynamic = false;
                loop {
                    let Some(segment) = next_significant(masked, cursor) else {
                        break;
                    };
                    let optional_dot =
                        bytes[segment] == b'?' && bytes.get(segment + 1) == Some(&b'.');
                    if bytes[segment] == b'.' || optional_dot {
                        let dot = if optional_dot { segment + 1 } else { segment };
                        if let Some((prop_start, prop_end)) = next_word(masked, dot + 1) {
                            let prop = &masked[prop_start..prop_end];
                            final_carries = bindings.member_props.contains(prop)
                                || bindings.namespace_props.contains(prop)
                                || container_props.contains(prop);
                            final_dynamic = false;
                            cursor = prop_end;
                            continue;
                        }
                        let Some(open) =
                            next_significant(masked, dot + 1).filter(|open| bytes[*open] == b'[')
                        else {
                            break;
                        };
                        let Some(close) = matching_bracket(masked, open, b'[', b']') else {
                            break;
                        };
                        let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
                        match frontend
                            .literal_at(inner_start)
                            .filter(|(_, literal_end, _)| *literal_end == inner_end)
                        {
                            Some((_, _, value)) => {
                                final_carries = bindings.member_props.contains(value)
                                    || bindings.namespace_props.contains(value)
                                    || container_props.contains(value);
                                final_dynamic = false;
                            }
                            None => {
                                final_carries = true;
                                final_dynamic = !(inner_start < inner_end
                                    && masked[inner_start..inner_end]
                                        .bytes()
                                        .all(|byte| byte.is_ascii_digit()));
                            }
                        }
                        cursor = close + 1;
                        continue;
                    }
                    if bytes[segment] == b'[' {
                        let Some(close) = matching_bracket(masked, segment, b'[', b']') else {
                            break;
                        };
                        let (inner_start, inner_end) = trimmed_span(masked, segment + 1, close);
                        match frontend
                            .literal_at(inner_start)
                            .filter(|(_, literal_end, _)| *literal_end == inner_end)
                        {
                            Some((_, _, value)) => {
                                final_carries = bindings.member_props.contains(value)
                                    || bindings.namespace_props.contains(value)
                                    || container_props.contains(value);
                                final_dynamic = false;
                            }
                            None => {
                                final_carries = true;
                                final_dynamic = !(inner_start < inner_end
                                    && masked[inner_start..inner_end]
                                        .bytes()
                                        .all(|byte| byte.is_ascii_digit()));
                            }
                        }
                        cursor = close + 1;
                        continue;
                    }
                    break;
                }
                let after = next_significant(masked, cursor);
                if final_dynamic
                    && after.is_some_and(|after| {
                        bytes[after] == b'(' || masked[after..].starts_with("?.")
                    })
                {
                    bail!(
                        "{source}: dynamic computed access on {name} cannot be \
                         contract-checked; use a static property name"
                    );
                }
                if !final_carries {
                    continue;
                }
                let escape = || {
                    anyhow::anyhow!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    )
                };
                if let Some(after) = after {
                    if bytes[after] == b'('
                        || masked[after..].starts_with("?.")
                        || assign_op_at(masked, after).is_some()
                        || masked[after..].starts_with("==")
                        || masked[after..].starts_with("!=")
                        || masked[after..].starts_with("<=")
                        || masked[after..].starts_with(">=")
                        || matches!(bytes[after], b'<' | b'>')
                        || word_is(masked, next_word(masked, after), "instanceof")
                        || word_is(masked, next_word(masked, after), "in")
                    {
                        continue;
                    }
                    if bytes[after] == b'!' && bytes.get(after + 1) != Some(&b'=') {
                        // Non-null assertion: `api.call!('...')`.
                        if next_significant(masked, after + 1).is_some_and(|following| {
                            matches!(bytes[following], b'(' | b'.' | b'[')
                                || masked[following..].starts_with("?.")
                        }) {
                            continue;
                        }
                    }
                    if masked[after..].starts_with("||")
                        || masked[after..].starts_with("&&")
                        || masked[after..].starts_with("??")
                        || matches!(
                            bytes[after],
                            b'?' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'
                        )
                    {
                        return Err(escape());
                    }
                }
                if expression_escapes(frontend, word_start) {
                    return Err(escape());
                }
                continue;
            }
        }
        if is_container_prop
            && next.is_some_and(|next| {
                bytes[next] == b'.' || bytes[next] == b'[' || masked[next..].starts_with("?.")
            })
        {
            continue;
        }
        // A container property extracted as a value
        // (`return obj.nested`, `register(obj.nested)`) escapes
        // with the container inside; member access on it and
        // pure local bindings stay allowed.
        if is_container_prop && !next.is_some_and(|next| assign_op_at(masked, next).is_some()) {
            if let Some(root_start) = assignment_lhs_start(frontend, word_end) {
                if expression_escapes(frontend, root_start) {
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
            }
        }
        // Calling a name that is also a checked callee.
        if next.is_some_and(|next| bytes[next] == b'(') && bindings.callees.contains(name) {
            continue;
        }
        // Argument position, including nested in an operator
        // expression inside the argument list. Occurrences inside
        // a nested container or function body have that pair as
        // their innermost enclosing pair instead.
        if let Some((b'(', paren_open, _)) = enclosing_pair(masked, word_start) {
            if paren_is_call(masked, paren_open) {
                bail!(
                    "{source}: {name} carries invoke and cannot be passed where \
                     the IPC contract scanner cannot follow it; call invoke \
                     directly or keep it in a local binding"
                );
            }
        }
        if let Some((prev_start, prev_end)) = prev_word(masked, word_start) {
            match &masked[prev_start..prev_end] {
                "return" | "yield" | "throw" | "export" | "default" | "case" => {
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
                "new" => {
                    // `const inst = new A()` stays local;
                    // `register(new A())` / `return new A()` escape.
                    let before_new = prev_significant(masked, prev_start);
                    let escapes = match before_new {
                        Some(before) => {
                            matches!(bytes[before], b'(' | b'?' | b'|' | b'&')
                                || prev_word(masked, prev_start).is_some_and(
                                    |(word_start, word_end)| {
                                        matches!(
                                            &masked[word_start..word_end],
                                            "return" | "export" | "default" | "throw"
                                        )
                                    },
                                )
                                || (bytes[before] == b','
                                    && matches!(
                                        enclosing_pair(masked, word_start),
                                        Some((b'(', paren_open, _))
                                            if paren_is_call(masked, paren_open)
                                    ))
                        }
                        None => false,
                    };
                    if escapes {
                        bail!(
                            "{source}: {name} carries invoke and cannot be passed \
                             where the IPC contract scanner cannot follow it; \
                             call invoke directly or keep it in a local binding"
                        );
                    }
                    continue;
                }
                _ => {}
            }
        }
        let Some(prev) = prev else {
            continue;
        };
        match bytes[prev] {
            b'(' => {
                // Grouping parens: judge by what precedes them.
                let mut pos = prev;
                loop {
                    if paren_is_call(masked, pos) || paren_is_param_list(masked, pos) {
                        break;
                    }
                    match prev_significant(masked, pos) {
                        Some(before) if bytes[before] == b'(' => pos = before,
                        _ => break,
                    }
                }
                if paren_is_call(masked, pos) {
                    bail!(
                        "{source}: {name} carries invoke and cannot be passed \
                         where the IPC contract scanner cannot follow it; call \
                         invoke directly or keep it in a local binding"
                    );
                }
                if prev_word(masked, pos).is_some_and(|(word_start, word_end)| {
                    matches!(
                        &masked[word_start..word_end],
                        "return" | "export" | "default" | "throw" | "yield" | "case"
                    )
                }) {
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
            }
            b',' => {
                if let Some((b'(', paren_open, _)) = enclosing_pair(masked, word_start) {
                    if paren_is_call(masked, paren_open) {
                        bail!(
                            "{source}: {name} carries invoke and cannot be passed \
                             where the IPC contract scanner cannot follow it; \
                             call invoke directly or keep it in a local binding"
                        );
                    }
                    // Comma sequence in an escaping position:
                    // `export default (0, api)`, `return (0, api)`.
                    // A sequence bound locally (`const x = (0, api)`)
                    // taints the binding instead.
                    if !paren_is_param_list(masked, paren_open)
                        && !word_is(masked, prev_word(masked, paren_open), "for")
                        && !assignment_is_pure(frontend, paren_open)
                    {
                        bail!(
                            "{source}: {name} carries invoke and cannot be exported, \
                             returned or passed where the IPC contract scanner \
                             cannot follow it; call invoke directly or keep it in \
                             a local binding"
                        );
                    }
                } else if comma_sequence_returns(masked, word_start) {
                    // Bare comma sequence: `return 0, api;`.
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
            }
            b'{' if brace_is_jsx_container(frontend, prev) => {
                bail!(
                    "{source}: {name} carries invoke and cannot be exported, \
                     returned or passed where the IPC contract scanner \
                     cannot follow it; call invoke directly or keep it in \
                     a local binding"
                );
            }
            b'=' => {
                // Storing on a member: `obj.x = api`.
                let operator = if prev >= 2
                    && matches!(bytes[prev - 1], b'|' | b'&' | b'?')
                    && bytes[prev - 2] == bytes[prev - 1]
                {
                    prev - 2
                } else {
                    prev
                };
                let member_lhs = match prev_significant(masked, operator) {
                    Some(before) if bytes[before] == b']' => true,
                    Some(before) if is_ident_char(bytes[before]) => prev_word(masked, operator)
                        .is_some_and(|(lhs_start, _)| {
                            prev_significant(masked, lhs_start)
                                .is_some_and(|dot| bytes[dot] == b'.')
                        }),
                    _ => false,
                };
                let pattern_lhs = assignment_lhs_start(frontend, operator)
                    .is_some_and(|lhs_start| matches!(bytes[lhs_start], b'{' | b'['));
                if member_lhs && !pattern_lhs {
                    bail!(
                        "{source}: {name} carries invoke and cannot be stored \
                         where the IPC contract scanner cannot follow it; call \
                         invoke directly or keep it in a local binding"
                    );
                }
                // Assignment expression in an escaping position:
                // `register(x = api)`, `return x = api`.
                let pure = assignment_lhs_start(frontend, operator)
                    .is_some_and(|lhs_start| assignment_is_pure(frontend, lhs_start));
                if !pure {
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
            }
            b':' => {
                if !colon_is_object_segment(frontend, prev, word_start) {
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
            }
            b'?' => {
                bail!(
                    "{source}: {name} carries invoke and cannot be exported, \
                     returned or passed where the IPC contract scanner cannot \
                     follow it; call invoke directly or keep it in a local binding"
                );
            }
            b'>' if prev > 0 && bytes[prev - 1] == b'=' => {
                bail!(
                    "{source}: {name} carries invoke and cannot be returned \
                     where the IPC contract scanner cannot follow it; call \
                     invoke directly or keep it in a local binding"
                );
            }
            b'|' | b'&' => {
                // `const x = fallback || api` stays local (x is
                // tainted); `return fallback || api` escapes.
                let boundary = masked[..word_start]
                    .rfind([';', '{', '}'])
                    .map(|index| index + 1)
                    .unwrap_or(0);
                let segment = &masked[boundary..word_start];
                let local_assignment = segment.contains('=')
                    && !frontend_identifiers(segment).into_iter().any(
                        |(segment_start, segment_end)| {
                            matches!(
                                &segment[segment_start..segment_end],
                                "return" | "export" | "throw" | "yield"
                            )
                        },
                    );
                if !local_assignment {
                    bail!(
                        "{source}: {name} carries invoke and cannot be exported, \
                         returned or passed where the IPC contract scanner \
                         cannot follow it; call invoke directly or keep it in \
                         a local binding"
                    );
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Parse the argument list of an invoke call whose opening paren
/// is at `open` in masked text. The command name must be a plain
/// string or interpolation-free template literal and the argument
/// object a literal, exactly as for a direct `invoke(...)` call.
fn parse_invoke_call(
    source: &str,
    frontend: &MaskedFrontend,
    text: &str,
    open: usize,
) -> Result<(String, IpcKeys)> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    let Some(close) = matching_bracket(masked, open, b'(', b')') else {
        bail!("{source}: cannot parse invoke arguments");
    };
    let (args_start, args_end) = trimmed_span(masked, open + 1, close);
    let Some(first) = next_significant(masked, args_start) else {
        bail!(
            "{source}: invoke with a non-literal command name cannot be \
             contract-checked; use a string literal"
        );
    };
    if first >= args_end || !matches!(bytes[first], b'\'' | b'"' | b'`') {
        bail!(
            "{source}: invoke with a non-literal command name cannot be \
             contract-checked; use a string literal"
        );
    }
    let Some((_, literal_end, name)) = frontend.literal_at(first) else {
        bail!(
            "{source}: invoke with a non-literal command name cannot be \
             contract-checked; use a string literal"
        );
    };
    let name = name.clone();
    let (rest_start, rest_end) = trimmed_span(masked, *literal_end, args_end);
    if rest_start >= rest_end {
        return Ok((name, (Vec::new(), Vec::new())));
    }
    if bytes[rest_start] != b',' {
        bail!("{source}: cannot parse invoke('{name}') call");
    }
    let (object_start, object_end) = trimmed_span(masked, rest_start + 1, rest_end);
    if object_start >= object_end {
        return Ok((name, (Vec::new(), Vec::new())));
    }
    if bytes[object_start] != b'{' {
        bail!(
            "{source}: invoke('{name}') passes a non-literal argument \
             object that cannot be contract-checked"
        );
    }
    let Some(object_close) = matching_bracket(masked, object_start, b'{', b'}') else {
        bail!("{source}: cannot parse invoke('{name}') arguments");
    };
    let keys = parse_object_keys(
        source,
        &name,
        &masked[object_start + 1..object_close],
        &text[object_start + 1..object_close],
    )?;
    Ok((name, keys))
}

/// Matching `>` for a type-argument list opening at `open`; the
/// `>` of a function type (`() => void`) does not close it.
fn matching_angle_bracket(masked: &str, open: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let mut depth = 0usize;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'<' => depth += 1,
            b'>' if index == open || bytes[index - 1] != b'=' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Opening paren of a call on the callee ending at `end`, allowing
/// optional chaining, type arguments and grouping parens:
/// `invoke(...)`, `invoke<T>(...)`, `invoke?.(...)`,
/// `(core.invoke)(...)`.
fn call_open_after(masked: &str, end: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let mut cursor = end;
    loop {
        let next = next_significant(masked, cursor)?;
        if bytes[next] == b'(' {
            return Some(next);
        }
        if masked[next..].starts_with("?.")
            && bytes.get(next + 2) != Some(&b'[')
            && next_word(masked, next + 2).is_none()
        {
            cursor = next + 2;
            continue;
        }
        if bytes[next] == b'<' {
            cursor = matching_angle_bracket(masked, next)? + 1;
            continue;
        }
        if bytes[next] == b')' {
            cursor = next + 1;
            continue;
        }
        return None;
    }
}

/// Whether the occurrence at `start` is a pure alias element of
/// an array literal (`[invoke]`, `[core]`, `[core.invoke]`). The
/// bearing-array context check judges whether that array itself
/// escapes; an assignment-expression element (`[y = invoke]`) is
/// not a pure element.
fn array_element_alias_kind(
    frontend: &MaskedFrontend,
    bindings: &InvokeBindings,
    start: usize,
) -> Option<AliasKind> {
    let masked = &frontend.masked;
    let (b'[', open, close) = enclosing_pair(masked, start)? else {
        return None;
    };
    if !bracket_is_array_like(masked, open) {
        return None;
    }
    for (segment_start, segment_end) in split_top_level_spans(&masked[open + 1..close]) {
        let (segment_start, segment_end) =
            trimmed_span(masked, open + 1 + segment_start, open + 1 + segment_end);
        if segment_start <= start && start < segment_end {
            let mut probe = segment_start;
            while probe < segment_end && masked.as_bytes()[probe] == b'(' {
                probe = skip_ws(masked, probe + 1);
            }
            if chained_assignment_equals(frontend, probe, segment_end).is_some() {
                return None;
            }
            return classify_alias_rhs(frontend, segment_start, segment_end, bindings)
                .map(|(kind, _)| kind);
        }
    }
    None
}

/// Check one occurrence of a Tauri namespace name. Member access
/// (`core.invoke(...)`), a pure local alias assignment
/// (`const x = core`), an object/array container element whose
/// context is judged separately, and declarations are allowed;
/// passing, returning, exporting or otherwise escaping the bare
/// namespace is rejected, like a bare callee.
fn check_namespace_occurrence(
    source: &str,
    frontend: &MaskedFrontend,
    bindings: &InvokeBindings,
    name: &str,
    start: usize,
    end: usize,
) -> Result<()> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    if bindings.is_allowed(start) || bindings.in_clause(start) {
        return Ok(());
    }
    let prev = prev_significant(masked, start);
    let next = next_significant(masked, end);
    // Declaration name or assignment left-hand side.
    if prev_word(masked, start).is_some_and(|(word_start, word_end)| {
        matches!(
            &masked[word_start..word_end],
            "const" | "let" | "var" | "function" | "class"
        )
    }) {
        return Ok(());
    }
    if next.is_some_and(|next| assign_op_at(masked, next).is_some()) {
        return Ok(());
    }
    // Member access: `core.invoke`, `core['invoke']`. A dynamic
    // computed key could be `invoke` at runtime.
    if next.is_some_and(|next| bytes[next] == b'.' || masked[next..].starts_with("?."))
        && !next.is_some_and(|next| masked[next..].starts_with("?.["))
    {
        return Ok(());
    }
    if let Some(open) = next.and_then(|next| {
        if bytes[next] == b'[' {
            Some(next)
        } else if masked[next..].starts_with("?.[") {
            Some(next + 2)
        } else {
            None
        }
    }) {
        if let Some(close) = matching_bracket(masked, open, b'[', b']') {
            let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
            let literal = frontend
                .literal_at(inner_start)
                .is_some_and(|(_, literal_end, _)| *literal_end == inner_end);
            if !literal {
                bail!(
                    "{source}: dynamic computed access on {name} cannot be \
                     contract-checked; use {name}.invoke(...) with a \
                     string literal command name"
                );
            }
            return Ok(());
        }
    }
    // Pure alias assignment right-hand side in pure position:
    // `const x = core`, `obj.core = core`, `f(x = core)`.
    // A transformed value (`const x = core || fallback`,
    // `register(x = core)`) is not a pure alias.
    if let Some(prev) = prev.filter(|prev| bytes[*prev] == b'=') {
        let operator = if prev >= 2
            && matches!(bytes[prev - 1], b'|' | b'&' | b'?')
            && bytes[prev - 2] == bytes[prev - 1]
        {
            prev - 2
        } else {
            prev
        };
        let rhs_start = operator + if operator == prev { 1 } else { 3 };
        let pure_alias = classify_alias_rhs(
            frontend,
            rhs_start,
            expression_end(masked, rhs_start),
            bindings,
        )
        .is_some_and(|(kind, _)| matches!(kind, AliasKind::Namespace));
        let pure_position = assignment_lhs_start(frontend, operator)
            .is_some_and(|lhs_start| assignment_is_pure(frontend, lhs_start));
        if pure_alias && pure_position {
            return Ok(());
        }
    }
    // Object/interface key, label or method name: `{ core: 1 }`,
    // `{ core() {} }` mention the word, not the namespace value.
    if next.is_some_and(|next| bytes[next] == b':')
        && prev.is_some_and(|prev| matches!(bytes[prev], b'{' | b',' | b';' | b'}'))
    {
        return Ok(());
    }
    if next.is_some_and(|next| bytes[next] == b'(' && paren_is_param_list(masked, next))
        && prev.is_some_and(|prev| matches!(bytes[prev], b'{' | b',' | b';' | b'}'))
    {
        return Ok(());
    }
    // JSX prose mentioning the word is not a reference.
    if next_word(masked, end).is_some_and(|(word_start, word_end)| {
        masked[end..word_start].trim().is_empty()
            && !masked[end..word_start].contains('\n')
            && !matches!(
                &masked[word_start..word_end],
                "as" | "satisfies" | "instanceof" | "in" | "of"
            )
    }) {
        return Ok(());
    }
    if prev.is_some_and(|prev| bytes[prev] == b'>')
        && next.is_some_and(|next| matches!(bytes[next], b'<' | b',' | b'.' | b'!' | b'?'))
    {
        return Ok(());
    }
    // Object shorthand / value and array element containers are
    // judged by the bearing-container context check.
    if matches!(
        array_element_alias_kind(frontend, bindings, start),
        Some(AliasKind::Namespace)
    ) {
        return Ok(());
    }
    bail!(
        "{source}: {name} must not be passed, returned, exported or stored \
         where the IPC contract scanner cannot follow it; call \
         {name}.invoke directly or assign it to a local alias"
    )
}

/// Check one occurrence of a callee name (`invoke`, an alias, or a
/// member property holding `invoke`) spanning `start..end`.
/// Returns the parsed call when the occurrence calls it; allowed
/// mentions (binding, alias right-hand side, `typeof`, key,
/// declaration) return `None`; every other mention is rejected
/// rather than skipped, because the scanner cannot follow the
/// function value from there (issue #330).
fn check_callee_occurrence(
    source: &str,
    frontend: &MaskedFrontend,
    text: &str,
    bindings: &InvokeBindings,
    name: &str,
    start: usize,
    end: usize,
) -> Result<Option<(String, IpcKeys)>> {
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    if bindings.is_allowed(start) {
        return Ok(None);
    }
    let prev = prev_significant(masked, start);
    let member = prev.is_some_and(|prev| bytes[prev] == b'.');
    // Member assignment left-hand side: `api.call = invoke`,
    // `api.call ||= invoke`.
    if member
        && next_significant(masked, end).is_some_and(|next| assign_op_at(masked, next).is_some())
    {
        return Ok(None);
    }
    // Pure array element: `[invoke]`, `[core.invoke]`. The
    // bearing-array context check judges the array itself.
    if matches!(
        array_element_alias_kind(frontend, bindings, start),
        Some(AliasKind::Callee)
    ) {
        return Ok(None);
    }
    if !member {
        let next = next_significant(masked, end);
        // Object/interface key or label: `{ invoke: ... }`.
        if next.is_some_and(|next| bytes[next] == b':')
            && (prev.is_some_and(|prev| matches!(bytes[prev], b'{' | b',' | b';' | b'}'))
                || word_is(masked, prev_word(masked, start), "case"))
        {
            return Ok(None);
        }
        // Declaration name: `const call = ...`, `function invoke()`.
        if prev_word(masked, start).is_some_and(|(word_start, word_end)| {
            matches!(
                &masked[word_start..word_end],
                "const" | "let" | "var" | "function" | "class"
            )
        }) {
            return Ok(None);
        }
        // Assignment left-hand side: `call = invoke`,
        // `call ||= invoke`.
        if next.is_some_and(|next| assign_op_at(masked, next).is_some()) {
            return Ok(None);
        }
    }
    if !member {
        // JSX text mentioning the word (`<p>invoke the command</p>`,
        // `<p>Please invoke.</p>`) is prose, not a reference: in
        // valid code a callee name is never followed on the same
        // line by an ordinary word, and prose punctuation after a
        // tag or a plain word is not an operator.
        let prose_word = next_word(masked, end).filter(|(word_start, word_end)| {
            masked[end..*word_start].trim().is_empty()
                && !masked[end..*word_start].contains('\n')
                && !matches!(
                    &masked[*word_start..*word_end],
                    "as" | "satisfies" | "instanceof" | "in" | "of"
                )
        });
        if prose_word.is_some() {
            return Ok(None);
        }
        if let Some(next) = next_significant(masked, end) {
            let prose_prev = prev.is_some_and(|prev| bytes[prev] == b'>')
                || prev_word(masked, start).is_some_and(|(word_start, word_end)| {
                    !FRONTEND_KEYWORDS.contains(&&masked[word_start..word_end])
                });
            if prose_prev
                && (matches!(bytes[next], b',' | b'.' | b'!')
                    || (bytes[next] == b'?' && bytes.get(next + 1) != Some(&b'.')))
            {
                return Ok(None);
            }
            if prev.is_some_and(|prev| bytes[prev] == b'>')
                && bytes[next] == b'<'
                && bytes.get(next + 1) == Some(&b'/')
            {
                return Ok(None);
            }
        }
    }
    if let Some(open) = call_open_after(masked, end) {
        return parse_invoke_call(source, frontend, text, open).map(Some);
    }
    // Not a call: reject with the specific shape where possible.
    if let Some(next) = next_significant(masked, end) {
        if bytes[next] == b'`' {
            bail!(
                "{source}: {name} used as a tagged template cannot be \
                 contract-checked; call it with a string literal command name"
            );
        }
        let dot = if bytes[next] == b'.' {
            Some(next)
        } else if masked[next..].starts_with("?.") {
            Some(next + 1)
        } else {
            None
        };
        if let Some((prop_start, prop_end)) = dot.and_then(|dot| next_word(masked, dot + 1)) {
            let prop = &masked[prop_start..prop_end];
            if matches!(prop, "call" | "apply" | "bind") {
                bail!(
                    "{source}: {name}.{prop}(...) cannot be contract-checked; \
                     call {name} directly with a string literal command name"
                );
            }
            bail!(
                "{source}: {name}.{prop} cannot be contract-checked; \
                 call {name} directly or assign it to a local alias"
            );
        }
        if bytes[next] == b'[' {
            bail!(
                "{source}: indexing {name} cannot be contract-checked; \
                 call it directly or assign it to a local alias"
            );
        }
    }
    bail!(
        "{source}: {name} must be called directly or assigned to a local \
         alias; passing, storing, returning or exporting it cannot be \
         contract-checked"
    )
}

/// Matching opening paren for the `)` at `close` in masked text.
fn matching_open_paren(masked: &str, close: usize) -> Option<usize> {
    let bytes = masked.as_bytes();
    let mut depth = 0i32;
    let mut index = close + 1;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b')' => depth += 1,
            b'(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Every invoke call in one frontend file, with its argument keys.
/// Member calls, import aliases, namespace imports, dynamic-import
/// destructuring and local alias assignments are checked like a
/// direct `invoke(...)`; forms the scanner cannot follow are
/// rejected instead of skipped (issue #330).
fn parse_frontend_invokes(source: &str, text: &str) -> Result<Vec<(String, IpcKeys)>> {
    let frontend = mask_frontend_code(text);
    let masked = &frontend.masked;
    let bytes = masked.as_bytes();
    // A Unicode-escaped identifier (`inv\u006fke`) is invisible
    // to the ASCII identifier scan. String, template, comment and
    // regex contents are already masked, so a remaining `\u`
    // escape sits in code (or JSX text) and is rejected
    // fail-closed rather than normalized.
    if masked.contains("\\u") {
        bail!(
            "{source}: Unicode-escaped identifiers cannot be \
             contract-checked; write the identifier plainly"
        );
    }
    let bindings = discover_invoke_bindings(&frontend);
    if let Some(error) = bindings.errors.first() {
        bail!("{source}: {error}");
    }
    for exported in &bindings.exported_locals {
        if bindings.callees.contains(exported)
            || bindings.namespaces.contains(exported)
            || bindings.extracted.contains(exported)
        {
            bail!(
                "{source}: {exported} must not be exported; import invoke \
                 in the file that calls it so the IPC contract can be checked"
            );
        }
    }
    check_module_specifiers(source, &frontend, text)?;
    check_invoke_escapes(source, &frontend, &bindings)?;
    let mut invokes = Vec::new();
    for (start, end) in frontend_identifiers(masked) {
        if bindings.in_clause(start) {
            continue;
        }
        let word = &masked[start..end];
        let prev = prev_significant(masked, start);
        if prev.is_some_and(|prev| bytes[prev] == b'.') {
            if matches!(word, "defineProperty" | "defineProperties") {
                // `Object.defineProperty(obj, 'call', { value: invoke })`
                // stores invoke under a name the scanner cannot see.
                let args = next_significant(masked, end)
                    .filter(|open| bytes[*open] == b'(')
                    .and_then(|open| {
                        matching_bracket(masked, open, b'(', b')').map(|close| (open, close))
                    });
                if let Some((open, close)) = args {
                    let mentions_invoke = frontend_identifiers(&masked[open..close])
                        .into_iter()
                        .any(|(word_start, word_end)| {
                            let inner = &masked[open + word_start..open + word_end];
                            bindings.callees.contains(inner)
                                || bindings.member_props.contains(inner)
                        });
                    if mentions_invoke {
                        bail!(
                            "{source}: storing invoke through {word} \
                             cannot be contract-checked; call it \
                             directly or assign it to a local alias"
                        );
                    }
                }
                continue;
            }
            if bindings.member_props.contains(word) {
                if let Some(call) =
                    check_callee_occurrence(source, &frontend, text, &bindings, word, start, end)?
                {
                    invokes.push(call);
                }
            } else if bindings.container_props.contains(word)
                && next_significant(masked, end).is_some_and(|next| bytes[next] == b'(')
            {
                // Calling an extracted container directly is
                // checked like a callee call.
                if let Some(call) =
                    check_callee_occurrence(source, &frontend, text, &bindings, word, start, end)?
                {
                    invokes.push(call);
                }
            } else if bindings.namespace_props.contains(word) {
                // `api.core[method](...)`: dynamic access on a
                // stored namespace cannot be checked.
                let bracket = next_significant(masked, end).and_then(|next| {
                    if bytes[next] == b'[' {
                        Some(next)
                    } else if masked[next..].starts_with("?.") && bytes.get(next + 2) == Some(&b'[')
                    {
                        Some(next + 2)
                    } else {
                        None
                    }
                });
                if let Some(open) = bracket {
                    if let Some(close) = matching_bracket(masked, open, b'[', b']') {
                        let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
                        let literal = frontend
                            .literal_at(inner_start)
                            .is_some_and(|(_, literal_end, _)| *literal_end == inner_end);
                        if !literal {
                            bail!(
                                "{source}: dynamic computed access on {word} cannot \
                                 be contract-checked; use .invoke(...) with a \
                                 string literal command name"
                            );
                        }
                    }
                }
            }
            continue;
        }
        if bindings.callees.contains(word) {
            if let Some(call) =
                check_callee_occurrence(source, &frontend, text, &bindings, word, start, end)?
            {
                invokes.push(call);
            }
        } else if bindings.namespaces.contains(word) {
            check_namespace_occurrence(source, &frontend, &bindings, word, start, end)?;
        } else if bindings.extracted.contains(word) {
            // Extracted from a container: member access stays
            // allowed (the property is checked), a direct call is
            // checked like a callee, and any other bare mention
            // (passed, returned, exported) is rejected.
            let next = next_significant(masked, end);
            let member_access = next.is_some_and(|next| {
                (bytes[next] == b'.' || masked[next..].starts_with("?."))
                    && !masked[next..].starts_with("?.[")
            });
            let computed = next.and_then(|next| {
                if bytes[next] == b'[' {
                    Some(next)
                } else if masked[next..].starts_with("?.[") {
                    Some(next + 2)
                } else {
                    None
                }
            });
            if member_access {
                continue;
            }
            if let Some(open) = computed {
                if let Some(close) = matching_bracket(masked, open, b'[', b']') {
                    let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
                    let literal = frontend
                        .literal_at(inner_start)
                        .is_some_and(|(_, literal_end, _)| *literal_end == inner_end)
                        || (inner_start < inner_end
                            && masked[inner_start..inner_end]
                                .bytes()
                                .all(|byte| byte.is_ascii_digit()));
                    if !literal {
                        bail!(
                            "{source}: dynamic computed access on {word} cannot be \
                             contract-checked; use a static property name"
                        );
                    }
                    continue;
                }
            }
            // Binding occurrence in a pattern, shorthand/object
            // value container element, array element, or pure
            // assignment right-hand side: the receiving binding or
            // container is taint-tracked instead.
            let binding_occurrence = match enclosing_pair(masked, start) {
                Some((open_byte, group_open, group_close)) => {
                    (open_byte == b'{' || open_byte == b'[')
                        && pattern_group_is_pattern(masked, group_open, group_close)
                        && next.is_some_and(|next| {
                            matches!(bytes[next], b',' | b'}' | b']' | b'=' | b':')
                        })
                }
                None => false,
            };
            let container_element = (prev.is_some_and(|prev| matches!(bytes[prev], b'{' | b','))
                && next.is_some_and(|next| matches!(bytes[next], b'}' | b',')))
                || (prev.is_some_and(|prev| bytes[prev] == b':')
                    && prev.is_some_and(|prev| colon_is_object_segment(&frontend, prev, start)))
                || matches!(enclosing_pair(masked, start), Some((b'[', array_open, _)) if bracket_is_array_like(masked, array_open));
            let pure_rhs = prev
                .filter(|prev| bytes[*prev] == b'=')
                .is_some_and(|prev| {
                    let operator = if prev >= 2
                        && matches!(bytes[prev - 1], b'|' | b'&' | b'?')
                        && bytes[prev - 2] == bytes[prev - 1]
                    {
                        prev - 2
                    } else {
                        prev
                    };
                    assignment_lhs_start(&frontend, operator)
                        .is_some_and(|lhs_start| assignment_is_pure(&frontend, lhs_start))
                });
            if binding_occurrence || container_element || pure_rhs {
                continue;
            }
            if let Some(call) =
                check_callee_occurrence(source, &frontend, text, &bindings, word, start, end)?
            {
                invokes.push(call);
            }
        }
    }
    // Computed member calls: `core['invoke'](...)`,
    // `core?.["invoke"](...)`, `(await import(...))['invoke'](...)`.
    for (open, byte) in bytes.iter().enumerate() {
        if *byte != b'[' || bindings.in_clause(open) {
            continue;
        }
        let Some(prev) = prev_significant(masked, open) else {
            continue;
        };
        if !(is_ident_char(bytes[prev])
            || matches!(bytes[prev], b')' | b']' | b'\'' | b'"' | b'`' | b'.'))
        {
            continue;
        }
        let Some(close) = matching_bracket(masked, open, b'[', b']') else {
            continue;
        };
        let (inner_start, inner_end) = trimmed_span(masked, open + 1, close);
        let literal = frontend
            .literal_at(inner_start)
            .filter(|(_, literal_end, _)| *literal_end == inner_end);
        // Receiver chain carrying invoke: `arr[0]`, `obj.nested[0]`,
        // `[invoke][0]`.
        let receiver_carries = assignment_lhs_start(&frontend, open).is_some_and(|root_start| {
            frontend_identifiers(&masked[root_start..open])
                .into_iter()
                .any(|(word_start, word_end)| {
                    let inner = &masked[root_start + word_start..root_start + word_end];
                    bindings.containers.contains(inner)
                        || bindings.extracted.contains(inner)
                        || bindings.container_props.contains(inner)
                        || bindings.namespaces.contains(inner)
                        || bindings.callees.contains(inner)
                        || bindings.member_props.contains(inner)
                })
        });
        let numeric_index = (inner_start < inner_end
            && masked[inner_start..inner_end]
                .bytes()
                .all(|byte| byte.is_ascii_digit()))
        .then(|| masked[inner_start..inner_end].to_string());
        match literal {
            Some((_, _, value)) if bindings.member_props.contains(value) => {
                let name = value.clone();
                if let Some(call) = check_callee_occurrence(
                    source,
                    &frontend,
                    text,
                    &bindings,
                    &name,
                    open,
                    close + 1,
                )? {
                    invokes.push(call);
                }
            }
            Some((_, _, value))
                if bindings.container_props.contains(value)
                    && call_open_after(masked, close + 1).is_some() =>
            {
                let name = value.clone();
                if let Some(call) = check_callee_occurrence(
                    source,
                    &frontend,
                    text,
                    &bindings,
                    &name,
                    open,
                    close + 1,
                )? {
                    invokes.push(call);
                }
            }
            Some((_, _, value)) if bindings.namespace_props.contains(value) => {
                // `api['core'][method](...)`: dynamic access on a
                // stored namespace cannot be checked.
                let name = value.clone();
                if call_open_after(masked, close + 1).is_some() {
                    if let Some(call) = check_callee_occurrence(
                        source,
                        &frontend,
                        text,
                        &bindings,
                        &name,
                        open,
                        close + 1,
                    )? {
                        invokes.push(call);
                    }
                }
                let bracket = next_significant(masked, close + 1).and_then(|next| {
                    if bytes[next] == b'[' {
                        Some(next)
                    } else if masked[next..].starts_with("?.") && bytes.get(next + 2) == Some(&b'[')
                    {
                        Some(next + 2)
                    } else {
                        None
                    }
                });
                if let Some(dynamic_open) = bracket {
                    if let Some(dynamic_close) = matching_bracket(masked, dynamic_open, b'[', b']')
                    {
                        let (inner_start, inner_end) =
                            trimmed_span(masked, dynamic_open + 1, dynamic_close);
                        let literal = frontend
                            .literal_at(inner_start)
                            .is_some_and(|(_, literal_end, _)| *literal_end == inner_end);
                        if !literal {
                            bail!(
                                "{source}: dynamic computed access on {name} cannot \
                                 be contract-checked; use .invoke(...) with a \
                                 string literal command name"
                            );
                        }
                    }
                }
            }
            Some((_, _, value))
                if !value.is_empty()
                    && value.bytes().all(|byte| byte.is_ascii_digit())
                    && receiver_carries
                    && call_open_after(masked, close + 1).is_some() =>
            {
                // `arr[0]('vela_alpha')`: calling an element
                // extracted from a container carrying invoke.
                let name = value.clone();
                if let Some(call) = check_callee_occurrence(
                    source,
                    &frontend,
                    text,
                    &bindings,
                    &name,
                    open,
                    close + 1,
                )? {
                    invokes.push(call);
                }
            }
            Some(_) => {}
            None if numeric_index.is_some() && receiver_carries => {
                if call_open_after(masked, close + 1).is_some() {
                    let name = numeric_index.clone().unwrap_or_default();
                    if let Some(call) = check_callee_occurrence(
                        source,
                        &frontend,
                        text,
                        &bindings,
                        &name,
                        open,
                        close + 1,
                    )? {
                        invokes.push(call);
                    }
                }
            }
            None => {
                if receiver_carries {
                    bail!(
                        "{source}: dynamic computed access on a value carrying                          invoke cannot be contract-checked; use a static                          property name"
                    );
                }
                // Dynamic computed access on an import/require
                // result or a parenthesised namespace.
                let paren_open = (bytes[prev] == b')')
                    .then(|| matching_open_paren(masked, prev))
                    .flatten();
                if let Some(paren_open) = paren_open {
                    let receiver = &masked[paren_open..=prev];
                    let dynamic_receiver =
                        frontend_identifiers(receiver)
                            .into_iter()
                            .any(|(word_start, word_end)| {
                                let inner = &receiver[word_start..word_end];
                                matches!(inner, "import" | "require")
                                    || bindings.namespaces.contains(inner)
                            });
                    if dynamic_receiver {
                        bail!(
                            "{source}: dynamic computed access on the Tauri \
                             namespace cannot be contract-checked; use \
                             .invoke(...) with a string literal command name"
                        );
                    }
                }
            }
        }
    }
    Ok(invokes)
}

/// Argument keys of an invoke object literal. `masked` and
/// `original` are the same span of the masked and original source:
/// structure is read from the masked text (comments and string
/// contents cannot fake keys), quoted key values from the original.
fn parse_object_keys(source: &str, command: &str, masked: &str, original: &str) -> Result<IpcKeys> {
    let mut possible = Vec::new();
    let mut guaranteed = Vec::new();
    for (segment_start, segment_end) in split_top_level_spans(masked) {
        let (segment_start, segment_end) = trimmed_span(masked, segment_start, segment_end);
        if segment_start >= segment_end {
            continue;
        }
        let segment = &masked[segment_start..segment_end];
        if let Some(spread) = segment.strip_prefix("...") {
            let spread_start = segment_start + (segment.len() - spread.len());
            let (spread_possible, spread_guaranteed) = parse_spread_keys(
                source,
                command,
                &masked[spread_start..segment_end],
                &original[spread_start..segment_end],
            )?;
            possible.extend(spread_possible);
            guaranteed.extend(spread_guaranteed);
            continue;
        }
        let first = segment.as_bytes()[0];
        if first == b'\'' || first == b'"' {
            // Quoted key: value from the original text, escapes
            // resolved so `'run\x49d'` reads as `runId`.
            let original_segment = &original[segment_start..segment_end];
            let mut end = 1usize;
            let original_bytes = original_segment.as_bytes();
            while end < original_bytes.len() {
                if original_bytes[end] == b'\\' {
                    end += 1;
                } else if original_bytes[end] == first {
                    break;
                }
                end += 1;
            }
            if end >= original_bytes.len() {
                bail!("{source}: unterminated key in invoke('{command}')");
            }
            let key = unescape_literal(&original_segment[1..end]);
            possible.push(key.clone());
            guaranteed.push(key);
            continue;
        }
        if first == b'[' {
            // Computed literal key `['task']`; a dynamic computed
            // key cannot be checked.
            let Some(close) = matching_bracket(segment, 0, b'[', b']') else {
                bail!("{source}: cannot parse argument '{segment}' in invoke('{command}')");
            };
            let (inner_start, inner_end) = trimmed_span(segment, 1, close);
            let inner = &segment[inner_start..inner_end];
            let original_inner = &original[segment_start + inner_start..segment_start + inner_end];
            if inner.len() < 2
                || !matches!(inner.as_bytes()[0], b'\'' | b'"' | b'`')
                || inner.as_bytes()[inner.len() - 1] != inner.as_bytes()[0]
            {
                bail!(
                    "{source}: invoke('{command}') uses a dynamic computed \
                     argument key that cannot be contract-checked"
                );
            }
            let key = unescape_literal(&original_inner[1..original_inner.len() - 1]);
            possible.push(key.clone());
            guaranteed.push(key);
            continue;
        }
        let ident_len = segment
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
            .unwrap_or(segment.len());
        let rest = segment[ident_len..].trim_start();
        if ident_len == 0 || !(rest.is_empty() || rest.starts_with(':')) {
            bail!("{source}: cannot parse argument '{segment}' in invoke('{command}')");
        }
        possible.push(segment[..ident_len].to_string());
        guaranteed.push(segment[..ident_len].to_string());
    }
    Ok((possible, guaranteed))
}

/// Keys of an either-branch spread (`cond ? a : b`, `a || b`,
/// `a ?? b`): either branch may be the one spread at runtime, so
/// the possible keys are the union and the guaranteed keys are the
/// intersection of what each branch always contributes.
fn either_branch_keys(left: IpcKeys, right: IpcKeys) -> IpcKeys {
    let (mut possible, left_guaranteed) = left;
    let (right_possible, right_guaranteed) = right;
    for key in right_possible {
        if !possible.contains(&key) {
            possible.push(key);
        }
    }
    let mut guaranteed: Vec<String> = Vec::new();
    for key in left_guaranteed {
        if right_guaranteed.contains(&key) && !guaranteed.contains(&key) {
            guaranteed.push(key);
        }
    }
    (possible, guaranteed)
}

/// Keys a spread can contribute, and keys it always contributes.
/// Conditional spreads such as
/// `...(baseRef === undefined ? {} : { baseRef })` carry their keys
/// in the branch object literals, and every branch must be checked:
/// reading only the first literal lets a misspelled key in a later
/// branch pass, and counting the branch union toward required
/// arguments lets a key that one branch omits pass as sent
/// (issue #329). A branch that is not an object literal (or a
/// nested conditional of literals) cannot be checked and is
/// rejected, as is `cond || { ... }`, where the truthy side would
/// be spread.
fn parse_spread_keys(source: &str, command: &str, masked: &str, original: &str) -> Result<IpcKeys> {
    let (mut start, mut end) = trimmed_span(masked, 0, masked.len());
    while masked[start..end].starts_with('(') {
        let Some(close) = matching_bracket(masked, start, b'(', b')') else {
            bail!("{source}: cannot parse invoke('{command}') spread");
        };
        if close + 1 != end {
            break;
        }
        let trimmed = trimmed_span(masked, start + 1, close);
        start = trimmed.0;
        end = trimmed.1;
    }
    let expr = &masked[start..end];
    let slice = |from: usize, to: usize| (&masked[from..to], &original[from..to]);
    if let Some((then_branch, else_branch)) = split_top_level_ternary(expr) {
        let then_start = start + (then_branch.as_ptr() as usize - expr.as_ptr() as usize);
        let else_start = start + (else_branch.as_ptr() as usize - expr.as_ptr() as usize);
        let (then_masked, then_original) = slice(then_start, then_start + then_branch.len());
        let (else_masked, else_original) = slice(else_start, else_start + else_branch.len());
        let then_keys = parse_spread_keys(source, command, then_masked, then_original)?;
        let else_keys = parse_spread_keys(source, command, else_masked, else_original)?;
        return Ok(either_branch_keys(then_keys, else_keys));
    }
    for operator in ["||", "??"] {
        if let Some(at) = find_top_level_operator(expr, operator) {
            let (left_masked, left_original) = slice(start, start + at);
            let (right_masked, right_original) = slice(start + at + 2, end);
            let left_keys = parse_spread_keys(source, command, left_masked, left_original)?;
            let right_keys = parse_spread_keys(source, command, right_masked, right_original)?;
            return Ok(either_branch_keys(left_keys, right_keys));
        }
    }
    if let Some(at) = find_top_level_operator(expr, "&&") {
        // `cond && { ... }` spreads the literal or a falsy value,
        // which contributes no keys, so nothing it carries is
        // guaranteed even though every key must still be known.
        let (right_masked, right_original) = slice(start + at + 2, end);
        let (possible, _) = parse_spread_keys(source, command, right_masked, right_original)?;
        return Ok((possible, Vec::new()));
    }
    if expr.starts_with('{') {
        let Some(close) = matching_bracket(masked, start, b'{', b'}') else {
            bail!("{source}: cannot parse invoke('{command}') spread");
        };
        if close + 1 == end {
            return parse_object_keys(
                source,
                command,
                &masked[start + 1..close],
                &original[start + 1..close],
            );
        }
    }
    bail!(
        "{source}: invoke('{command}') spreads a non-literal \
         object that cannot be contract-checked"
    )
}

/// Byte offsets in `text` that sit outside brackets and strings.
fn top_level_offsets(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut offsets = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(active) => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == active {
                    quote = None;
                }
            }
            None => match byte {
                b'\'' | b'"' | b'`' => quote = Some(byte),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                _ if depth == 0 => offsets.push(index),
                _ => {}
            },
        }
        index += 1;
    }
    offsets
}

fn find_top_level_operator(text: &str, operator: &str) -> Option<usize> {
    top_level_offsets(text)
        .into_iter()
        .find(|&at| text[at..].starts_with(operator))
}

/// Split `cond ? then : else` at the top level, returning the two
/// branches. `?.` and `??` are not ternary markers, and a nested
/// ternary in the then branch keeps its own colon.
fn split_top_level_ternary(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let offsets = top_level_offsets(text);
    let question = offsets.iter().copied().find(|&at| {
        bytes[at] == b'?'
            && !matches!(bytes.get(at + 1), Some(b'.' | b'?'))
            && (at == 0 || bytes[at - 1] != b'?')
    })?;
    let mut nested = 1usize;
    for at in offsets.into_iter().filter(|&at| at > question) {
        match bytes[at] {
            b'?' if !matches!(bytes.get(at + 1), Some(b'.' | b'?')) && bytes[at - 1] != b'?' => {
                nested += 1;
            }
            b':' => {
                nested -= 1;
                if nested == 0 {
                    return Some((&text[question + 1..at], &text[at + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_mock_command_names(mock: &str) -> BTreeSet<String> {
    // Only positions that dispatch or assert on a command name count.
    // A bare 'vela_...' literal can also be a tool label in fixture
    // events (summaryLabel: 'vela_create'), which is not a command.
    let mut names = BTreeSet::new();
    for pattern in [
        r"case\s+'(vela_[a-z_]+)'",
        r"(?:cmd|command)\s*===\s*'(vela_[a-z_]+)'",
        r"const\s+\w*[Cc]ommand\s*=\s*'(vela_[a-z_]+)'",
    ] {
        let regex = Regex::new(pattern).unwrap();
        for captures in regex.captures_iter(mock) {
            names.insert(captures[1].to_string());
        }
    }
    if let Some(at) = mock.find("personalReads = [") {
        let open = at + "personalReads = ".len();
        if let Some((inner, _)) = balanced_inner(mock, open, b'[', b']') {
            let regex = Regex::new(r"'(vela_[a-z_]+)'").unwrap();
            for captures in regex.captures_iter(inner) {
                names.insert(captures[1].to_string());
            }
        }
    }
    // Handler-object keys: `vela_memory: (args) => { ... }`.
    for line in mock.lines() {
        let line = line.trim_start();
        if let Some((name, _)) = line.split_once(':') {
            if name.starts_with("vela_")
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                names.insert(name.to_string());
            }
        }
    }
    names
}

/// Arguments for the `cargo metadata` probe in `cargo_target_dir`.
///
/// `--locked` is load-bearing: this runs before the `--locked` release
/// builds in `build_portable`, so without it a `Cargo.toml`/`Cargo.lock`
/// mismatch would be silently re-resolved here, rewriting the lockfile
/// and letting the later `--locked` builds pass against dependencies
/// that were never reviewed. `--frozen` would additionally forbid
/// network/cache updates, which packaging does not need to forbid and
/// the `--locked` builds do not either, so `--locked` keeps the probe
/// consistent with the builds that follow it.
const CARGO_METADATA_ARGS: [&str; 5] =
    ["metadata", "--format-version", "1", "--no-deps", "--locked"];

fn cargo_target_dir(root: &Path) -> Result<PathBuf> {
    let output = Command::new("cargo")
        .args(CARGO_METADATA_ARGS)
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

fn yget<'a>(value: &'a YamlValue, key: &str) -> Option<&'a YamlValue> {
    let map = value.as_mapping()?;
    if let Some(found) = map.get(YamlValue::String(key.to_owned())) {
        return Some(found);
    }
    if key == "on" {
        return map.get(YamlValue::Bool(true));
    }
    None
}

fn parse_yaml(text: &str, label: &str) -> Result<YamlValue> {
    serde_yaml::from_str(text).with_context(|| format!("parse {label} as YAML"))
}

fn job<'a>(doc: &'a YamlValue, name: &str, label: &str) -> Result<&'a YamlValue> {
    yget(
        yget(doc, "jobs").with_context(|| format!("{label} missing jobs"))?,
        name,
    )
    .with_context(|| format!("{label} missing job `{name}`"))
}

fn has_write_permission(job: &YamlValue) -> bool {
    let Some(perms) = yget(job, "permissions") else {
        return false;
    };
    if let Some(text) = perms.as_str() {
        return text == "write-all";
    }
    perms
        .as_mapping()
        .map(|map| {
            map.values()
                .any(|v| matches!(v.as_str(), Some("write") | Some("write-all")))
        })
        .unwrap_or(false)
}

fn steps<'a>(job: &'a YamlValue, job_name: &str) -> Result<Vec<&'a YamlValue>> {
    if step_uses(job).starts_with("./") || step_uses(job).contains("/.github/workflows/") {
        return Ok(Vec::new());
    }
    let list = yget(job, "steps")
        .and_then(YamlValue::as_sequence)
        .with_context(|| format!("job `{job_name}` has no steps sequence"))?;
    Ok(list.iter().collect())
}

fn step_run(step: &YamlValue) -> &str {
    yget(step, "run").and_then(YamlValue::as_str).unwrap_or("")
}

fn step_uses(step: &YamlValue) -> &str {
    yget(step, "uses").and_then(YamlValue::as_str).unwrap_or("")
}

fn is_checkout_step(step: &YamlValue) -> bool {
    let needle = ["check", "out"].concat();
    step_uses(step)
        .split_once('@')
        .map(|(repo, _)| repo == format!("actions/{needle}"))
        .unwrap_or(false)
}

fn step_persist_credentials_is_false(step: &YamlValue) -> bool {
    yget(step, "with")
        .and_then(|with| yget(with, "persist-credentials"))
        .and_then(YamlValue::as_bool)
        == Some(false)
}

fn job_mentions_secrets(job: &YamlValue) -> Result<bool> {
    let dump = serde_yaml::to_string(job)?;
    Ok(dump.contains("secrets."))
}

/// Permissions must be exactly `{contents: <level>}`: checking only
/// that `contents: read` is present would let a top-level or job
/// block quietly add `id-token: write` / `actions: write` beside it
/// (PR #439 round 16), and the `read-all`/`write-all` string forms
/// are not the shipped shape either.
fn permissions_exactly(node: &YamlValue, level: &str) -> bool {
    let Some(map) = yget(node, "permissions").and_then(YamlValue::as_mapping) else {
        return false;
    };
    map.len() == 1
        && map
            .get(YamlValue::String("contents".to_owned()))
            .and_then(YamlValue::as_str)
            == Some(level)
}

/// The local verify gate in `.vela.yaml` must cover the same surfaces
/// as AGENTS.md and CI: a frontend-only, workflow-only or docs-only
/// change must not pass local acceptance on a cargo step alone, or on
/// no step at all (issue #179). Deleting a step or narrowing its
/// `when` patterns fails here, and CI runs this check in repo-checks.
fn check_verify_config() -> Result<()> {
    let root = workspace_root()?;
    let text = fs::read_to_string(root.join(".vela.yaml")).context("read .vela.yaml")?;
    check_verify_config_text(&text)?;
    println!("verify config coverage check passed");
    Ok(())
}

fn check_verify_config_text(text: &str) -> Result<()> {
    let doc = parse_yaml(text, ".vela.yaml")?;
    let verify = yget(&doc, "verify").context(".vela.yaml missing verify")?;
    for tier in ["fast", "full"] {
        let list = yget(verify, tier)
            .and_then(YamlValue::as_sequence)
            .with_context(|| format!(".vela.yaml verify.{tier} must be a step sequence"))?;
        let steps: Vec<(Vec<String>, String)> = list
            .iter()
            .map(|step| {
                let when = yget(step, "when")
                    .and_then(YamlValue::as_sequence)
                    .map(|patterns| {
                        patterns
                            .iter()
                            .filter_map(|pattern| pattern.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                (when, step_run(step).to_owned())
            })
            .collect();
        let covered = |pattern: &str, needles: &[&str]| {
            steps.iter().any(|(when, run)| {
                when.iter().any(|entry| entry == pattern)
                    && needles.iter().all(|needle| run.contains(needle))
            })
        };
        let repo_checks = [
            "check-workflow-pins",
            "check-release-workflow",
            "check-verify-config",
        ];
        if !covered("apps/web/**", &["pnpm --dir apps/web typecheck"]) {
            bail!("verify.{tier} must typecheck the frontend on apps/web/** changes");
        }
        if tier == "full"
            && !covered(
                "apps/web/**",
                &["pnpm --dir apps/web test", "pnpm --dir apps/web build"],
            )
        {
            bail!("verify.full must test and build the frontend on apps/web/** changes");
        }
        if !covered(".github/**", &repo_checks) {
            bail!("verify.{tier} must run the repository checks on .github/** changes");
        }
        if !covered("*.md", &repo_checks) {
            bail!("verify.{tier} must run the repository checks on *.md changes");
        }
        let rust_needle = if tier == "fast" {
            "cargo +nightly check"
        } else {
            "cargo +nightly test"
        };
        if !covered("crates/**", &[rust_needle]) {
            bail!("verify.{tier} must run `{rust_needle}` on crates/** changes");
        }
    }
    Ok(())
}

/// The only step/job conditions allowed in the gated workflows, and
/// only at their shipped positions (see check_if_allowed): an
/// evidence upload that must run even on failure, and the optional
/// manual-dispatch-only WSL/browser smokes. Any other `if:` — above
/// all `if: false` in any spelling — can silently skip a gate job or
/// step while every textual check still passes (issue #293), so a new
/// legitimate condition must be added here deliberately.
const DISPATCH_ONLY_IF: &str =
    "github.event_name == 'workflow_dispatch' && github.workflow == 'CI'";

fn condition_text(value: Option<&YamlValue>) -> Option<String> {
    match value? {
        YamlValue::Bool(flag) => Some(flag.to_string()),
        YamlValue::String(text) => {
            let text = text.trim();
            let text = text
                .strip_prefix("${{")
                .and_then(|rest| rest.strip_suffix("}}"))
                .map(str::trim)
                .unwrap_or(text);
            Some(text.to_owned())
        }
        _ => Some(String::new()),
    }
}

fn check_if_allowed(label: &str, job_name: &str, node: &YamlValue, what: &str) -> Result<()> {
    // The allowlist is positional, not just textual (PR #439
    // round 16): the dispatch-only condition is false on PR/push
    // and under the release workflow_call, so allowing it on any
    // ci.yml step let it skip a gate step (clippy, or the
    // repo-checks checker step itself) while the job stayed
    // green and the run-script pin still matched. Only the
    // shipped optional positions may carry it, identified by
    // job + step name + the step's own run/uses shape so renaming
    // a gate step to an optional step's name does not qualify
    // (changing its script to match would break the script pin).
    // `always()` likewise only on evidence uploads and the
    // checks aggregator job.
    if let Some(condition) = condition_text(yget(node, "if")) {
        let step_name = yget(node, "name").and_then(YamlValue::as_str);
        let uses_action = step_uses(node).split('@').next().unwrap_or("");
        let with_value = |key: &str| {
            yget(node, "with")
                .and_then(|with| yget(with, key))
                .and_then(YamlValue::as_str)
        };
        let allowed = if condition == "always()" {
            (what == "job" && label == "ci.yml" && job_name == "checks")
                || (what == "step" && uses_action == "actions/upload-artifact")
        } else if condition == DISPATCH_ONLY_IF {
            label == "ci.yml"
                && ((what == "job" && job_name == "wsl-smoke")
                    || (what == "step"
                        && ((job_name == "native-linux"
                            && step_name
                                == Some("Prepare isolated Ubuntu filesystem for WSL2")
                            && step_run(node)
                                .contains("docker export --output=ubuntu.tar vela-smoke"))
                            || (job_name == "native-linux"
                                && uses_action == "actions/upload-artifact"
                                && with_value("name") == Some("wsl-smoke")
                                && with_value("path") == Some("ubuntu.tar"))
                            || (job_name == "native-windows"
                                && step_name
                                    == Some("Smoke test the optional browser MCP server")
                                && step_run(node).contains(
                                    "cargo test --release --locked -p vela-core --lib live_playwright",
                                )))))
        } else {
            false
        };
        if !allowed {
            bail!(
                "{label} job `{job_name}` {what} has a non-allowlisted if condition: {condition}"
            );
        }
    }
    Ok(())
}

fn check_continue_on_error_absent(
    label: &str,
    job_name: &str,
    node: &YamlValue,
    what: &str,
) -> Result<()> {
    if let Some(value) = yget(node, "continue-on-error") {
        // Only a real YAML boolean false is disabled; a quoted
        // 'False' relies on GitHub's string-to-boolean coercion,
        // which is not verified, so it is rejected like `true`.
        let disabled = value.as_bool() == Some(false);
        if !disabled {
            bail!("{label} job `{job_name}` {what} must not set continue-on-error");
        }
    }
    Ok(())
}

fn check_job_execution_guards(label: &str, job_name: &str, job_val: &YamlValue) -> Result<()> {
    check_if_allowed(label, job_name, job_val, "job")?;
    check_continue_on_error_absent(label, job_name, job_val, "job")?;
    if yget(job_val, "defaults").is_some() {
        bail!("{label} job `{job_name}` must not set defaults (shell override bypass)");
    }
    // A matrix can exclude the only meaningful combination or fan a
    // gate out into variants nobody required; gated jobs run as-is.
    if yget(job_val, "strategy").is_some() {
        bail!("{label} job `{job_name}` must not set strategy/matrix");
    }
    // A container image or service can shadow cargo/pnpm with
    // shims that always succeed; gated jobs run on the plain
    // GitHub-hosted image.
    if yget(job_val, "container").is_some() || yget(job_val, "services").is_some() {
        bail!("{label} job `{job_name}` must not set container/services");
    }
    if let Some(runs_on) = yget(job_val, "runs-on") {
        let allowed = runs_on
            .as_str()
            .is_some_and(|image| matches!(image, "ubuntu-24.04" | "windows-2025"));
        if !allowed {
            bail!("{label} job `{job_name}` runs-on must be ubuntu-24.04 or windows-2025");
        }
    }
    // Only the two known reusable-workflow jobs may delegate;
    // turning a gate job into a call to some other workflow would
    // replace its steps wholesale.
    if let Some(uses) = yget(job_val, "uses").and_then(YamlValue::as_str) {
        let allowed = (label == "ci.yml"
            && job_name == "windows-worktrees"
            && uses == "./.github/workflows/windows-worktree-acceptance.yml")
            || (label == "release.yml"
                && job_name == "ci-gates"
                && uses == "./.github/workflows/ci.yml");
        if !allowed {
            bail!("{label} job `{job_name}` must not call reusable workflow `{uses}`");
        }
    }
    Ok(())
}

/// Remove quote/backslash splitting from one token: `'exit'`,
/// `e''xit`, `e\xit`, `$'exit'` and `e$''xit` are all the `exit`
/// builtin (issue #293). A `$` only disappears when it introduces
/// a quoted string (`$'...'`, `$"..."`); `$name` keeps its `$` so
/// constructed-name checks can still see the expansion.
fn dequote_token(token: &str) -> String {
    let mut out = String::new();
    let mut chars = token.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            // ANSI-C quoting decodes escapes: `$'\x65xit'` and
            // `$'\145xit'` are both the `exit` builtin, so the
            // decoded spelling must hit the same guards.
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                while let Some(inner) = chars.next() {
                    match inner {
                        '\'' => break,
                        '\\' => match chars.next() {
                            Some('x') => {
                                let mut value = 0u32;
                                let mut digits = 0;
                                while digits < 2 {
                                    match chars.peek().and_then(|c| c.to_digit(16)) {
                                        Some(digit) => {
                                            value = value * 16 + digit;
                                            digits += 1;
                                            chars.next();
                                        }
                                        None => break,
                                    }
                                }
                                match char::from_u32(value) {
                                    Some(decoded) if digits > 0 => out.push(decoded),
                                    _ if digits == 0 => out.push('x'),
                                    _ => {}
                                }
                            }
                            Some(first @ '0'..='7') => {
                                let mut value = first.to_digit(8).unwrap_or(0);
                                let mut digits = 1;
                                while digits < 3 {
                                    match chars.peek().and_then(|c| c.to_digit(8)) {
                                        Some(digit) => {
                                            value = value * 8 + digit;
                                            digits += 1;
                                            chars.next();
                                        }
                                        None => break,
                                    }
                                }
                                if let Some(decoded) = char::from_u32(value) {
                                    out.push(decoded);
                                }
                            }
                            // `$'\u0065xit'` / `$'\U00000065xit'`
                            // decode to `exit` just like the
                            // hex/octal spellings above.
                            Some(kind @ ('u' | 'U')) => {
                                let width = if kind == 'u' { 4 } else { 8 };
                                let mut value = 0u32;
                                let mut digits = 0;
                                while digits < width {
                                    match chars.peek().and_then(|c| c.to_digit(16)) {
                                        Some(digit) => {
                                            value = value * 16 + digit;
                                            digits += 1;
                                            chars.next();
                                        }
                                        None => break,
                                    }
                                }
                                match char::from_u32(value) {
                                    Some(decoded) if digits == width => out.push(decoded),
                                    _ => out.push(kind),
                                }
                            }
                            Some('n') => out.push('\n'),
                            Some('r') => out.push('\r'),
                            Some('t') => out.push('\t'),
                            Some(other) => out.push(other),
                            None => {}
                        },
                        _ => out.push(inner),
                    }
                }
            }
            '\'' | '"' | '\\' | '`' => {}
            '$' if chars.peek() == Some(&'"') => {}
            _ => out.push(ch),
        }
    }
    out
}

/// Split one shell segment into words respecting quotes, so
/// `FOO="a b" exit 0` is three words and the assignment prefix
/// cannot hide the `exit` behind a quoted space (issue #293).
/// Quote characters stay in the returned words; callers dequote.
fn split_shell_words(lower: &str) -> Vec<&str> {
    let bytes = lower.as_bytes();
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'\\' if !in_single => i += 1,
            _ if !in_single && !in_double && bytes[i].is_ascii_whitespace() => {
                if let Some(begin) = start.take() {
                    words.push(&lower[begin..i]);
                }
            }
            _ => {}
        }
        if start.is_none() && i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            start = Some(i);
        }
        i += 1;
    }
    if let Some(begin) = start {
        words.push(&lower[begin..]);
    }
    words
}

/// `NAME=value` prefix before a command (`FOO=1 exit 0` still
/// runs `exit`). Input is already lowercased.
fn is_assignment_prefix(token: &str) -> bool {
    let Some((name, _value)) = token.split_once('=') else {
        return false;
    };
    let name = name.strip_suffix('+').unwrap_or(name);
    !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch == '_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

/// Strip shell prefixes that do not change which command runs
/// (`command`/`builtin`, a leading backslash, a path prefix, block
/// keywords like `then`, `NAME=value` assignments, quote splitting,
/// the pwsh `&` call operator) so first-token guards cannot be
/// bypassed by spelling the same command differently (issue #293):
/// `command exec true`, `\exit 0`, `FOO=1 exit 0`, `'exit' 0` and
/// `/usr/bin/git checkout` must hit the same guards as the bare
/// spellings.
fn effective_tokens(lower: &str) -> Vec<String> {
    let tokens: Vec<&str> = split_shell_words(lower);
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].trim_start_matches(['\\', '{', '(', '!', '&']);
        let plain = dequote_token(token);
        if token.is_empty() && index + 1 < tokens.len() {
            index += 1;
            continue;
        }
        // A leading redirection chain does not change which
        // command runs: `>/tmp/x exit 0`, `2> /dev/null git
        // checkout` and the fd-allocation spelling
        // `{fd}>/tmp/x exit 0` all run the word after it.
        if is_redirection_word(tokens[index]) {
            let bare = is_bare_redirection(tokens[index]);
            index += 1;
            if bare && index < tokens.len() {
                index += 1;
            }
            continue;
        }
        if matches!(plain.as_str(), "then" | "else" | "do" | "elif") && index + 1 < tokens.len() {
            index += 1;
            continue;
        }
        if matches!(plain.as_str(), "command" | "builtin") && index + 1 < tokens.len() {
            index += 1;
            while index < tokens.len() && tokens[index].starts_with('-') {
                index += 1;
            }
            continue;
        }
        // `time exit 0` / `time -p exit 0`: the shell keyword
        // runs the following command in this shell.
        if plain == "time" && index + 1 < tokens.len() {
            index += 1;
            while index + 1 < tokens.len()
                && (tokens[index].starts_with('-') || is_assignment_prefix(tokens[index]))
            {
                index += 1;
            }
            continue;
        }
        // Wrapper commands run the command after them:
        // `env git checkout`, `timeout 30 git checkout`,
        // `sudo -u root git checkout`, `coproc git checkout`
        // and friends must hit the same guards as the bare
        // command. Skip the wrapper, its flags (with values
        // for the flags that take one), `NAME=value` pairs
        // (`env FOO=1 ...`) and a leading duration
        // (`timeout 30 ...`). Flag tables are per wrapper: a
        // shared table lets `env -i git ...`, `sudo -n git
        // ...`, `setsid -c git ...` and `xargs -i git ...`
        // swallow the command as a flag value, because `-i`
        // takes a value for stdbuf/xargs-`-I` but not for
        // env/sudo/setsid. Input is lowercased, so case pairs
        // (`-i`/`-I`, `-e`/`-E`, `-p`/`-P`, `-l`/`-L`) merge;
        // for those, the next word is only consumed as the
        // value when it cannot be the command itself
        // (`xargs -I {} git ...` vs `xargs -i git ...`).
        if matches!(
            plain.as_str(),
            "env"
                | "timeout"
                | "nohup"
                | "sudo"
                | "coproc"
                | "nice"
                | "stdbuf"
                | "setsid"
                | "xargs"
                | "ionice"
                | "taskset"
                | "chrt"
                | "unbuffer"
                | "flock"
        ) && index + 1 < tokens.len()
        {
            let wrapper = plain.clone();
            index += 1;
            let mut split_string: Option<String> = None;
            let mut positional_seen = false;
            while index < tokens.len() {
                let token = tokens[index];
                let token_plain = dequote_token(token);
                if token == "--" {
                    index += 1;
                    // `flock -- /tmp/lock git ...`: the lock
                    // file still precedes the command after
                    // the separator.
                    if wrapper == "flock" && !positional_seen {
                        continue;
                    }
                    break;
                }
                if matches!(wrapper.as_str(), "env" | "sudo") && is_assignment_prefix(&token_plain)
                {
                    index += 1;
                    continue;
                }
                if token.starts_with('-') && token.len() > 1 {
                    // Long flags: `--flag=value` carries its
                    // value; a separate value is consumed only
                    // for the flags that take one in this
                    // wrapper. Optional-value long flags
                    // (`--preserve-env`, `--block-signal`)
                    // never consume the next word.
                    if let Some(long) = token.strip_prefix("--") {
                        let (flag, attached) = match long.split_once('=') {
                            Some((flag, value)) => (flag, Some(value.to_owned())),
                            None => (long, None),
                        };
                        let takes_value = match wrapper.as_str() {
                            "env" => matches!(flag, "unset" | "chdir" | "split-string"),
                            "timeout" => matches!(flag, "kill-after" | "signal"),
                            "sudo" => matches!(
                                flag,
                                "user"
                                    | "other-user"
                                    | "group"
                                    | "host"
                                    | "prompt"
                                    | "chdir"
                                    | "close-from"
                                    | "role"
                                    | "type"
                                    | "root"
                                    | "command-timeout"
                                    | "auth-type"
                            ),
                            "nice" => flag == "adjustment",
                            "stdbuf" => matches!(flag, "input" | "output" | "error"),
                            "xargs" => matches!(
                                flag,
                                "arg-file"
                                    | "delimiter"
                                    | "eof"
                                    | "replace"
                                    | "max-lines"
                                    | "max-args"
                                    | "max-procs"
                                    | "max-chars"
                                    | "process-slot-var"
                            ),
                            "ionice" => {
                                matches!(flag, "class" | "classdata" | "pid" | "pgid" | "uid")
                            }
                            "taskset" => matches!(flag, "cpu-list" | "pid"),
                            "chrt" => matches!(
                                flag,
                                "pid" | "sched-runtime" | "sched-period" | "sched-deadline"
                            ),
                            "flock" => {
                                matches!(flag, "timeout" | "conflict-exit-code" | "command")
                            }
                            _ => false,
                        };
                        index += 1;
                        let value = match attached {
                            Some(value) => Some(dequote_token(&value)),
                            None if takes_value && index < tokens.len() => {
                                let value = dequote_token(tokens[index]);
                                index += 1;
                                Some(value)
                            }
                            None => None,
                        };
                        if (wrapper == "env" && flag == "split-string")
                            || (wrapper == "flock" && flag == "command")
                        {
                            // `flock /tmp/lock --command 'git
                            // checkout ...'` executes the
                            // command string like `env -S`.
                            split_string = value;
                            break;
                        }
                        continue;
                    }
                    // Short-flag cluster: `-iu PATH`, `-nu
                    // root`, `-oL`. A value-taking letter
                    // consumes the rest of the cluster or the
                    // next word; a no-value letter is skipped.
                    let cluster = &token[1..];
                    let mut consumed_next = false;
                    for (position, ch) in cluster.char_indices() {
                        let rest = &cluster[position + ch.len_utf8()..];
                        // `env -S 'git checkout ...'` and
                        // `flock /tmp/lock -c 'git checkout
                        // ...'` execute the split/command
                        // string as the command; it is not a
                        // flag value to skip over.
                        if (wrapper == "env" && ch == 's') || (wrapper == "flock" && ch == 'c') {
                            if rest.is_empty() {
                                if index + 1 < tokens.len() {
                                    split_string = Some(dequote_token(tokens[index + 1]));
                                    consumed_next = true;
                                }
                            } else {
                                split_string =
                                    Some(dequote_token(rest.strip_prefix('=').unwrap_or(rest)));
                            }
                            break;
                        }
                        let takes_value = match wrapper.as_str() {
                            "env" => matches!(ch, 'u' | 'c' | 'p'),
                            "timeout" => matches!(ch, 'k' | 's'),
                            "sudo" => {
                                matches!(ch, 'u' | 'g' | 'h' | 'p' | 'c' | 'd' | 'r' | 't' | 'a')
                            }
                            "nice" => ch == 'n',
                            "stdbuf" => matches!(ch, 'i' | 'o' | 'e'),
                            "xargs" => matches!(ch, 'a' | 'd' | 'n' | 's' | 'j'),
                            "ionice" => matches!(ch, 'c' | 'n' | 'p' | 'u'),
                            "taskset" => matches!(ch, 'c' | 'p'),
                            "chrt" => matches!(ch, 'p' | 't'),
                            // flock: `-w` timeout and `-E`
                            // conflict exit code take values
                            // (`-E` lowercases to `e`); `-s`,
                            // `-x`, `-u`, `-n`, `-o`, `-F`,
                            // `-v` do not, and `-c` is the
                            // command string handled above.
                            "flock" => matches!(ch, 'w' | 'e'),
                            _ => false,
                        };
                        // Case-merged optional/required pairs:
                        // consume the next word only when it
                        // cannot be the command (`xargs -I {}
                        // git` but not `xargs -i git`, `xargs
                        // -P 4 git` but not `xargs -p git`).
                        let ambiguous = (wrapper == "xargs" && matches!(ch, 'i' | 'e' | 'l' | 'p'))
                            || (wrapper == "chrt" && ch == 'd');
                        if takes_value || ambiguous {
                            if !rest.is_empty() {
                                // Attached value (`-uPATH`,
                                // `-oL`, `-I{}`): the cluster
                                // ends here.
                                break;
                            }
                            let next_is_command = tokens.get(index + 1).is_some_and(|next| {
                                let next = dequote_token(next);
                                let base = next.rsplit(['/', '\\']).next().unwrap_or(&next);
                                let base = base.strip_suffix(".exe").unwrap_or(base);
                                next.starts_with('-')
                                    || matches!(
                                        base,
                                        "git"
                                            | "cargo"
                                            | "pnpm"
                                            | "npm"
                                            | "node"
                                            | "python"
                                            | "python3"
                                            | "perl"
                                            | "ruby"
                                            | "php"
                                            | "bash"
                                            | "sh"
                                            | "zsh"
                                            | "dash"
                                            | "ksh"
                                            | "pwsh"
                                            | "powershell"
                                            | "cmd"
                                            | "docker"
                                            | "wsl"
                                            | "exit"
                                            | "return"
                                            | "exec"
                                            | "eval"
                                            | "env"
                                            | "sudo"
                                            | "timeout"
                                            | "xargs"
                                            | "true"
                                            | "false"
                                            | "gh"
                                            | "rustc"
                                    )
                                    || base.ends_with(".sh")
                                    || base.ends_with(".ps1")
                                    || base.ends_with(".bat")
                                    || base.ends_with(".cmd")
                                    || base.ends_with(".exe")
                            });
                            if takes_value || !next_is_command {
                                consumed_next = index + 1 < tokens.len();
                            }
                            break;
                        }
                        // No-value letter: keep scanning the
                        // cluster (`-in`, `-0`, `-10`).
                    }
                    index += 1;
                    if consumed_next {
                        index += 1;
                    }
                    if split_string.is_some() {
                        break;
                    }
                    continue;
                }
                if token == "-" {
                    // `env - git ...` / `sudo - git ...`: a
                    // lone dash is a flag, not the command.
                    index += 1;
                    continue;
                }
                // One positional precedes the command for
                // timeout (duration), taskset (mask), chrt
                // (priority) and flock (lock file/directory/
                // fd): `timeout 30 git ...`, `taskset 0x1
                // git ...`, `chrt -f 10 git ...`,
                // `flock /tmp/lock git checkout ...`.
                if !positional_seen
                    && (wrapper == "flock"
                        || (wrapper == "timeout"
                            && (token_plain == "inf"
                                || token_plain == "infinity"
                                || token_plain
                                    .chars()
                                    .next()
                                    .is_some_and(|ch| ch.is_ascii_digit() || ch == '.')))
                        || (wrapper == "taskset"
                            && !token_plain.is_empty()
                            && token_plain
                                .chars()
                                .all(|ch| ch.is_ascii_hexdigit() || matches!(ch, 'x' | ',' | '-')))
                        || (wrapper == "chrt"
                            && !token_plain.is_empty()
                            && token_plain.chars().all(|ch| ch.is_ascii_digit())))
                {
                    positional_seen = true;
                    index += 1;
                    continue;
                }
                break;
            }
            if let Some(split) = split_string {
                // The split string is the command, with any
                // words after it as extra arguments:
                // `env -S 'git checkout' HEAD~1`.
                let mut synthetic = split;
                for token in &tokens[index..] {
                    synthetic.push(' ');
                    synthetic.push_str(token);
                }
                return effective_tokens(&synthetic);
            }
            continue;
        }
        // `FOO=(a b) exit 0`: an array assignment prefix spans
        // several words; skip through the closing paren so the
        // command after it is the effective first token.
        if plain.contains("=(") {
            let name = plain.split('=').next().unwrap_or("");
            let name = name.strip_suffix('+').unwrap_or(name);
            if !name.is_empty()
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
            {
                while index < tokens.len() && !tokens[index].ends_with(')') {
                    index += 1;
                }
                index += 1;
                continue;
            }
        }
        // `FOO=1 exit 0` / `FOO=1 git checkout`: the assignment
        // prefix does not change which command runs. An
        // assignment whose value opens a command substitution
        // that this token does not close
        // (`result="$(cargo ... -- "${args[@]}")"`) is the
        // whole command, not a prefix: the following words are
        // still inside the substitution.
        let assignment_complete =
            tokens[index].matches("$(").count() <= tokens[index].matches(')').count();
        if is_assignment_prefix(&plain) && assignment_complete && index + 1 < tokens.len() {
            index += 1;
            continue;
        }
        break;
    }
    if index >= tokens.len() {
        return Vec::new();
    }
    let first = tokens[index].trim_start_matches(['\\', '{', '(', '!', '&']);
    // `exit}` is still `exit`, but a lone `}`/`)` closer segment
    // must keep its identity for block-depth tracking.
    let stripped = first.trim_end_matches(['}', ')']);
    let first = if stripped.is_empty() { first } else { stripped };
    // Dequote first so `'exit'`/`e''xit` hit the same guards as
    // the bare spelling; then a path prefix (`/usr/bin/git`,
    // `.\tools\git.exe`) reduces to its basename. A backslash
    // can also split a bare word (`e\xit`), so when removing
    // backslashes yields a known command and the basename does
    // not, the de-backslashed spelling wins.
    let dequoted: String = first
        .chars()
        .filter(|ch| !matches!(ch, '\'' | '"' | '`'))
        .collect();
    let basename = dequoted.rsplit(['/', '\\']).next().unwrap_or(&dequoted);
    let basename = basename.strip_suffix(".exe").unwrap_or(basename);
    let joined = dequote_token(first);
    let joined = joined.strip_suffix(".exe").unwrap_or(&joined);
    const KNOWN_COMMANDS: &[&str] = &[
        "exit",
        "return",
        "exec",
        "trap",
        "hash",
        "eval",
        "source",
        "alias",
        "set",
        "git",
        "break",
        "continue",
        "throw",
        "false",
        "true",
        "export",
        "declare",
        "local",
        "typeset",
        "readonly",
        "printf",
        "read",
        "for",
        "while",
        "until",
        "foreach",
        "case",
        "switch",
        "if",
        "function",
        "set-alias",
        "new-alias",
        "sal",
        "nal",
        "invoke-expression",
        "iex",
        "cargo",
        "pnpm",
        "npm",
        "node",
        "python",
        "python3",
        "gh",
        "rustc",
        "cmd",
        "set-item",
        "new-item",
        "remove-item",
        "clear-item",
        "set-content",
        "mapfile",
        "readarray",
        "getopts",
        "select",
        "unset",
        "cd",
        "pushd",
        "set-location",
        "out-file",
        "add-content",
        "clear-content",
        "env",
        "timeout",
        "nohup",
        "sudo",
        "coproc",
        "nice",
        "stdbuf",
        "setsid",
        "xargs",
        "flock",
        "awk",
        "gawk",
        "mawk",
        "nawk",
        "sed",
        "rustup",
        "watch",
        "script",
        "strace",
        "valgrind",
        "xvfb-run",
        "systemd-run",
        "unshare",
        "nsenter",
        "test",
        "shopt",
        "push-location",
        "pop-location",
        "popd",
        "invoke-command",
        "icm",
        "start-process",
        "start-job",
        "filter",
        "cli",
        "copy-item",
        "move-item",
        "rename-item",
        "bash",
        "sh",
        "zsh",
        "dash",
        "ksh",
        "pwsh",
        "powershell",
        "find",
        "cp",
        "copy",
        "mv",
        "move",
        "rm",
        "del",
        "erase",
        "perl",
        "ruby",
        "php",
        "docker",
        "wsl",
        "cmake",
        "ninja",
        "setpriv",
        "prlimit",
        "sv",
        // Variable cmdlets and aliases: `c\lv` must reduce
        // to the banned `clv` like `sv` does.
        "clear-variable",
        "remove-variable",
        "set-variable",
        "get-variable",
        "new-variable",
        "clv",
        "rv",
        "nv",
        "gv",
        // Executing interpreters/debuggers rejected whole
        // below, plus trailing natives named in the
        // LASTEXITCODE reversal comment.
        "gdb",
        "go",
        "java",
        "sqlite3",
        "forfiles",
        "clip",
        "cargo-clippy",
        "git-lfs",
    ];
    // A lone assignment keeps its `NAME=` spelling even when
    // the value contains a path (`folder="release/vela-..."`):
    // reducing it to the basename would make it look like a
    // dynamic command name.
    let first = if is_assignment_prefix(joined)
        || (KNOWN_COMMANDS.contains(&joined) && !KNOWN_COMMANDS.contains(&basename))
    {
        joined
    } else {
        basename
    };
    let mut effective = vec![first.to_owned()];
    effective.extend(tokens[index + 1..].iter().map(|token| (*token).to_owned()));
    effective
}

/// An `exit`/`return` argument only proves failure when it is an
/// explicit non-zero integer literal or the pwsh `$LASTEXITCODE`
/// propagation idiom. `exit +0`, `exit -0`, `exit $(true)` and
/// `exit $code` can all be zero, so they are rejected like
/// `exit 0` (issue #293).
fn exit_arg_is_failure(arg: &str) -> bool {
    let arg = arg.trim_end_matches(['}', ';', ')']);
    if matches!(arg, "$lastexitcode" | "${lastexitcode}") {
        return true;
    }
    // Only 1..=255 proves failure: `exit 256` is taken modulo
    // 256 by bash (and truncated as a process exit code), so it
    // exits 0 and swallows the failure it was meant to report.
    let digits = arg.strip_prefix('+').unwrap_or(arg);
    !digits.is_empty()
        && digits.chars().all(|ch| ch.is_ascii_digit())
        && digits
            .parse::<u32>()
            .is_ok_and(|value| (1..=255).contains(&value))
}

/// Env names that must never be assigned inside `run:` either:
/// compiler flags silence clippy, `PATH`/`BASH_ENV`/`hash`-style
/// shims replace the gate tools, and loader/interpreter hooks
/// (`LD_PRELOAD`, `NODE_OPTIONS`, `PYTHONPATH`) run code before
/// the gate command itself.
const DANGEROUS_ENV_NAMES: &[&str] = &[
    "path",
    "rustflags",
    "cargo_encoded_rustflags",
    "rustdocflags",
    "rustc",
    "cargo",
    // Cargo's config-file env spellings reach the same slots
    // as `RUSTFLAGS`/`RUSTC`/`RUSTDOCFLAGS`:
    // `CARGO_BUILD_RUSTFLAGS=--cap-lints=allow` silences
    // clippy, `CARGO_BUILD_RUSTC`/`RUSTC_WORKSPACE_WRAPPER`
    // swap the compiler, and a run-time `RUSTUP_TOOLCHAIN=`
    // swaps the pinned toolchain (the job-level env field
    // stays allowlisted with its pinned value in
    // `check_env_guards`; only run-internal assignment is
    // rejected here). The per-target spellings
    // (`CARGO_TARGET_<triple>_RUSTFLAGS` and friends) are
    // pattern names, matched in `is_dangerous_env_name`.
    "cargo_build_rustflags",
    "cargo_build_rustdocflags",
    "cargo_encoded_rustdocflags",
    "cargo_build_rustdoc",
    "cargo_build_rustc",
    "rustc_workspace_wrapper",
    "rustdoc",
    "rustup_toolchain",
    "cc",
    "cxx",
    "ld_preload",
    // `LD_LIBRARY_PATH` retargets shared-library lookup
    // for every later native command, like `LD_PRELOAD`
    // retargets the loader itself.
    "ld_library_path",
    "dyld_insert_libraries",
    "bash_env",
    "rustc_wrapper",
    "cargo_build_rustc_wrapper",
    "node_options",
    "pythonpath",
    "home",
    // Config/profile roots retarget where tools read their
    // configuration (`XDG_CONFIG_HOME` for git/gh,
    // `USERPROFILE` for the Windows profile tools resolve
    // through), and editor/pager/loader hooks run a chosen
    // program on the gate's behalf (`EDITOR`/`VISUAL` for
    // git, `PAGER`/`LESSOPEN` for paged output, `LD_AUDIT`
    // like `LD_PRELOAD`). No shipped env field or step
    // assigns any of these (the env-field allowlist in
    // `check_env_guards` enumerates the shipped keys).
    "xdg_config_home",
    "userprofile",
    "editor",
    "visual",
    "pager",
    "ld_audit",
    "lessopen",
    "cargo_home",
    // `cargo` is a rustup proxy: with the toolchain pinned
    // it resolves through
    // `$RUSTUP_HOME/toolchains/<pinned>-<host>/bin/cargo`,
    // so reassigning `RUSTUP_HOME` at a prepared tree swaps
    // the gate binary without touching `PATH`.
    "rustup_home",
    "github_env",
    "github_path",
    "lastexitcode",
    // Publish/build identity pinned through step env from the
    // prepare outputs: reassigning any of these inside `run:`
    // retargets the release at an old commit/tag/repo or fakes
    // the build version/channel the smoke checks assert on.
    "release_sha",
    "release_tag",
    "release_channel",
    "release_version",
    "gh_repo",
    "gh_token",
    "vela_build_version",
    "vela_build_channel",
    // Cargo runner/linker slots wrap or replace every
    // test/binary execution and link step
    // (`CARGO_BUILD_RUNNER=/bin/true` makes `cargo test`
    // report success without running a test, exactly like
    // the per-target `_RUNNER`/`_LINKER` pattern names in
    // `is_dangerous_env_name`); `PYTHONHOME` retargets the
    // interpreter's library tree, `npm_config_script_shell`
    // chooses the shell npm runs package scripts through,
    // and bash `PS4` is expanded (with command
    // substitution) for every `set -x` trace line. No
    // shipped env field or step assigns any of these (the
    // env-field allowlist enumerates the shipped keys).
    "cargo_build_runner",
    "cargo_build_linker",
    // `RUSTFMT` selects the rustfmt binary `cargo fmt`
    // runs (`RUSTFMT=/bin/true` makes the fmt gate pass
    // without checking), like `RUSTC`/`RUSTDOC` above.
    "rustfmt",
    "pythonhome",
    "npm_config_script_shell",
    "ps4",
];

/// Whether an env name (already lowercased) is dangerous to
/// assign inside `run:`: the enumerated names plus every
/// `GIT_*` name. `GIT_DIR`/`GIT_WORK_TREE` retarget the repo,
/// `GIT_EXEC_PATH` swaps git's subcommand binaries, and
/// `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_0`/`GIT_CONFIG_VALUE_0`
/// inject config such as `alias.co=checkout` without ever
/// spelling a banned subcommand. No shipped step assigns a
/// `GIT_*` name.
fn is_dangerous_env_name(name: &str) -> bool {
    DANGEROUS_ENV_NAMES.contains(&name)
        || name.starts_with("git_")
        // Per-target cargo config spellings are pattern names:
        // `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS`
        // silences clippy for that target exactly like
        // `RUSTFLAGS`, and the `_LINKER`/`_RUNNER` forms swap
        // the linker or wrap every test/binary execution.
        || (name.starts_with("cargo_target_")
            && ["_rustflags", "_rustdocflags", "_linker", "_runner"]
                .iter()
                .any(|suffix| name.ends_with(suffix)))
}

/// Whether a pwsh provider path argument reaches a dangerous
/// env/variable slot: `env:PATH`, `env:/PATH`, `env:\\PATH`,
/// `Microsoft.PowerShell.Core\\Environment::PATH`,
/// `variable:LASTEXITCODE`, `variable:/ErrorActionPreference`,
/// or a constructed/wildcard name under either provider.
/// Input is already lowercased and dequoted.
fn provider_path_is_dangerous(arg: &str) -> bool {
    // A concatenated path (`'env:'+'PATH'`, `'env:P'+'ATH'`)
    // reaches the same slot as the literal spelling, and the
    // parenthesized spelling (`('env:'+'PATH')`,
    // `('func'+'tion:cargo')`) hides the provider prefix
    // behind the opening paren, so parentheses and `+` are
    // stripped before the prefix match.
    let normalized: String = arg
        .chars()
        .filter(|ch| !matches!(ch, '+' | '(' | ')'))
        .collect();
    let arg = normalized.as_str();
    let (provider, rest) = if let Some(rest) = arg.strip_prefix("env:") {
        ("env", rest)
    } else if let Some(rest) = arg.strip_prefix("variable:") {
        ("variable", rest)
    } else if let Some(rest) = arg.strip_prefix("function:") {
        ("function", rest)
    } else if let Some(rest) = arg.strip_prefix("alias:") {
        ("alias", rest)
    } else if let Some((_, rest)) = arg.split_once("environment::") {
        ("env", rest)
    } else if let Some((_, rest)) = arg.split_once("variable::") {
        ("variable", rest)
    } else if let Some((_, rest)) = arg.split_once("function::") {
        ("function", rest)
    } else if let Some((_, rest)) = arg.split_once("alias::") {
        ("alias", rest)
    } else {
        return false;
    };
    let rest = rest.trim_start_matches(['/', '\\']);
    // A provider prefix with nothing after it in this token
    // (`Set-Item -Path ('env:' + 'PATH')`, split across
    // words) is a constructed path whose slot lives in the
    // next token; no shipped step spells a bare provider.
    if rest.is_empty() {
        return true;
    }
    // Defining any function/alias through the provider
    // (`Set-Item function:cargo ...`) shadows that command
    // for the rest of the step, whatever the name.
    if matches!(provider, "function" | "alias") {
        return true;
    }
    // Wildcards reach the slot without spelling it:
    // `env:P?TH`, `env:[P]ATH`, `variable:LASTEXITCOD?`.
    // A method call on the path string constructs the slot
    // the same way: `('env:PATHX'.Remove(8))` is `env:PATH`
    // with no wildcard/`$` token for the checks above.
    if rest.contains(['$', '*', '?', '[', ']', '(', ')', '.']) {
        return true;
    }
    match provider {
        "env" => {
            is_dangerous_env_name(rest)
                || DANGEROUS_ENV_NAMES.iter().any(|name| {
                    rest.strip_prefix(name).is_some_and(|tail| {
                        !tail.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_')
                    })
                })
        }
        _ => matches!(
            rest,
            "lastexitcode" | "erroractionpreference" | "psnativecommanduseerroractionpreference"
        ),
    }
}

/// Whether one pwsh logical line runs a native command whose
/// failure only surfaces through `$LASTEXITCODE`. Cmdlets do not
/// reset it, so trailing cmdlet lines are safe; a trailing native
/// command (e.g. `git --version` after clippy) resets it to 0 and
/// turns a failed gate green. `cmd.exe` is exempt: the one shipped
/// use forces `exit 0` inside cmd and asserts on the doctor output
/// it produced instead. Quoted spellings (`& 'git' --version`),
/// subexpressions (`echo $(git --version)`), glued assignment
/// right-hand sides (`$x=git --version`), script/batch files
/// (`.\true.bat`) and a native command nested in a block or
/// argument parentheses (`if ($true) { clip }`,
/// `Write-Host (clip)`, `1 | ForEach-Object { clip }`) run a
/// native command just the same; a quoted string that merely
/// mentions one (`$runtime = "...\x.exe"`) and a scriptblock
/// literal that is only assigned (`$sb = { clip }`) do not.
fn logical_line_runs_native(line: &str) -> bool {
    fn token_is_native(token: &str) -> bool {
        let token = dequote_token(token.trim_start_matches(['(', '{', ';', '&']));
        if token.contains(['$', '*', '=', ':', ',', '{', '}']) {
            return false;
        }
        let base = token.rsplit(['/', '\\']).next().unwrap_or(&token);
        let base = base.trim_end_matches([')', '}', ';', ',']);
        matches!(
            base,
            "cargo"
                | "pnpm"
                | "npm"
                | "npx"
                | "node"
                | "python"
                | "python3"
                | "perl"
                | "ruby"
                | "php"
                | "git"
                | "gh"
                | "rustc"
                | "docker"
                | "wsl"
                | "pwsh"
                | "powershell"
                | "bash"
                | "sh"
                | "jq"
                | "curl"
                | "wget"
                | "tar"
                | "dotnet"
                | "go"
                | "make"
                | "cmake"
                // Common Windows native commands: any of these
                // trailing a gate command resets
                // `$LASTEXITCODE` to its own (usually 0)
                // status before the guard reads it
                // (`cargo clippy ...; hostname`). The list is
                // deliberately conservative — a few names
                // (`where`, `sort`) are also pwsh aliases
                // that would not reset it, but no shipped
                // step trails a native command with them,
                // and rejecting the spelling is the safe
                // side. This list is no longer the whole
                //decision: the caller reverses the check (see
                // `bare_token_runs_native` below), so an
                // unlisted native (`clip`, `cargo-clippy`,
                // `git-lfs`) trailing a gate command counts
                // as native too; the list stays for the
                // names whose shape alone would not decide
                // it (aliases that are also cmdlets, script
                // extensions, `.exe` spellings).
                | "hostname"
                | "whoami"
                | "findstr"
                | "ipconfig"
                | "systeminfo"
                | "tasklist"
                | "taskkill"
                | "where"
                | "reg"
                | "sc"
                | "net"
                | "netstat"
                | "ping"
                | "robocopy"
                | "xcopy"
                | "find"
                | "sort"
                | "more"
                | "tree"
                | "attrib"
                | "icacls"
                | "cacls"
                | "takeown"
                | "runas"
                | "schtasks"
                | "dism"
                | "sfc"
                | "chkdsk"
                | "fsutil"
                | "certutil"
                | "bitsadmin"
                | "7z"
                | "7za"
                | "expand"
                | "makecab"
                | "driverquery"
                | "getmac"
                | "quser"
                | "wmic"
                | "shutdown"
                | "logoff"
                | "explorer"
                | "notepad"
                | "flock"
                | "awk"
                | "gawk"
                | "mawk"
                | "nawk"
                | "sed"
                // More native commands that reset
                // `$LASTEXITCODE` when trailing a gate
                // (`cargo clippy ...; rustup --version`
                // before the guard still fakes green).
                | "rustup"
                | "corepack"
                | "powercfg"
                | "route"
                | "subst"
                | "tzutil"
                | "ninja"
                // Toolchain-bundled and launcher natives:
                // `cargo clippy ...; rustfmt --version`
                // resets `$LASTEXITCODE` exactly like
                // `rustup --version` (the `.exe`/path
                // spellings were already caught).
                | "rustfmt"
                | "rustdoc"
                | "py"
                | "netsh"
                | "yarn"
                // More trailing natives found next round:
                // `cargo clippy ...; arp -a` (or `timeout`,
                // `ssh`, `openssl`, `az`, `nslookup`,
                // `cargo-fmt`) resets `$LASTEXITCODE` before
                // the guard exactly like `hostname` does.
                | "arp"
                | "timeout"
                | "cargo-fmt"
                | "ssh"
                | "openssl"
                | "az"
                | "nslookup"
                | "ftp"
                | "telnet"
                | "nbtstat"
                | "w32tm"
                | "vssadmin"
                | "bcdedit"
                | "pnputil"
                | "msiexec"
                | "forfiles"
                | "esentutl"
                | "defrag"
                | "compact"
                | "cipher"
                | "auditpol"
                | "secedit"
                | "gpresult"
                | "gpupdate"
                | "klist"
                | "wevtutil"
                | "eventcreate"
                | "at"
                | "net1"
                | "qwinsta"
                | "query"
                | "msg"
                | "tskill"
                | "dllhost"
                | "rundll32"
                | "regsvr32"
                | "wscript"
                | "cscript"
                | "mshta"
                | "setpriv"
                | "prlimit"
        ) || base.ends_with(".ps1")
            || base.ends_with(".bat")
            || base.ends_with(".cmd")
            || base.ends_with(".com")
            || base.ends_with(".sh")
            || base.ends_with(".py")
            || base.ends_with(".js")
            || base.ends_with(".cjs")
            || (base.ends_with(".exe") && base != "cmd.exe")
    }
    // A pwsh cmdlet name is an approved verb plus a noun
    // (`Get-Content`, `Tee-Object`, `ConvertFrom-Json`,
    // `Invoke-WebRequest`, `Get-AuthenticodeSignature`):
    // cmdlets do not reset `$LASTEXITCODE`. Native
    // hyphenated tools (`cargo-clippy`, `git-lfs`) do not
    // start with a cmdlet verb.
    fn is_cmdlet_name(token: &str) -> bool {
        let Some((verb, noun)) = token.split_once('-') else {
            return false;
        };
        !noun.is_empty()
            && noun.chars().all(|ch| ch.is_ascii_alphabetic())
            && matches!(
                verb,
                "add"
                    | "approve"
                    | "assert"
                    | "backup"
                    | "block"
                    | "build"
                    | "checkpoint"
                    | "clear"
                    | "close"
                    | "compare"
                    | "complete"
                    | "compress"
                    | "confirm"
                    | "connect"
                    | "convert"
                    | "convertfrom"
                    | "convertto"
                    | "copy"
                    | "debug"
                    | "deny"
                    | "deploy"
                    | "disable"
                    | "disconnect"
                    | "dismount"
                    | "edit"
                    | "enable"
                    | "enter"
                    | "exit"
                    | "expand"
                    | "export"
                    | "find"
                    | "foreach"
                    | "format"
                    | "get"
                    | "grant"
                    | "group"
                    | "hide"
                    | "import"
                    | "initialize"
                    | "install"
                    | "invoke"
                    | "join"
                    | "limit"
                    | "lock"
                    | "measure"
                    | "merge"
                    | "mount"
                    | "move"
                    | "new"
                    | "open"
                    | "optimize"
                    | "out"
                    | "pop"
                    | "protect"
                    | "publish"
                    | "push"
                    | "read"
                    | "receive"
                    | "redo"
                    | "register"
                    | "remove"
                    | "rename"
                    | "repair"
                    | "request"
                    | "reset"
                    | "resize"
                    | "resolve"
                    | "restart"
                    | "restore"
                    | "resume"
                    | "revoke"
                    | "save"
                    | "search"
                    | "select"
                    | "send"
                    | "set"
                    | "show"
                    | "skip"
                    | "sort"
                    | "split"
                    | "start"
                    | "step"
                    | "stop"
                    | "submit"
                    | "suspend"
                    | "switch"
                    | "sync"
                    | "tee"
                    | "test"
                    | "trace"
                    | "unblock"
                    | "undo"
                    | "uninstall"
                    | "unlock"
                    | "unprotect"
                    | "unpublish"
                    | "unregister"
                    | "update"
                    | "use"
                    | "wait"
                    | "watch"
                    | "where"
                    | "write"
            )
    }
    // Reverseddecision, enumerated against every shipped pwsh
    // segment shape: assignments (`$log = Join-Path ...`,
    // `$exe = (Resolve-Path ...).Path`, `$p1 =
    // Start-Process ...`, `$env:VELA_HOME = ...`), quoted
    // array elements and closers (`'Windows 11: OK (',`,
    // `)`), keyword/condition segments (`if (...) { throw
    // ... }`, `foreach (...) {`), the ParseFile static
    // call (`[void][...Parser]::ParseFile(...)`), member
    // values (`$p1.ExitCode`, `$text.Contains(...)`) and
    // verb-noun cmdlets (`Get-Content`, `Tee-Object`,
    // `ConvertFrom-Json`, `Invoke-WebRequest`,
    // `Select-String`) do not reset `$LASTEXITCODE`.
    // Anything else in command position is a native
    // command, listed or not: `cargo clippy ...; echo x |
    // clip`, `cargo-clippy --version` and `git-lfs
    // version` trailing a gate command reset it exactly
    // like `hostname` does, and an enumerated native list
    // can always be outrun by the next tool name.
    fn bare_token_runs_native(token: &str) -> bool {
        // A quoted token is a string value, not a command:
        // `$ErrorActionPreference = 'Stop'` must not read
        // as the native command `Stop` once dequoted.
        let raw = token.trim_start_matches(['(', '{', ';', '&', '!']);
        if raw.starts_with(['\'', '"']) {
            return false;
        }
        let token = dequote_token(raw);
        // A subexpression word carries its closer:
        // `echo $(clip)` and `@(clip)` reach here as
        // `clip)`.
        let token = token.trim_end_matches([')', '}', ';', ',']).to_owned();
        if token.is_empty()
            || token.starts_with(['$', '[', '\'', '"', ')', ']', '}', ',', '@', '-', '%', '?'])
            || token.chars().next().is_some_and(|ch| ch.is_ascii_digit())
        {
            return false;
        }
        // A drive-letter path (`C:\tools\clip.exe`) is a
        // path command; other `:`/`=`/`$` shapes are values,
        // provider paths or assignments, not bare commands.
        let drive_path = token.len() > 2 && token.as_bytes()[1] == b':';
        if !drive_path
            && token.contains([
                '$', '*', '=', ':', ',', '{', '}', '[', ']', '(', ')', '<', '>',
            ])
        {
            return false;
        }
        let base = token.rsplit(['/', '\\']).next().unwrap_or(&token);
        let base = base.trim_end_matches([')', '}', ';', ',']);
        if base.is_empty()
            || matches!(
                base,
                "cmd"
                    | "echo"
                    | "printf"
                    | "if"
                    | "else"
                    | "elseif"
                    | "foreach"
                    | "for"
                    | "while"
                    | "until"
                    | "switch"
                    | "try"
                    | "catch"
                    | "finally"
                    | "do"
                    | "function"
                    | "filter"
                    | "workflow"
                    | "return"
                    | "exit"
                    | "throw"
                    | "break"
                    | "continue"
                    | "param"
                    | "begin"
                    | "process"
                    | "end"
                    | "class"
                    | "enum"
                    | "using"
                    | "in"
            )
            || is_cmdlet_name(base)
        {
            return false;
        }
        base.chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || matches!(ch, '.' | '_' | '/' | '\\'))
    }
    // A native command inside a subexpression runs even when
    // the outer command is a cmdlet: `echo $(git --version)`,
    // `Write-Host $(& 'git' --version)`, `echo $(clip)`. A
    // variable/member subexpression (`$($errors[0].Message)`,
    // `$($setup.ExitCode)`) and a cmdlet subexpression
    // (`$(Get-Date)`) do not reset `$LASTEXITCODE`.
    fn subexpression_runs_native(lower: &str) -> bool {
        let mut rest = lower;
        while let Some(position) = rest.find("$(") {
            let after = rest[position + 2..].trim_start_matches([' ', '\t', '&', '(']);
            let word = after.split_whitespace().next().unwrap_or("");
            if token_is_native(word) || bare_token_runs_native(word) {
                return true;
            }
            rest = &rest[position + 2..];
        }
        false
    }
    // A native command nested at any command position
    // inside the segment runs even when the segment head
    // is a keyword or cmdlet: `if ($true) { clip }`,
    // `Write-Host (clip)`, `Write-Host @(clip)`,
    // `1 | ForEach-Object { clip }`. Judging only the
    // segment head (and `$(...)` subexpressions) let all
    // of those reset `$LASTEXITCODE` before the guard.
    // Command positions inside a quoted string are
    // mentions, not commands (`Write-Host "{ clip }"`),
    // and a scriptblock literal that is only assigned
    // (`$sb = { clip }`) does not run until invoked, so
    // both are skipped; the shipped keyword/cmdlet
    // shapes (`foreach (...) {`, the ParseFile throw,
    // `Start-Process`/`Join-Path` assignments) judge
    // their inner positions as cmdlets/keywords/values.
    fn inner_command_runs_native(lower: &str) -> bool {
        for start in command_starts(lower, true) {
            // Every start is a suffix of the segment.
            let offset = lower.len() - start.len();
            let mut in_single = false;
            let mut in_double = false;
            let mut chars = lower[..offset].chars();
            while let Some(ch) = chars.next() {
                match ch {
                    '\'' if !in_double => in_single = !in_single,
                    '"' if !in_single => in_double = !in_double,
                    '\\' | '`' if in_double => {
                        chars.next();
                    }
                    _ => {}
                }
            }
            if in_single || in_double {
                continue;
            }
            // A quoted start is a string value, not a
            // command (`$ErrorActionPreference = 'Stop'`,
            // `$runtime = "...\msedgewebview2.exe"`):
            // `effective_tokens` dequotes it to the bare
            // word, which must not read as a native name.
            // A quoted command needs the call operator
            // (`& 'git'`), whose start begins with `&`.
            if start.trim_start().starts_with(['\'', '"']) {
                continue;
            }
            let before = lower[..offset].trim_end();
            if before.strip_suffix('{').is_some_and(|before_brace| {
                // Scriptblock literal assignment
                // (`$sb = { clip }`) or hashtable literal
                // (`@{ name = 'x' }`): the brace does not
                // open a command block.
                before_brace.trim_end().ends_with(['=', '@'])
            }) {
                continue;
            }
            let effective = effective_tokens(&start);
            if let Some(first) = effective.first() {
                if token_is_native(first) || bare_token_runs_native(first) {
                    return true;
                }
            }
        }
        false
    }
    let lower = line.to_ascii_lowercase();
    let effective = effective_tokens(&lower);
    let first = effective.first().map(String::as_str).unwrap_or("");
    // `cmd.exe` stays exempt from the inner scan too: the
    // shipped doctor smoke's quoted cmd line mentions
    // `exit 0` and the doctor binary, neither of which
    // resets `$LASTEXITCODE` in pwsh.
    if first == "cmd" {
        return subexpression_runs_native(&lower);
    }
    if matches!(
        first,
        "echo"
            | "printf"
            | "write-host"
            | "write-output"
            | "if"
            | "foreach"
            | "for"
            | "while"
            | "until"
            | "switch"
            | "try"
            | "catch"
            | "finally"
            | "else"
            | "elif"
            | "then"
            | "do"
            | "function"
            | "filter"
            | "workflow"
            | "return"
            | "exit"
            | "throw"
            | "break"
            | "continue"
            | "}"
            | "{"
    ) {
        return inner_command_runs_native(&lower) || subexpression_runs_native(&lower);
    }
    if token_is_native(first) {
        return true;
    }
    // Quoted string / array element / closer segments are
    // values, not commands: the shipped
    // `$expectedLines = @('Windows 11: OK (', ...)` lines.
    // A quoted command needs the call operator (`& 'clip'`),
    // which `effective_tokens` already reduced to the bare
    // name above.
    let trimmed = lower.trim_start();
    if trimmed.starts_with(['\'', '"', ')', ']', '}', ',']) {
        return subexpression_runs_native(&lower);
    }
    // Array/parenthesized subexpressions run their inner
    // command: `@(clip)`, `(git --version)`. The shipped
    // parenthesized values (`(Get-Content ...).Trim()`,
    // `(Resolve-Path ...).Path`) start with a cmdlet.
    if trimmed.starts_with("@(") || trimmed.starts_with('(') {
        let inner = trimmed
            .trim_start_matches(['@', '(', '!', ' ', '\t'])
            .split_whitespace()
            .next()
            .unwrap_or("");
        return token_is_native(inner)
            || bare_token_runs_native(inner)
            || inner_command_runs_native(&lower)
            || subexpression_runs_native(&lower);
    }
    // Assignment right-hand side: `$x = git --version`,
    // `$x=git --version`, `$x = & 'git' --version`,
    // `$x = clip`. Cmdlet right-hand sides (`Join-Path`,
    // `Get-Content`, `Start-Process`,
    // `(Resolve-Path ...).Path`) do not reset
    // `$LASTEXITCODE`, and neither do quoted/`$null`/array
    // values (`$runtime = "...\msedgewebview2.exe"`,
    // `$tokens = $null`, `$expectedLines = @(`).
    let words = split_shell_words(&lower);
    if let Some(first_word) = words.first() {
        let rhs = if first_word.starts_with('$') {
            match first_word.split_once('=') {
                Some((_, rhs)) if !rhs.is_empty() => Some(rhs),
                _ if words.get(1).is_some_and(|word| {
                    matches!(*word, "=" | "+=" | "-=" | "*=" | "/=" | "%=")
                }) =>
                {
                    words.get(2).copied()
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(rhs) = rhs {
            // A scriptblock literal right-hand side
            // (`$sb={clip}`, `$sb = { clip }`) is only
            // assigned, not run.
            if rhs.trim_start().starts_with('{') {
                return subexpression_runs_native(&lower);
            }
            return token_is_native(rhs)
                || bare_token_runs_native(rhs)
                || inner_command_runs_native(&lower)
                || subexpression_runs_native(&lower);
        }
    }
    // Variable/member/index values and the ParseFile static
    // call do not reset `$LASTEXITCODE` by themselves.
    if first.starts_with('$') || first.starts_with('[') {
        return inner_command_runs_native(&lower) || subexpression_runs_native(&lower);
    }
    // The reversal: any other bare command-position word
    // is a native command, listed or not.
    if bare_token_runs_native(first) {
        return true;
    }
    // The raw first word counts too: `timeout` is a bash
    // wrapper `effective_tokens` strips (with its duration,
    // leaving nothing), but in pwsh `timeout /t 0` is the
    // native timeout.exe and resets `$LASTEXITCODE`.
    if let Some(raw_first) = split_shell_words(&lower).first() {
        let raw_first = dequote_token(raw_first.trim_start_matches(['&', '(', '{', '!']));
        let raw_base = raw_first.rsplit(['/', '\\']).next().unwrap_or(&raw_first);
        if token_is_native(raw_base) {
            return true;
        }
    }
    inner_command_runs_native(&lower) || subexpression_runs_native(&lower)
}

/// Net `{` minus `}` outside quotes in one segment.
fn brace_net(segment: &str) -> i32 {
    let bytes = segment.as_bytes();
    let mut net = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'\\' | b'`' if in_double => i += 1,
            b'{' if !in_single && !in_double => net += 1,
            b'}' if !in_single && !in_double => net -= 1,
            _ => {}
        }
        i += 1;
    }
    net
}

/// Raw first token of a segment, before `then`/`else` stripping:
/// conditional tracking must see the opener/closer itself.
fn raw_first_token(lower: &str) -> &str {
    lower
        .trim_start_matches(['{', '(', '!', ' ', '\t'])
        .split_whitespace()
        .next()
        .unwrap_or("")
}

fn is_conditional_opener(raw_first: &str) -> bool {
    matches!(
        raw_first,
        "if" | "for" | "foreach" | "while" | "until" | "case" | "switch" | "try" | "select"
    ) || raw_first.starts_with("if(")
}

/// Whether a conditional opener segment leaves its block open:
/// bash `if [ x ]` / `for i in x` close with `fi`/`done`, pwsh
/// `if ($x) {` closes with `}`; a one-segment pwsh block
/// (`if ($x) { exit 1 }`) is already closed. `is_or_block_start`
/// discounts the outer `|| {` brace.
fn conditional_still_open(segment: &str, is_or_block_start: bool) -> bool {
    let opens = segment.matches('{').count() as i32 - i32::from(is_or_block_start);
    let closes = segment.matches('}').count() as i32;
    opens <= 0 || opens > closes
}

/// Join shell line continuations before scanning: bash
/// `ex\<newline>it 0` and pwsh backtick continuation spell the
/// same command as the joined line, so per-line scanning would
/// miss every banned word split across the join (issue #293).
/// The marker is removed and the next line appended directly,
/// matching shell semantics (`gh api ... \\` keeps its trailing
/// space, so legitimate multi-line commands join unchanged).
fn joined_script_lines(run: &str, pwsh: bool) -> Vec<String> {
    let marker = if pwsh { '`' } else { '\\' };
    let mut lines: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    for raw in run.lines() {
        let mut line = match pending.take() {
            Some(mut joined) => {
                // Shell removes only the marker+newline:
                // `ex\<newline> it` is `ex it`, not `exit`, so
                // leading whitespace on the next line is a real
                // separator when the join is mid-token. When
                // the pending line already ends in whitespace
                // the indentation is just continuation layout.
                if joined.ends_with(|ch: char| ch.is_whitespace()) {
                    joined.push_str(raw.trim_start());
                } else {
                    joined.push_str(raw);
                }
                joined
            }
            None => raw.to_owned(),
        };
        let trimmed = line.trim_end();
        let trailing = trimmed.chars().rev().take_while(|ch| *ch == marker).count();
        if trailing % 2 == 1 {
            line = trimmed[..trimmed.len() - marker.len_utf8()].to_owned();
            pending = Some(line);
        } else {
            lines.push(line);
        }
    }
    if let Some(line) = pending {
        lines.push(line);
    }
    lines
}

/// A redirection word: `>/tmp/x`, `2>/dev/null`, `>>file`,
/// `2>&1`, or a bare operator (`>`, `2>`) whose target is the
/// next word. Redirections before a command do not change
/// which command runs, so the word after a leading redirection
/// chain is still a command position (issue #293).
fn is_redirection_word(word: &str) -> bool {
    let rest = word.trim_start_matches(|ch: char| ch.is_ascii_digit());
    if rest.starts_with(['>', '<']) || rest.starts_with("&>") {
        return true;
    }
    // Fd-allocation redirection: `{fd}>/tmp/x exit 0`,
    // `{fd}>&1 git checkout`, `{fd}<file exit 0`.
    fd_allocation_rest(word).is_some_and(|rest| rest.starts_with(['>', '<']))
}

/// The operator tail of an fd-allocation word (`{fd}>...`),
/// if the word has that shape.
fn fd_allocation_rest(word: &str) -> Option<&str> {
    let inner = word.strip_prefix('{')?;
    let close = inner.find('}')?;
    let name = &inner[..close];
    if name.is_empty()
        || !name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    Some(&inner[close + 1..])
}

/// Bare redirection operator with no glued target: the next
/// word is the target, not a command.
fn is_bare_redirection(word: &str) -> bool {
    let rest = match fd_allocation_rest(word) {
        Some(rest) => rest,
        None => word.trim_start_matches(|ch: char| ch.is_ascii_digit()),
    };
    matches!(
        rest,
        ">" | ">>" | "<" | "<<" | "<<<" | "<>" | ">&" | "<&" | "&>" | "&>>"
    )
}

/// Every command position inside one segment, as the substring
/// starting at that command: the segment start, after a brace
/// block opener (`if ($true) { exit 0 }`, `f() { exit 0; }`,
/// glued `try{exit 0}` / `else{exit 0}` / `$sb={exit 0}`),
/// after a case branch pattern (`case x in x) exit 0`, glued
/// `x)exit 0`, patterns carrying `$`/`=`/`/`), after block
/// keywords, after a leading redirection chain
/// (`>/tmp/x exit 0`, `2>/dev/null git checkout`), inside a
/// subshell (`(git checkout)`), a command/process substitution
/// (`x=$(eval ...)`, `<(git checkout)`) and, in bash, a
/// backtick substitution (`` echo `git checkout` ``).
/// First-token guards that only look at the segment start are
/// blind to all of these (issue #293), so they scan each start
/// returned here. Conservative by design: a word after a `)`
/// or `{` is treated as a command even when it might be an
/// argument (`echo $(date) exit`), which no shipped workflow
/// spells.
fn command_starts(lower: &str, pwsh: bool) -> Vec<String> {
    let words = split_shell_words(lower);
    let mut starts: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    // Leading redirection/assignment chain at the segment
    // start: `>/tmp/x exit 0`, `2> /dev/null git checkout`,
    // `FOO=1 >/tmp/x exit 0`. The first word that is neither
    // a redirection (nor its target) nor an assignment is
    // the command.
    let mut prefix_chain = true;
    let mut expect_redirection_target = false;
    for (index, word) in words.iter().enumerate() {
        let offset = lower[cursor..]
            .find(word)
            .map_or(cursor, |position| cursor + position);
        cursor = offset + word.len();
        let plain = dequote_token(word.trim_start_matches(['{', '(', '!', '&']));
        let previous = index.checked_sub(1).map(|i| words[i]);
        let previous_plain = previous
            .map(|prev| dequote_token(prev.trim_start_matches(['{', '(', '!', '&'])))
            .unwrap_or_default();
        let mut is_start = index == 0
            || matches!(
                previous_plain.as_str(),
                "then"
                    | "else"
                    | "do"
                    | "elif"
                    | "if"
                    | "while"
                    | "until"
                    | "!"
                    | "{"
                    | "("
                    | "command"
                    | "builtin"
                    | "time"
                    | "coproc"
                    | "&"
                    | "return"
                    | "-exec"
                    | "-execdir"
            )
            || previous.is_some_and(|prev| prev.ends_with(')') || prev.ends_with('{'))
            // pwsh assignment RHS runs a command
            // (`$x = Start-Process ...`); a bash `test a = b`
            // comparison does not.
            || (pwsh
                && words.first().is_some_and(|first| first.starts_with('$'))
                && matches!(
                    previous_plain.as_str(),
                    "=" | "+=" | "-=" | "*=" | "/=" | "%="
                ));
        if prefix_chain {
            if expect_redirection_target {
                expect_redirection_target = false;
                is_start = false;
            } else if is_redirection_word(word) {
                expect_redirection_target = is_bare_redirection(word);
                is_start = false;
            } else if is_assignment_prefix(&plain) {
                // Still in the prefix chain; effective_tokens
                // strips assignments from the segment start.
                // An array assignment (`args+=(--base "$base")`)
                // is the whole command: following words are
                // elements, not a command after a prefix.
                if plain.contains("=(") {
                    prefix_chain = false;
                }
            } else {
                is_start = true;
                prefix_chain = false;
            }
        }
        if is_start
            && !word.starts_with('(')
            && !matches!(plain.as_str(), "" | "{" | "}" | "(" | ")" | "!" | "&")
        {
            starts.push(lower[offset..].to_owned());
        }
        // Glued subshell / parenthesized command:
        // `(git checkout HEAD~1)`, `('exit') 0`. A parenthesized
        // expression after a conditional opener is a value,
        // not a command (`if ($LASTEXITCODE) { ... }`,
        // `foreach ($i in @()) { ... }`), so a glued paren
        // only starts a command at the segment start or when
        // what follows looks like a command name rather than
        // a variable/operator expression. `((...))` is
        // arithmetic, never a command.
        if word.starts_with('(') && !word.starts_with("((") {
            let rest = word.trim_start_matches(['(', '!']);
            let command_like = rest
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic() || matches!(ch, '_' | '.' | '/' | '\\'));
            if !rest.is_empty() && !rest.starts_with(')') && (index == 0 || command_like) {
                let start = offset + (word.len() - rest.len());
                starts.push(lower[start..].to_owned());
            }
        }
        // Glued brace block anywhere in the word: `{exit 0`,
        // `try{exit 0}`, `else{exit 0}`, `$sb={exit 0}`,
        // `}catch{exit 0}`. `${...}` parameter expansion and
        // `${{ ... }}` expressions are values, not blocks.
        if !word.starts_with(['\'', '"']) {
            for (position, ch) in word.char_indices() {
                if ch != '{' {
                    continue;
                }
                let before = word[..position].chars().next_back();
                if matches!(before, Some('$' | '{')) {
                    continue;
                }
                let rest = &word[position + 1..];
                if !rest.is_empty() && !rest.starts_with('}') {
                    starts.push(lower[offset + position + 1..].to_owned());
                }
            }
        }
        // Glued case branch: `x)exit 0`, `(x)exit 0`,
        // `$x)exit 0`, `a=b)exit 0`, `/tmp/x)exit 0`. Every
        // `)` is a candidate, not just the first: an escaped
        // pattern (`\))exit 0`) and an extglob pattern
        // (`@(x|y))exit 0`) put a `)` inside the pattern
        // itself, and the command follows the last one. The
        // pattern side may carry expansions, assignments and
        // paths; a rest starting with `.` is member access
        // (`Path("...").read_bytes()`, `'tools/x.ps1').Path`)
        // unless it is a `./` path, and a rest of only closers
        // is a parenthesized expression ending, not a command.
        for (position, ch) in word.char_indices() {
            if ch != ')' {
                continue;
            }
            let (pattern, rest) = word.split_at(position);
            let rest = &rest[1..];
            let command_like = rest.chars().next().is_some_and(|ch| {
                ch.is_ascii_alphanumeric()
                    || matches!(ch, '_' | '\'' | '"' | '\\' | '/' | '$' | '>' | '<')
            }) || rest.starts_with("./")
                || rest.starts_with(".\\");
            if command_like
                && !rest.chars().all(|ch| matches!(ch, ')' | '}' | ';'))
                && !pattern.contains("$(")
                && pattern.chars().all(|ch| {
                    ch.is_ascii_alphanumeric() || "_*?.[]-'\"()$=\\/{}:+,|^~%@!&#<>".contains(ch)
                })
            {
                starts.push(lower[offset + position + 1..].to_owned());
            }
        }
        // pwsh array subexpression: `@(git checkout HEAD~1)`
        // and `$x=@(git checkout HEAD~1)` execute the inner
        // command. A quoted/variable element (`@('exit')`,
        // `@($x)`) is a value, not a command.
        if pwsh {
            let mut search_from = 0;
            while let Some(found) = word[search_from..].find("@(") {
                let position = search_from + found;
                let rest = &word[position + 2..];
                if rest.chars().next().is_some_and(|ch| {
                    ch.is_ascii_alphabetic() || matches!(ch, '_' | '.' | '/' | '\\' | '(')
                }) {
                    starts.push(lower[offset + position + 2..].to_owned());
                }
                search_from = position + 2;
            }
            // Parenthesized command glued to a prefix:
            // `Write-Host ([string](hostname))`,
            // `-Object:(hostname)`, `@('x',(hostname))`,
            // `@{a=(hostname)}`,
            // `('x'.Replace('x',(hostname)))` and a bare
            // `[string](hostname)` all run the inner
            // command, but the glued-paren rule above
            // only fires when the word itself starts with
            // `(`. Every quote-free `(` whose preceding
            // character is not part of a name/method call
            // (`ParseFile($path)`, `.Replace('x',...)`
            // arguments are values; the `$(`/`@(` forms
            // are handled by their own rules) and whose
            // following word looks like a command name
            // starts a command. Cmdlet/keyword inners
            // (`(Resolve-Path ...).Path` inside
            // `ParseFile((Resolve-Path ...).Path, ...)`)
            // judge as cmdlets at the call sites.
            // A quoted word is a string mention, except a
            // method call on a string literal
            // (`'x'.Replace('x',(hostname))`), whose
            // argument parentheses still run commands.
            if !word.starts_with(['\'', '"']) || word.contains("'.") || word.contains("\".") {
                for (position, ch) in word.char_indices() {
                    if ch != '(' {
                        continue;
                    }
                    let before = word[..position].chars().next_back();
                    if before.is_some_and(|ch| {
                        ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$' | '@' | '.')
                    }) {
                        continue;
                    }
                    let rest = &word[position + 1..];
                    if rest.chars().next().is_some_and(|ch| {
                        ch.is_ascii_alphabetic() || matches!(ch, '_' | '.' | '/' | '\\' | '&')
                    }) {
                        starts.push(lower[offset + position + 1..].to_owned());
                    }
                }
            }
            // Glued pwsh assignment right-hand side:
            // `$null=[Process]::Start(...)`,
            // `$null=([Environment]::CurrentDirectory=...)`,
            // `$x=git checkout`, `$x=$sb.InvokeReturnAsIs()`.
            // The spaced spelling is handled by the `=`
            // previous-word rule above; the glued spelling
            // hides the same command inside one word.
            if word.starts_with('$') {
                if let Some(equal) = word.find('=') {
                    let lhs = word[..equal].strip_suffix('+').unwrap_or(&word[..equal]);
                    let lhs_ok = lhs.strip_prefix('$').is_some_and(|name| {
                        !name.is_empty()
                            && name.chars().all(|ch| {
                                ch.is_ascii_alphanumeric() || matches!(ch, '_' | ':' | '{' | '}')
                            })
                    });
                    let rhs = &word[equal + 1..];
                    if lhs_ok
                        && (rhs.chars().next().is_some_and(|ch| {
                            ch.is_ascii_alphabetic()
                                || matches!(ch, '_' | '[' | '(' | '.' | '/' | '\\' | '&')
                        }) || rhs.contains(".invoke")
                            || rhs.contains("::"))
                    {
                        starts.push(lower[offset + equal + 1..].to_owned());
                    }
                }
            }
        }
        // Glued command substitution: `x=$(eval ...)` runs the
        // inner command even though the segment starts with an
        // assignment. Process substitution `<(git checkout)`
        // and `>(...)` likewise.
        if let Some(position) = word.rfind("$(") {
            let rest = &word[position + 2..];
            if !rest.is_empty() {
                starts.push(lower[offset + position + 2..].to_owned());
            }
        }
        for marker in ["<(", ">("] {
            if let Some(position) = word.find(marker) {
                let rest = &word[position + 2..];
                if !rest.is_empty() {
                    starts.push(lower[offset + position + 2..].to_owned());
                }
            }
        }
        // Bash backtick substitution: `` echo `git checkout` ``
        // and `` x=`git checkout` `` run the inner command. In
        // pwsh the backtick is an escape character, not a
        // substitution, so it starts nothing there.
        if !pwsh {
            if let Some(position) = word.find('`') {
                let rest = &word[position + 1..];
                if !rest.is_empty() {
                    starts.push(lower[offset + position + 1..].to_owned());
                }
            }
        }
    }
    starts.sort();
    starts.dedup();
    starts
}

/// Whether one `find` argument is an executing/writing
/// primary or a constructed primary spelling: the literal
/// `-exec`/`-execdir`/`-ok`/`-okdir`/`-delete`/`-fprint*`/
/// `-fprintf`/`-fls`, and any `-` token whose primary name
/// is built at runtime (`e=exec; find . -$e echo hi \;`,
/// `-e$x`, `-e*`), which reaches the same primary without
/// spelling it. Literal primaries (`-name`, `-maxdepth`,
/// `-type`, `-print`, `-o`) stay allowed; no shipped step
/// runs `find` at all. Input is already lowercased and
/// dequoted.
fn find_argument_is_banned(token: &str) -> bool {
    if matches!(
        token,
        "-exec"
            | "-execdir"
            | "-ok"
            | "-okdir"
            | "-delete"
            | "-fprint"
            | "-fprint0"
            | "-fprintf"
            | "-fls"
    ) {
        return true;
    }
    token.starts_with('-')
        && token.len() > 1
        && (!token[1..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic())
            || token.contains(['$', '`', '*', '?', '[', '\'', '"']))
}

/// Whether a `sed` script stays inside the read-only
/// command set the shipped workflows use (`sed -n '1p'` in
/// the release publish step). The `e` command
/// (`sed -n '1e git checkout HEAD~1' /dev/null`), the
/// substitution `e`/`w` flags, file read/write commands
/// (`r`/`R`/`w`/`W`), grouping/branching and text-insertion
/// commands are all rejected; only address + one of
/// `p d q n N h H g G x =` or a flag-safe `s`/`y`
/// substitution per `;`-separated command is allowed.
/// Input is already lowercased and dequoted.
fn sed_script_is_safe(script: &str) -> bool {
    for part in script.split([';', '\n']) {
        let part = part.trim().trim_end_matches([')', '}', '"']);
        if part.is_empty() {
            continue;
        }
        let bytes = part.as_bytes();
        let mut index = 0;
        // Optional address (number, `$`, `/regex/`, or a
        // comma range of two), then an optional `!`.
        for range_part in 0..2 {
            while index < bytes.len() && bytes[index] == b' ' {
                index += 1;
            }
            if index < bytes.len() && bytes[index].is_ascii_digit() {
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
            } else if index < bytes.len() && bytes[index] == b'$' {
                index += 1;
            } else if index < bytes.len() && bytes[index] == b'/' {
                index += 1;
                let mut closed = false;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'/' {
                        closed = true;
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                if !closed {
                    return false;
                }
            }
            while index < bytes.len() && bytes[index] == b' ' {
                index += 1;
            }
            if range_part == 0 && index < bytes.len() && bytes[index] == b',' {
                index += 1;
                continue;
            }
            break;
        }
        if index < bytes.len() && bytes[index] == b'!' {
            index += 1;
            while index < bytes.len() && bytes[index] == b' ' {
                index += 1;
            }
        }
        if index >= bytes.len() {
            return false;
        }
        let command = bytes[index] as char;
        index += 1;
        match command {
            'p' | 'd' | 'q' | 'n' | 'h' | 'g' | 'x' | '=' => {
                if !part[index..].trim().is_empty() {
                    return false;
                }
            }
            's' | 'y' => {
                if index >= bytes.len() {
                    return false;
                }
                let delimiter = bytes[index];
                if delimiter.is_ascii_alphanumeric() || delimiter == b' ' {
                    return false;
                }
                index += 1;
                // Two more unescaped delimiters close the
                // pattern and the replacement.
                for _ in 0..2 {
                    let mut closed = false;
                    while index < bytes.len() {
                        if bytes[index] == b'\\' {
                            index += 2;
                            continue;
                        }
                        if bytes[index] == delimiter {
                            closed = true;
                            index += 1;
                            break;
                        }
                        index += 1;
                    }
                    if !closed {
                        return false;
                    }
                }
                // Flags: `e` executes the replacement as a
                // shell command, `w` writes it to a file.
                let flags = &part[index..];
                if flags.contains(['e', 'w', '$']) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Git subcommands that mutate the checked-out tree (or
/// export an old tree over it) and must never run inside
/// `run:`, whether spelled directly (`git revert HEAD`) or
/// as a `Start-Process` argument (`Start-Process -FilePath
/// $exe -ArgumentList 'revert,--no-commit,HEAD'` with
/// `$exe='git'`). One list for both guards so they cannot
/// drift apart (issue #293).
const GIT_BANNED_SUBCOMMANDS: &[&str] = &[
    "checkout",
    "switch",
    "reset",
    "restore",
    "clean",
    "stash",
    "pull",
    "merge",
    "rebase",
    "cherry-pick",
    "clone",
    "bisect",
    "read-tree",
    "checkout-index",
    "update-ref",
    "symbolic-ref",
    "worktree",
    "submodule",
    "sparse-checkout",
    "apply",
    "am",
    "revert",
    "replace",
    "filter-branch",
    "filter-repo",
    "rm",
    "mv",
    "archive",
    "bundle",
    "fast-export",
    "fast-import",
];

/// Whether one bash line contains a backtick command
/// substitution outside single quotes. The substitution
/// glues its (usually empty) output into the surrounding
/// word, so `` g`echo`it checkout ``, `` se`echo`t -n ``
/// and `` ex`echo`it 0 `` run `git`/`set`/`exit` while
/// every first-token guard sees `gechoit`/`sechot`/
/// `exechoit` (issue #293). No shipped bash step uses
/// backtick substitution (the `$(...)` form is scanned by
/// `command_starts`), so it is rejected whole; a
/// single-quoted or backslash-escaped backtick is literal
/// text and stays allowed.
fn bash_line_has_backtick_substitution(line: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            // Outside single quotes a backslash escapes the
            // next character (`\``, `\"`, `\$` are literal).
            '\\' if !in_single => {
                chars.next();
            }
            '`' if !in_single => return true,
            _ => {}
        }
    }
    false
}

/// Variable name a token references, without `$`:
/// `$exe`, `${exe}`, `$exe,` and `-Destination:${e}`'s
/// value part all name `exe`/`e`. The braced spelling
/// previously parsed as `{exe}` and matched no recorded
/// assignment, so `$exe='pwsh'; Start-Process ${exe} ...`
/// and `$e='env:PATH'; Copy-Item ... -Destination ${e}`
/// slipped past the literal-content guards (issue #293).
/// Input is already lowercased and dequoted.
fn variable_reference_name(token: &str) -> Option<String> {
    let token = token.trim().trim_end_matches([',', ';', ')', ']']);
    let rest = token.strip_prefix('$')?;
    let name = if let Some(braced) = rest.strip_prefix('{') {
        braced.strip_suffix('}')?
    } else {
        rest
    };
    // Scoped spellings (`$script:exe`, `${global:exe}`)
    // name the same variable for these guards; a provider
    // spelling (`$env:PATH`) is not a variable reference.
    let name = match name.split_once(':') {
        Some(("global" | "script" | "local" | "private", rest)) => rest,
        Some(_) => return None,
        None => name,
    };
    if !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        Some(name.to_ascii_lowercase())
    } else {
        None
    }
}

/// Quoted fragments of an expression, lowercased, or
/// `None` when anything outside the fragments is not in
/// `allowed_outside` (so a cmdlet name or `$` variable
/// makes the expression computed, not literal).
fn quoted_fragments(text: &str, allowed_outside: &[char]) -> Option<Vec<String>> {
    let mut fragments = Vec::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' => {
                let quote = ch;
                let mut fragment = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == quote {
                        closed = true;
                        break;
                    }
                    fragment.push(inner.to_ascii_lowercase());
                }
                if !closed {
                    return None;
                }
                fragments.push(fragment);
            }
            _ if allowed_outside.contains(&ch) => {}
            _ => return None,
        }
    }
    Some(fragments)
}

/// Assignment left-hand side variable name: `$exe`,
/// `${exe}`, `[string]$exe`, `[string]${exe}` and the
/// scoped spellings all assign `exe`. A type annotation
/// previously hid the assignment from the literal tracker
/// (`[string]$exe='pwsh'`).
fn assignment_variable_name(lhs: &str) -> Option<String> {
    let lhs = lhs.trim().trim_start_matches(['{', '(', ' ', '\t']);
    // Type annotation: `[string]$exe`, `[System.String]${exe}`.
    let lhs = if lhs.starts_with('[') {
        lhs.split_once(']').map(|(_, rest)| rest.trim())?
    } else {
        lhs
    };
    variable_reference_name(lhs.trim_end_matches(['+', '-']))
}

/// Every variable an assignment left-hand side names:
/// the plain `$exe`, a block-nested assignment
/// (`if ($true) { $exe='pwsh' }`, whose segment reaches
/// the trackers with the block header still attached),
/// and a multiple assignment (`$a,$exe='x','pwsh'`,
/// whose values line up with the names in order). A
/// braced name (`${exe}`) is not a block header: the
/// `{` there is preceded by `$`. Every comma part must
/// parse as a variable, or the whole left-hand side is
/// not an assignment this tracker models.
fn assignment_lhs_names(lhs: &str) -> Vec<String> {
    let lhs = match lhs.rfind('{') {
        Some(position) if !lhs[..position].ends_with('$') => {
            let tail = lhs[position + 1..].trim_start();
            if tail.starts_with('$') || tail.starts_with('[') {
                tail
            } else {
                lhs
            }
        }
        _ => lhs,
    };
    let mut names = Vec::new();
    for part in lhs.split(',') {
        let Some(name) = assignment_variable_name(part) else {
            return Vec::new();
        };
        names.push(name);
    }
    names
}

/// Split at an operator (`-join`, `-f`) that appears
/// outside quotes: a literal value may itself contain
/// the spelling (`$exe='cargo-fmt'` is not a format
/// construction).
fn split_at_operator_outside_quotes<'a>(
    text: &'a str,
    operator: &str,
) -> Option<(&'a str, &'a str)> {
    let bytes = text.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            _ if !in_single
                && !in_double
                && text[index..].starts_with(operator)
                && (index == 0
                    || bytes[index - 1].is_ascii_whitespace()
                    || matches!(bytes[index - 1], b')' | b','))
                && text[index + operator.len()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_whitespace() || matches!(ch, '\'' | '"' | '(')) =>
            {
                return Some((&text[..index], &text[index + operator.len()..]));
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Assignment texts inside one `;` segment: the segment
/// itself plus any parenthesized condition assignment
/// (`if (($exe='tar')) { }`, `while (($e='env:PATH')) { }`),
/// whose left-hand side otherwise hides behind the
/// condition header and matched no tracker. A parenthesis
/// only opens a candidate when a variable/type-annotated
/// assignment follows it, so shipped conditions
/// (`if ($errors.Count -gt 0)`, `if (!(Test-Path $x))`)
/// and parenthesized cmdlet values (`(Resolve-Path
/// ...).Path`) produce no extra candidate.
fn assignment_candidates(segment: &str) -> Vec<&str> {
    let mut candidates = vec![segment];
    for (position, ch) in segment.char_indices() {
        if ch != '(' {
            continue;
        }
        let rest = segment[position + 1..].trim_start_matches(['(', ' ', '\t']);
        if (rest.starts_with('$') || rest.starts_with('['))
            && rest.contains('=')
            && !candidates.contains(&rest)
        {
            candidates.push(rest);
        }
    }
    candidates
}

/// Literal string assignments in one step script, as
/// (lowercased variable name without `$`, lowercased
/// concatenated value): `$exe='git'`, `$e='env:PATH'`,
/// `$e='env:'+'PATH'`, `[string]$exe='pwsh'`,
/// `${exe}='pwsh'`, `$exe=('pw','sh' -join '')`,
/// `$exe=('{0}{1}' -f 'pw','sh')`, the chained
/// `$a='pwsh'; $exe=$a` (resolved transitively), a
/// block-nested assignment (`if ($true) { $exe='pwsh' }`),
/// a multiple assignment (`$a,$exe='x','pwsh'`) and a
/// plain-literal `-replace` construction
/// (`$exe=('pwshx' -replace 'x')`,
/// `$e=('envx:PATH' -replace 'x')`). A
/// variable-held program/provider path is only as safe
/// as what was assigned to it, and the shipped uses
/// assign a computed path (`(Resolve-Path ...).Path`,
/// `Join-Path ...`), never a bare literal naming a gate
/// tool or provider slot, so tracking the literal
/// assignments lets the `Start-Process`/provider guards
/// judge the variable by its contents. Only a right-hand
/// side made of quoted fragments (joined by `+`, `-join`
/// or `-f`) or a plain variable reference counts;
/// anything else (cmdlet call, interpolation, method
/// call) is not recorded here — constructed provider
/// paths are tracked by `constructed_provider_variables`.
fn literal_string_assignments(lines: &[String]) -> Vec<(String, String)> {
    let mut assignments: Vec<(String, String)> = Vec::new();
    let mut aliases: Vec<(String, String)> = Vec::new();
    for line in lines {
        for segment in line
            .split(';')
            .flat_map(|segment| assignment_candidates(segment.trim()))
        {
            let segment = segment.trim();
            let Some((lhs, rhs)) = segment.split_once('=') else {
                continue;
            };
            // `==`/`>=`/`<=`/`!=` comparisons and the
            // `-eq` family are not assignments; a `+=`
            // appends to a value this tracker does not
            // model, so only plain `=` records.
            if lhs.trim_end().ends_with(['+', '-', '<', '>', '!', '='])
                || rhs.trim_start().starts_with('=')
            {
                continue;
            }
            let names = assignment_lhs_names(lhs);
            if names.is_empty() {
                continue;
            }
            // Multiple assignment: `$a,$exe='x','pwsh'`
            // lines the literal values up with the names
            // in order; only a purely literal value list
            // is recorded.
            if names.len() > 1 {
                let rhs = rhs.trim().trim_end_matches(['}', ')']);
                if let Some(values) = quoted_fragments(rhs, &[',', '(', ')', '@', ' ', '\t']) {
                    for (name, value) in names.into_iter().zip(values) {
                        if !value.is_empty() {
                            assignments.push((name, value));
                        }
                    }
                }
                continue;
            }
            let name = names.into_iter().next().unwrap();
            // Chained assignment first, on the untrimmed
            // right-hand side: `$exe=$a`, `$exe=${a}`,
            // `$exe=($a)` copies whatever `$a` held. The
            // braced spelling must be read before the
            // trailing-`}` trim below eats its closing
            // brace.
            let rhs_raw = rhs.trim();
            let rhs_raw_lower = rhs_raw.to_ascii_lowercase();
            let chain_source =
                variable_reference_name(rhs_raw_lower.trim_matches(['(', ')', ' ', '\t']));
            // A condition/block tail (`if (($exe='tar')) {
            // }`, `if ($true) { $exe='pwsh' }`) is not part
            // of the value.
            let mut rhs = rhs_raw;
            loop {
                let trimmed = rhs.trim_end_matches(['}', ')', ' ', '\t']);
                match trimmed.strip_suffix('{') {
                    Some(stripped) => rhs = stripped,
                    None => {
                        rhs = trimmed;
                        break;
                    }
                }
            }
            let rhs_lower = rhs.to_ascii_lowercase();
            if let Some(source) = chain_source {
                if source != name {
                    aliases.push((name, source));
                }
                continue;
            }
            // `-replace` construction with a plain literal
            // pattern: `$exe=('pwshx' -replace 'x')` is
            // `pwsh` and `$e=('envx:PATH' -replace 'x')`
            // is `env:PATH`, with no fragment spelling
            // either. The case-sensitive/insensitive
            // spellings (`-creplace`, `-ireplace`) resolve
            // the same way on the lowercased text. A regex
            // pattern (`.`, `x+`, `[x]`) is not resolved
            // here; the constructed-expression tracker
            // rejects the variable at its use site instead.
            if let Some((before, after)) = ["-creplace", "-ireplace", "-replace"]
                .iter()
                .find_map(|operator| split_at_operator_outside_quotes(&rhs_lower, operator))
            {
                let base = quoted_fragments(before, &['(', ')', ' ', '\t']);
                let parts = quoted_fragments(after, &[',', '(', ')', ' ', '\t']);
                if let (Some(base), Some(parts)) = (base, parts) {
                    if base.len() == 1 && !parts.is_empty() {
                        let pattern = &parts[0];
                        let replacement = parts.get(1).map_or("", String::as_str);
                        if !pattern.is_empty()
                            && pattern.chars().all(|ch| {
                                ch.is_ascii_alphanumeric()
                                    || matches!(ch, ':' | '/' | '\\' | '-' | '_' | ' ')
                            })
                        {
                            let value = base[0].replace(pattern, replacement);
                            if !value.is_empty() {
                                assignments.push((name, value));
                            }
                        }
                    }
                }
                continue;
            }
            // `-join` construction:
            // `$exe=('pw','sh' -join '')`,
            // `$exe=@('pw','sh') -join ''`. The fragments
            // before `-join` joined by the separator
            // fragment after it are the literal value.
            if let Some((before, after)) = split_at_operator_outside_quotes(&rhs_lower, "-join") {
                let parts = quoted_fragments(before, &['(', ')', ',', '@', ' ', '\t']);
                let separator = quoted_fragments(after, &['(', ')', ' ', '\t']);
                if let (Some(parts), Some(separator)) = (parts, separator) {
                    if !parts.is_empty() {
                        let value = parts.join(separator.first().map_or("", String::as_str));
                        if !value.is_empty() {
                            assignments.push((name, value));
                        }
                    }
                }
                continue;
            }
            // `-f` format construction:
            // `$exe=('{0}{1}' -f 'pw','sh')`. Only the
            // sequential `{0}{1}...` format is resolved;
            // any other format string is left unrecorded
            // (the constructed-provider tracker still sees
            // a provider fragment in it).
            if let Some((before, after)) = split_at_operator_outside_quotes(&rhs_lower, "-f") {
                let format = quoted_fragments(before, &['(', ')', ' ', '\t']);
                let parts = quoted_fragments(after, &['(', ')', ',', ' ', '\t']);
                if let (Some(format), Some(parts)) = (format, parts) {
                    let sequential: String = (0..parts.len())
                        .map(|index| format!("{{{index}}}"))
                        .collect();
                    if format.first().is_some_and(|text| *text == sequential) && !parts.is_empty() {
                        let value: String = parts.concat();
                        if !value.is_empty() {
                            assignments.push((name, value));
                        }
                    }
                }
                continue;
            }
            // Quoted fragments joined by `+`: strip the
            // quotes, `+`, parentheses and whitespace and
            // keep the concatenated literal. A `$` outside
            // the fragments (interpolation, another
            // variable) or a bare word (cmdlet name) means
            // the value is computed, not literal.
            if let Some(fragments) = quoted_fragments(rhs, &['+', '(', ')', ' ', '\t']) {
                let value: String = fragments.concat();
                if !value.is_empty() {
                    assignments.push((name, value));
                }
            }
        }
    }
    // Transitive closure over chained assignments:
    // `$a='pwsh'; $exe=$a; $p=$exe` records the literal
    // under every name in the chain, so whichever name
    // reaches `Start-Process`/a provider destination is
    // judged by the same contents.
    loop {
        let mut grew = false;
        for (name, source) in &aliases {
            let inherited: Vec<String> = assignments
                .iter()
                .filter(|(assigned, _)| assigned == source)
                .map(|(_, value)| value.clone())
                .collect();
            for value in inherited {
                if !assignments.contains(&(name.clone(), value.clone())) {
                    assignments.push((name.clone(), value));
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    assignments
}

/// Variables assigned a constructed provider path: the
/// right-hand side is not a plain literal (that is
/// `literal_string_assignments`) but its quoted fragments
/// spell a provider prefix, as in
/// `$e=('env:PATHX'.Remove(8))`,
/// `$e=(('env:','PATH') -join '')` or
/// `$e=('{0}{1}' -f 'env:','PATH')`. Judging only the
/// resolved literal missed the `.Remove()` form, whose
/// value is `env:PATH` with no literal assignment to
/// record. A quoted fragment is required: the shipped
/// `$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'`
/// mentions `$env:` unquoted and is not recorded.
fn constructed_provider_variables(lines: &[String]) -> Vec<String> {
    let mut names_out = Vec::new();
    for line in lines {
        for segment in line
            .split(';')
            .flat_map(|segment| assignment_candidates(segment.trim()))
        {
            let segment = segment.trim();
            let Some((lhs, rhs)) = segment.split_once('=') else {
                continue;
            };
            if lhs.trim_end().ends_with(['+', '-', '<', '>', '!', '='])
                || rhs.trim_start().starts_with('=')
            {
                continue;
            }
            let names = assignment_lhs_names(lhs);
            if names.is_empty() {
                continue;
            }
            // Every quoted fragment on the right-hand side,
            // whatever construction joins them.
            let mut fragments = Vec::new();
            let mut chars = rhs.chars();
            while let Some(ch) = chars.next() {
                if matches!(ch, '\'' | '"') {
                    let quote = ch;
                    let mut fragment = String::new();
                    for inner in chars.by_ref() {
                        if inner == quote {
                            break;
                        }
                        fragment.push(inner.to_ascii_lowercase());
                    }
                    fragments.push(fragment);
                }
            }
            let joined: String = fragments.concat();
            if ["env:", "variable:", "function:", "alias:"]
                .iter()
                .any(|prefix| joined.contains(prefix))
            {
                for name in names {
                    if !names_out.contains(&name) {
                        names_out.push(name);
                    }
                }
            }
        }
    }
    names_out
}

/// Variables assigned a constructed quoted expression:
/// the right-hand side builds its value from quoted
/// fragments with an operator or method the literal
/// tracker does not resolve (`$exe=('pwshx' -replace
/// 'x+')`, `$e=('envx:PATH' -creplace 'x+')`,
/// `$exe=(('tarx').Remove(3))`, `$exe=@('tar','x')[0]`,
/// `$exe='pw'+$x`, including inside a condition
/// assignment). Judging
/// such a variable by its fragments alone misses the
/// program/provider slot it reaches, so the
/// `Start-Process`/provider guards reject it at the use
/// site. The shipped variables assign a computed path
/// with a cmdlet (`Join-Path $env:RUNNER_TEMP
/// 'vela-webview'`, `(Resolve-Path ...).Path`), never a
/// quoted-expression construction, so they are not
/// recorded.
fn constructed_expression_variables(lines: &[String]) -> Vec<String> {
    let mut names_out = Vec::new();
    for line in lines {
        for segment in line
            .split(';')
            .flat_map(|segment| assignment_candidates(segment.trim()))
        {
            let segment = segment.trim();
            let Some((lhs, rhs)) = segment.split_once('=') else {
                continue;
            };
            if lhs.trim_end().ends_with(['+', '-', '<', '>', '!', '='])
                || rhs.trim_start().starts_with('=')
            {
                continue;
            }
            let names = assignment_lhs_names(lhs);
            if names.is_empty() {
                continue;
            }
            let rhs = rhs.trim();
            let lower = rhs.to_ascii_lowercase();
            // `@('tar','x')[0]` starts with the array
            // subexpression operator, not a quote/paren.
            let quoted_expression =
                lower.starts_with(['\'', '"', '(', '@']) && lower.contains(['\'', '"']);
            // Case variants (`-creplace`, `-csplit`),
            // parenthesized method calls
            // (`(('tarx').Remove(3))`, whose `).` the
            // quote-dot forms miss) and array subscripting
            // (`@('tar','x')[0]`, `('tar','x')[0]`) build
            // the value the same way. The shipped computed
            // assignments (`Join-Path ...`,
            // `(Resolve-Path ...).Path`) carry no quoted
            // fragment, so they stay untracked.
            let construction = [
                "-replace",
                "-creplace",
                "-ireplace",
                "-split",
                "-csplit",
                "-isplit",
                "-join",
                "-f ",
                "'.",
                "\".",
                ").",
                ")[",
            ]
            .iter()
            .any(|marker| lower.contains(marker))
                || (lower.contains('+') && lower.contains('$'));
            // Construction through an intermediate
            // variable: `$s='tarx'; $exe=$s.Remove(3)`,
            // `$exe=$a[0]`, `$exe=$h.exe` and the
            // interpolation `$s='tar'; $exe="$s"` build
            // the same value with no quoted fragment on
            // this right-hand side for the check above.
            // A plain chain (`$exe=$a`) stays with the
            // literal tracker's transitive closure, and
            // the shipped cmdlet-computed assignments
            // (`Join-Path ...`, `(Resolve-Path
            // ...).Path`) do not start with a variable
            // or an interpolating string.
            let rhs_trimmed = lower.trim_start_matches(['(', ' ', '\t']);
            let variable_construction = (rhs_trimmed.starts_with('$')
                && (rhs_trimmed.contains(['[', '.'])
                    || [
                        "-replace",
                        "-creplace",
                        "-ireplace",
                        "-split",
                        "-csplit",
                        "-isplit",
                        "-join",
                        "-f ",
                        "+",
                    ]
                    .iter()
                    .any(|marker| rhs_trimmed.contains(marker))))
                || (rhs_trimmed.starts_with('"') && rhs_trimmed.contains('$'));
            if (quoted_expression && construction) || variable_construction {
                for name in names {
                    if !names_out.contains(&name) {
                        names_out.push(name);
                    }
                }
            }
        }
    }
    names_out
}

/// Whether a command-position token is a glob/extglob
/// pattern that expands to a file before lookup:
/// `g?t`, `[g]it`, `g?t$''` and `[g]it$''` in bash (the
/// `$''` empty quote glues nothing, so the glob still
/// expands — exempting every `$`-carrying name let both
/// through), and the extglob forms `@(g)it`, `?(g)it`,
/// `+(g)it`, `*(g)it`, `!(x)it` once `shopt -s extglob`
/// is on. The one exemption is the pwsh index/member
/// value form (`$errors[0]` in the shipped ParseFile
/// guard), which is a value, not a command name, and
/// only in a pwsh step. Input is the effective first
/// token, already lowercased.
fn glob_command_name_is_banned(start_first: &str, pwsh: bool) -> bool {
    if pwsh && start_first.starts_with('$') && start_first.contains('[') {
        return false;
    }
    let base = start_first
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(start_first);
    // A bracket glob spells letters (`[g]it`, `g[i]t`,
    // `[a-z]it`); an index access (`$errors[0]`) carries
    // digits and is handled by the exemption above.
    let bracket_glob = base
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .is_some_and(|(inner, _)| {
            !inner.is_empty() && inner.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-')
        })
        && !base.contains("::")
        // A pwsh type annotation (`[string]$exe='pwsh'`)
        // is an assignment, not a bracket glob.
        && !(base.starts_with('[') && base.contains("]$"));
    base.contains(['*', '?'])
        || bracket_glob
        || (!pwsh
            && ["@(", "?(", "+(", "*(", "!("]
                .iter()
                .any(|marker| base.contains(marker)))
}

fn check_step_execution_guards(
    label: &str,
    job_name: &str,
    job_val: &YamlValue,
    step: &YamlValue,
) -> Result<()> {
    check_if_allowed(label, job_name, step, "step")?;
    check_continue_on_error_absent(label, job_name, step, "step")?;
    // A step working-directory retargets every relative path in
    // the step (e.g. `./tools/test-windows-orchestration.ps1`)
    // at a directory an earlier step prepared, while the
    // textual command still counts as the gate.
    if yget(step, "working-directory").is_some() {
        bail!("{label} job `{job_name}` step must not set working-directory");
    }
    if let Some(shell) = yget(step, "shell").and_then(YamlValue::as_str) {
        if shell != "pwsh" && shell != "bash" {
            bail!("{label} job `{job_name}` step shell must be pwsh or bash, got {shell}");
        }
    }
    // Effective shell: an explicit `shell:` wins, otherwise the
    // runner default (pwsh on Windows images, bash elsewhere).
    let effective_pwsh = match yget(step, "shell").and_then(YamlValue::as_str) {
        Some("pwsh") => true,
        Some(_) => false,
        None => yget(job_val, "runs-on")
            .and_then(YamlValue::as_str)
            .is_some_and(|image| image.contains("windows")),
    };
    // Only known actions may run in a gated job: an arbitrary
    // third-party action can write $GITHUB_PATH shims that shadow
    // cargo/pnpm for every later step. Pinning (check-workflow-pins)
    // fixes the version; this list fixes the identity.
    let uses = step_uses(step);
    if !uses.is_empty() {
        let action = uses.split('@').next().unwrap_or("");
        if !matches!(
            action,
            "actions/checkout"
                | "actions/setup-node"
                | "actions/upload-artifact"
                | "actions/download-artifact"
                | "dtolnay/rust-toolchain"
                | "pnpm/action-setup"
        ) {
            bail!("{label} job `{job_name}` step uses non-allowlisted action `{uses}`");
        }
    }
    check_env_guards(label, job_name, step, "step")?;
    // Only the two pinned prepare steps may write step outputs; a
    // second writer (even with a duplicate `id: verify`) would
    // overwrite the verified sha/tag the packaging jobs consume.
    let step_id = yget(step, "id").and_then(YamlValue::as_str);
    let may_write_outputs = label == "release.yml"
        && job_name == "prepare"
        && matches!(step_id, Some("verify" | "meta"));
    // Script-level state for the segment scan below: loop depth
    // (`|| break` outside a loop swallows the failure in both
    // shells) and an open `|| { ... }` guard block, which must
    // contain a failing terminator before it closes.
    let mut bash_loop_depth: i32 = 0;
    let mut brace_depth: i32 = 0;
    let mut loop_brace_stack: Vec<i32> = Vec::new();
    let mut pending_loop_brace = false;
    // Open `|| { ... }` guard block: (brace depth, conditional
    // frames by brace depth, saw top-level terminator, last
    // top-level segment was `false`). An exit/throw/false only
    // counts at the block's top level: `|| { if [ 1 -eq 2 ];
    // then exit 1; fi; }` never exits and swallows the failure.
    let mut or_block: Option<(i32, Vec<i32>, bool, bool)> = None;
    let mut logical_lines: Vec<String> = Vec::new();
    // `cmd || true` is continue-on-error spelled in shell. Match on
    // a whitespace/quote/backslash-free lowercase form so spacing,
    // case and quote-split spellings (`RUST''FLAGS=`,
    // `GITHUB''_ENV`) cannot slip past a fixed-substring blacklist,
    // and parse the segment structure for the variants a substring
    // cannot see.
    let joined_lines = joined_script_lines(step_run(step), effective_pwsh);
    let script_lines: Vec<String> = joined_lines
        .iter()
        .map(|line| strip_shell_comment(line).to_owned())
        .collect();
    // Inside an `if`/`while` condition until `then`/`do`: the
    // pinned checks script's `if [ a ] && [ b ]` is a condition,
    // not a swallowed gate command.
    let mut in_condition = false;
    // Heredoc terminator lines are not commands, in any job:
    // the shipped `python3 - <<'PY'` ELF stamp check ends
    // with a bare `PY` line that is not a `py` launcher
    // invocation, and a legitimate `cat <<PY` in another job
    // ends the same way. Only a line exactly equal to the
    // open heredoc's delimiter is skipped; body lines are
    // still scanned like any other line.
    let mut heredoc_delimiters: Vec<String> = Vec::new();
    // Literal `$name='...'` assignments in this step, so a
    // variable-held program/provider path can be judged by
    // its contents (`$exe='git'`, `$e='env:PATH'`).
    let literal_assignments = literal_string_assignments(&script_lines);
    // Variables holding a constructed provider path
    // (`$e=('env:PATHX'.Remove(8))`), judged like the
    // literal ones at a provider destination.
    let constructed_provider_vars = constructed_provider_variables(&script_lines);
    // Variables holding a constructed quoted expression
    // (`$exe=('pwshx' -replace 'x+')`), rejected at a
    // `Start-Process`/provider use site like the literal
    // and constructed-provider ones.
    let constructed_expression_vars = constructed_expression_variables(&script_lines);
    for (line_index, line) in script_lines.iter().enumerate() {
        let line = line.as_str();
        if heredoc_delimiters
            .first()
            .is_some_and(|delimiter| line.trim() == delimiter)
        {
            heredoc_delimiters.remove(0);
            continue;
        }
        // Bash backtick substitution glues its output into
        // the surrounding word (`` g`echo`it checkout ``
        // runs `git`), defeating every first-token guard;
        // no shipped bash step uses it. In pwsh the
        // backtick is an escape character, not a
        // substitution, and the shipped cmd smoke uses it.
        if !effective_pwsh && bash_line_has_backtick_substitution(line) {
            bail!(
                "{label} job `{job_name}` step uses bash backtick command substitution: {}",
                line.trim()
            );
        }
        if !effective_pwsh {
            if let Some(position) = line.find("<<") {
                let rest = line[position + 2..].trim_start();
                // `<<<` is a here-string, not a heredoc.
                if !rest.starts_with('<') {
                    let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
                    let rest = rest
                        .strip_prefix('\'')
                        .or_else(|| rest.strip_prefix('"'))
                        .unwrap_or(rest);
                    let delimiter: String = rest
                        .chars()
                        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                        .collect();
                    if delimiter
                        .chars()
                        .next()
                        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
                    {
                        heredoc_delimiters.push(delimiter);
                    }
                }
            }
        }
        let compact: String = line
            .chars()
            .filter(|ch| !ch.is_whitespace() && !matches!(ch, '\'' | '"' | '\\' | '`'))
            .collect::<String>()
            .to_ascii_lowercase();
        for swallow in [
            "set+e",
            "set+oerrexit",
            "set+opipefail",
            "iffalse;",
            "if($false)",
            "whilefalse;",
            "while($false)",
            "untiltrue;",
            // Writing these files rewires later steps' env/PATH.
            "github_env",
            "github_path",
            // Compiler-flag env can silence clippy/tests wholesale.
            "rustflags=",
            "cargo_encoded_rustflags=",
            "rustdocflags=",
            // Assigning the result variables fakes success.
            // The braced spelling (`${LASTEXITCODE}=0`)
            // hides the `=` behind the closing brace, and
            // every compound operator rewrites it just the
            // same (`$LASTEXITCODE -= $LASTEXITCODE`
            // zeroes it without spelling `=0`).
            "lastexitcode=",
            "lastexitcode+=",
            "lastexitcode-=",
            "lastexitcode*=",
            "lastexitcode/=",
            "lastexitcode%=",
            "lastexitcode}=",
            "lastexitcode}+=",
            "lastexitcode}-=",
            "lastexitcode}*=",
            "lastexitcode}/=",
            "lastexitcode}%=",
            // Increment/decrement rewrites it just the
            // same: `while ($LASTEXITCODE -gt 0) {
            // $null=$LASTEXITCODE-- }` walks any positive
            // exit code down to 0 before the guard reads
            // it, and the prefix spelling
            // (`++$LASTEXITCODE`) is the same write.
            "lastexitcode--",
            "lastexitcode++",
            "lastexitcode}--",
            "lastexitcode}++",
            "--$lastexitcode",
            "++$lastexitcode",
            "--${lastexitcode}",
            "++${lastexitcode}",
            "set-variablelastexitcode",
            // Indirect variable access / dynamic execution can
            // rebuild every banned name at runtime. The whole
            // variable-cmdlet family counts:
            // `Clear-Variable LASTEXITCODE` (or
            // `Remove-Variable`) between a gate command and
            // its guard leaves `$LASTEXITCODE` as `$null`,
            // so the guard is false and the failure is
            // swallowed exactly like `Set-Variable ... 0`.
            // No shipped step uses any of them.
            "set-variable",
            "get-variable",
            "new-variable",
            "clear-variable",
            "remove-variable",
            "setenvironmentvariable",
            "scriptblock]::create",
            "invoke-expression",
            "invoke-command",
            "start-job",
            "start-threadjob",
            // Provider spellings of the result variables and
            // direct .NET/scriptblock invocation rebuild the
            // banned exits without spelling `exit`:
            // `Set-Item variable:LASTEXITCODE 0`,
            // `[Environment]::Exit(0)`, `$sb.Invoke()`.
            "variable:lastexitcode",
            "variable:erroractionpreference",
            "]::exit(",
            // Bare `.Invoke` (no parentheses) is the same
            // call in pwsh; it is scanned as a bare word
            // below like `.Start`, so `.InvokeSomething`
            // identifiers stay allowed.
            // Scriptblock/delegate invocation spellings that
            // do not contain `.invoke(`:
            // `$sb.InvokeReturnAsIs()`, `$d.DynamicInvoke()`,
            // `$sb.BeginInvoke()`.
            "invokereturnasis",
            "dynamicinvoke",
            "begininvoke",
            // `$host.SetShouldExit(0)` exits the host with a
            // chosen status without spelling `exit`; no
            // shipped step uses it.
            "setshouldexit",
            // Constructed process execution in argument
            // position: `$psi = New-Object
            // System.Diagnostics.ProcessStartInfo; ...
            // Write-Host $p.Start()` has no `]::` and no
            // command-position token, so it is caught at
            // line level. `Start-Process` itself contains
            // none of these fragments.
            ".start(",
            "processstartinfo",
            "diagnostics.process",
            // Constructed member invocation / type name:
            // `$t='System.Diagnostics.Pro'+'cess';
            // $p=New-Object $t; $m='Start';
            // Write-Host $p.$m()` spells neither `.Start(`
            // nor the type. No shipped step uses `.$`
            // member access or `New-Object` at all.
            ".$",
            // No shipped step uses `New-Object` at all, so
            // it is rejected whole like awk: the
            // constructed type spellings
            // (`New-Object -TypeName
            // ('System.Diagnostics.Pro'+'cess')`,
            // `New-Object ('System.Diagnostics.Pro'+'cess')`)
            // spell neither the type nor a `$` for the
            // narrower patterns below.
            "new-object",
            "new-object$",
            // The same construction with the parameter
            // spelled out or splatted:
            // `New-Object -TypeName $t`, `New-Object @a`,
            // `New-Object ($t)`, and the parenthesized
            // member name `$p.('Sta'+'rt')()` (compact:
            // `.(sta+rt)()`), which is `$p.$m()` with the
            // name built inline. No shipped step uses
            // `New-Object` or `.(` member access.
            "new-object-typename$",
            "new-object-type$",
            // Parameter abbreviation and colon-value forms
            // of the same construction: `New-Object -Typ
            // $t`, `New-Object -TypeName:$t`,
            // `New-Object -Typ:$t`. No shipped step uses
            // `New-Object` at all.
            "new-object-typ$",
            "new-object-typename:$",
            "new-object-type:$",
            "new-object-typ:$",
            "new-object@",
            "new-object(",
            ".(",
            "alias:",
            "function:",
            "${!",
        ] {
            if compact.contains(swallow) {
                bail!(
                    "{label} job `{job_name}` step swallows command failures ({swallow}): {}",
                    line.trim()
                );
            }
        }
        // `.Start` without parentheses is the same method
        // call in pwsh (`$p.Start` on its own line invokes
        // the parameterless overload), so `.start` counts
        // unless a longer member name follows it: the
        // shipped `$versionOut.StartsWith('Vela ')` is a
        // string check, not a process start.
        for (position, _) in compact.match_indices(".start") {
            let after = &compact[position + ".start".len()..];
            if !after
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                bail!(
                    "{label} job `{job_name}` step swallows command failures (.start): {}",
                    line.trim()
                );
            }
        }
        // `.Invoke` without parentheses is the same
        // scriptblock/delegate call in pwsh (`$sb={clip}`
        // then `$sb.Invoke` resets `$LASTEXITCODE`), so
        // `.invoke` counts unless a longer member name
        // follows it (`.InvokeSomething`); a plain
        // `$invokeCount` variable has no dot and the
        // shipped `Invoke-WebRequest` cmdlet does not
        // contain `.invoke` either.
        for (position, _) in compact.match_indices(".invoke") {
            let after = &compact[position + ".invoke".len()..];
            if !after
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            {
                bail!(
                    "{label} job `{job_name}` step swallows command failures (.invoke): {}",
                    line.trim()
                );
            }
        }
        // Static .NET invocation anywhere on the line, not
        // just at a command start: a glued assignment
        // right-hand side
        // (`$null=[Process]::Start('git','checkout ...')`,
        // `$null=([Environment]::CurrentDirectory='/tmp')`)
        // or a type held in a variable (`$t::Exit(0)`) runs
        // code / exits / retargets the working directory
        // without spelling a command. The one shipped use is
        // the pinned ParseFile syntax check, exactly once on
        // its line.
        {
            // A Rust test-path filter (`tests::approval_...`)
            // is not a static invocation; `]::` and a
            // variable-held type (`$t::Exit(0)`) are.
            let static_occurrences = compact
                .match_indices("::")
                .filter(|(position, _)| {
                    let before = &compact[..*position];
                    before.ends_with(']')
                        || before
                            .rsplit(|ch: char| {
                                !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$' | '{' | '}'))
                            })
                            .next()
                            .is_some_and(|token| token.starts_with('$'))
                })
                .count();
            let parsefile = "[void][system.management.automation.language.parser]::parsefile(";
            if static_occurrences > 0 && !(static_occurrences == 1 && compact.contains(parsefile)) {
                bail!(
                    "{label} job `{job_name}` step uses static .NET invocation: {}",
                    line.trim()
                );
            }
        }
        if compact.contains("github_output") && !may_write_outputs {
            bail!(
                "{label} job `{job_name}` step must not write GITHUB_OUTPUT outside the pinned prepare steps: {}",
                line.trim()
            );
        }
        // Dangerous env assignment in quote/backslash-split
        // spelling (`PA''TH=`, `BASH""_ENV=`, `PA\TH=`) for
        // every dangerous name, not just the compiler flags:
        // strip quotes/backslashes, collapse whitespace to one
        // space, then require a word boundary before `name=`
        // so `VELA_HOME=`/`cargo_home=` do not trip `home=`.
        let compact_env: String = {
            let mut out = String::new();
            let mut last_space = true;
            for ch in line.chars() {
                if matches!(ch, '\'' | '"' | '\\' | '`') {
                    continue;
                }
                if ch.is_whitespace() {
                    if !last_space {
                        out.push(' ');
                        last_space = true;
                    }
                } else {
                    out.push(ch.to_ascii_lowercase());
                    last_space = false;
                }
            }
            out
        };
        for name in DANGEROUS_ENV_NAMES {
            let assigned = ["=", "+=", "-=", "*=", "/=", "%="].iter().any(|op| {
                compact_env.starts_with(&format!("{name}{op}"))
                    || [' ', ';', '&', '|', '{', '(', '!']
                        .iter()
                        .any(|boundary| compact_env.contains(&format!("{boundary}{name}{op}")))
                    || compact_env.contains(&format!("$env:{name}{op}"))
                    || compact_env.contains(&format!("$env:{name} {op}"))
                    || compact_env.contains(&format!("${{env:{name}}}{op}"))
                    || compact_env.contains(&format!("${{env:{name}}} {op}"))
            });
            if assigned {
                bail!(
                    "{label} job `{job_name}` step assigns dangerous env {name}: {}",
                    line.trim()
                );
            }
        }
        // Every `GIT_*` assignment, in the same spellings:
        // `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.co
        // GIT_CONFIG_VALUE_0=checkout git co HEAD~1` checks
        // out old code through an injected alias, and
        // `GIT_DIR=`/`GIT_WORK_TREE=`/`GIT_EXEC_PATH=`
        // retarget git itself. The per-target cargo pattern
        // names (`CARGO_TARGET_<triple>_RUSTFLAGS=...`) are
        // scanned the same way. No shipped step assigns one.
        for prefix in ["git_", "cargo_target_"] {
            for (position, _) in compact_env.match_indices(prefix) {
                let before = &compact_env[..position];
                let boundary =
                    before.is_empty() || before.ends_with([' ', ';', '&', '|', '{', '(', '!', ':']);
                if !boundary {
                    continue;
                }
                let rest = &compact_env[position..];
                let name_len = rest
                    .chars()
                    .take_while(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '_')
                    .map(char::len_utf8)
                    .sum::<usize>();
                let tail = rest[name_len..].trim_start();
                if is_dangerous_env_name(&rest[..name_len])
                    && ["=", "+=", "-=", "*=", "/=", "%="]
                        .iter()
                        .any(|op| tail.starts_with(op))
                {
                    bail!(
                        "{label} job `{job_name}` step assigns dangerous env {}: {}",
                        &rest[..name_len],
                        line.trim()
                    );
                }
            }
        }
        // $ErrorActionPreference in any scope/spelling, set to
        // anything but the literal terminating value, swallows
        // pwsh failures: a constructed value
        // (`$p='Con'+'tinue'; $ErrorActionPreference=$p`) hides
        // the word `Continue` from a substring check, so every
        // assignment whose value is not exactly `Stop` is
        // rejected. Each assignment on the line is checked on
        // its own: a `=Stop` earlier on the line does not
        // cover a later constructed assignment
        // (`$ErrorActionPreference='Stop';
        // $ErrorActionPreference=$p`), and
        // `$PSNativeCommandUseErrorActionPreference=$false`
        // is rejected the same way (only `$true` is allowed
        // for that variable).
        if compact.contains("erroractionpreference")
            && (compact.contains("continue") || compact.contains("ignore"))
        {
            bail!(
                "{label} job `{job_name}` step sets ErrorActionPreference to a non-terminating value: {}",
                line.trim()
            );
        }
        for (position, _) in compact.match_indices("erroractionpreference") {
            let rest = &compact[position + "erroractionpreference".len()..];
            // The braced spelling
            // (`${PSNativeCommandUseErrorActionPreference}=$false`,
            // `${ErrorActionPreference}=$p`) hides the `=`
            // behind the closing brace. Every compound
            // operator (`$ErrorActionPreference -= 1`,
            // `${PSNativeCommandUseErrorActionPreference}
            // *= 0`) rewrites the preference just the same
            // and is never the terminating literal, so it
            // is rejected whatever value follows.
            // Increment/decrement (`$ErrorActionPreference--`,
            // `++$PSNativeCommandUseErrorActionPreference`)
            // is the same rewrite with no `=` at all.
            let before = &compact[..position];
            if ["++", "--", "}++", "}--"]
                .iter()
                .any(|op| rest.starts_with(op))
                || [
                    "++$",
                    "--$",
                    "++${",
                    "--${",
                    "++$psnativecommanduse",
                    "--$psnativecommanduse",
                    "++${psnativecommanduse",
                    "--${psnativecommanduse",
                ]
                .iter()
                .any(|op| before.ends_with(op))
            {
                bail!(
                    "{label} job `{job_name}` step sets ErrorActionPreference to a non-terminating value: {}",
                    line.trim()
                );
            }
            let (value, compound) =
                if let Some(value) = rest.strip_prefix('=').or_else(|| rest.strip_prefix("}=")) {
                    (value, false)
                } else if let Some(value) = [
                    "+=", "-=", "*=", "/=", "%=", "}+=", "}-=", "}*=", "}/=", "}%=",
                ]
                .iter()
                .find_map(|op| rest.strip_prefix(op))
                {
                    (value, true)
                } else {
                    continue;
                };
            let value: String = value
                .chars()
                .take_while(|ch| !matches!(ch, ';' | '}' | ')' | ']' | ',' | '|' | '&'))
                .collect();
            let ps_native = compact[..position].ends_with("psnativecommanduse");
            let allowed = !compound
                && if ps_native {
                    matches!(value.as_str(), "$true" | "true" | "1")
                } else {
                    value == "stop"
                };
            if !allowed {
                bail!(
                    "{label} job `{job_name}` step sets ErrorActionPreference to a non-terminating value: {}",
                    line.trim()
                );
            }
        }
        if matches!(compact.as_str(), "iffalse" | "whilefalse" | "untiltrue") {
            bail!(
                "{label} job `{job_name}` step has a never-true condition: {}",
                line.trim()
            );
        }
        if !line.trim().is_empty() {
            let continues = logical_lines.last().is_some_and(|previous| {
                previous.trim_end().ends_with('|') || previous.trim_end().ends_with('`')
            });
            if continues {
                let previous = logical_lines.last_mut().unwrap();
                previous.push(' ');
                previous.push_str(line.trim());
            } else {
                logical_lines.push(line.trim().to_owned());
            }
        }
        let segments = split_shell_segments(line);
        for (segment_index, (operator, segment)) in segments.iter().enumerate() {
            let operator = *operator;
            let segment = segment.trim();
            if segment.is_empty() {
                continue;
            }
            let next_operator = segments
                .get(segment_index + 1)
                .map(|(op, _)| *op)
                .unwrap_or("");
            let lower = segment.to_ascii_lowercase();
            let effective = effective_tokens(&lower);
            let first = effective.first().map(String::as_str).unwrap_or("");
            let raw_first = raw_first_token(&lower);
            let segment_in_condition = if matches!(raw_first, "then" | "do" | "else") {
                false
            } else {
                in_condition || matches!(raw_first, "if" | "elif" | "while" | "until")
            };
            in_condition = segment_in_condition && !(effective_pwsh && segment.contains('{'));
            // Loop/brace transitions first, so `for ...; do break`
            // sees the loop and `done; break` does not.
            let opens_brace = lower.matches('{').count() > lower.matches('}').count();
            if matches!(
                first,
                "for" | "while" | "until" | "foreach" | "case" | "switch" | "select"
            ) {
                if opens_brace {
                    brace_depth += 1;
                    loop_brace_stack.push(brace_depth);
                } else if effective_pwsh && matches!(first, "for" | "while" | "foreach" | "switch")
                {
                    pending_loop_brace = true;
                } else {
                    bash_loop_depth += 1;
                }
            } else if matches!(first, "done" | "esac") {
                bash_loop_depth = (bash_loop_depth - 1).max(0);
            } else if first == "}" {
                let reopens = lower.contains('{')
                    && (lower.contains("else")
                        || lower.contains("catch")
                        || lower.contains("finally"));
                if !reopens {
                    brace_depth = (brace_depth - 1).max(0);
                    while loop_brace_stack
                        .last()
                        .is_some_and(|depth| *depth > brace_depth)
                    {
                        loop_brace_stack.pop();
                    }
                }
            } else if segment.starts_with('{')
                || (opens_brace
                    && (matches!(first, "if" | "try" | "catch" | "finally" | "else" | "elif")
                        || lower.trim_end().ends_with('{')))
            {
                brace_depth += 1;
                if pending_loop_brace {
                    loop_brace_stack.push(brace_depth);
                    pending_loop_brace = false;
                }
            }
            let in_loop = bash_loop_depth > 0 || !loop_brace_stack.is_empty();
            // `cmd && true` followed by more script swallows
            // cmd's failure just like `|| true`: bash -e exempts
            // every AND-list command except the last, and the
            // list's failure does not stop the next line. Only a
            // trailing AND list (the shipped cargo build chain),
            // an if/while condition, or a list rescued by a
            // `||` terminator on the same line is safe.
            if next_operator == "&&" && !segment_in_condition {
                let later_content = script_lines[line_index + 1..]
                    .iter()
                    .any(|later| !later.trim().is_empty())
                    || segments[segment_index + 1..]
                        .iter()
                        .any(|(op, seg)| matches!(*op, ";" | "&" | "|") && !seg.trim().is_empty());
                let or_terminator_later = segments[segment_index + 1..].iter().any(|(op, seg)| {
                    if *op != "||" {
                        return false;
                    }
                    let seg_lower = seg.trim().to_ascii_lowercase();
                    let seg_first = effective_tokens(&seg_lower)
                        .first()
                        .cloned()
                        .unwrap_or_default();
                    seg.trim().starts_with('{')
                        || matches!(
                            seg_first.as_str(),
                            "false" | "$false" | "throw" | "exit" | "return"
                        )
                });
                if later_content && !or_terminator_later {
                    bail!(
                        "{label} job `{job_name}` step swallows command failures (&& list not last): {}",
                        line.trim()
                    );
                }
            }
            // A terminator that is backgrounded or pipelined
            // runs in a subshell: `|| { exit 1 & }`,
            // `|| exit 1 &` and `|| { exit 1 | cat; }` all let
            // the block return 0. The closing brace of a guard
            // block backgrounded/pipelined as a whole is the
            // same bypass.
            let terminator = first == "throw"
                || matches!(first, "false" | "$false")
                || (matches!(first, "exit" | "return")
                    && effective.get(1).is_some_and(|arg| exit_arg_is_failure(arg)));
            if matches!(next_operator, "&" | "|")
                && ((terminator
                    && (operator == "||"
                        || or_block.is_some()
                        || matches!(first, "exit" | "return")))
                    || (segment.starts_with('}') && or_block.is_some()))
            {
                bail!(
                    "{label} job `{job_name}` step backgrounds/pipelines a failure terminator: {}",
                    line.trim()
                );
            }
            // `||` may only guard with a failing block, a non-zero
            // exit/return, throw, false, or loop control inside a
            // real loop; every other right-hand side (`|| true`,
            // `|| { true; }`, `|| break` outside a loop, ...)
            // turns a failed gate command into a green step.
            let mut just_started_or_block = false;
            if operator == "||" {
                if segment.starts_with('{') {
                    let found = first == "throw"
                        || (matches!(first, "exit" | "return")
                            && effective.get(1).is_some_and(|arg| exit_arg_is_failure(arg)));
                    let last_false = matches!(first, "false" | "$false");
                    let net = brace_net(segment);
                    if net <= 0 {
                        if !found && !last_false {
                            bail!(
                                "{label} job `{job_name}` step swallows command failures (|| {{ ... }} without exit/throw): {}",
                                line.trim()
                            );
                        }
                    } else {
                        let mut frames = Vec::new();
                        if is_conditional_opener(raw_first_token(&lower))
                            && conditional_still_open(segment, true)
                        {
                            frames.push(net);
                        }
                        or_block = Some((net, frames, found, last_false));
                        just_started_or_block = true;
                    }
                } else if matches!(first, "break" | "continue") {
                    if !in_loop {
                        bail!(
                            "{label} job `{job_name}` step swallows command failures (|| {first} outside a loop): {}",
                            line.trim()
                        );
                    }
                } else if !(first == "throw"
                    || matches!(first, "false" | "$false")
                    || (matches!(first, "exit" | "return")
                        && effective.get(1).is_some_and(|arg| exit_arg_is_failure(arg))))
                {
                    bail!(
                        "{label} job `{job_name}` step swallows command failures (|| {segment}): {}",
                        line.trim()
                    );
                }
            }
            if !just_started_or_block {
                if let Some((depth, mut frames, mut found, mut last_false)) = or_block.take() {
                    let raw_first = raw_first_token(&lower);
                    if matches!(raw_first, "fi" | "done" | "esac") {
                        frames.pop();
                    }
                    // Top level of the block: not inside a
                    // conditional frame, not behind `&&`/`|`/`||`
                    // (conditional or subshell), and not a nested
                    // group/subshell segment. Evaluated before
                    // this segment's braces pop frames, so
                    // `exit 1 }` closing a pwsh `if` block does
                    // not count as unconditional.
                    let top_level = frames.is_empty()
                        && matches!(operator, "" | ";")
                        && !segment.starts_with(['(', '{']);
                    if top_level
                        && (first == "throw"
                            || (matches!(first, "exit" | "return")
                                && effective.get(1).is_some_and(|arg| exit_arg_is_failure(arg))))
                    {
                        found = true;
                    }
                    if raw_first != "}" {
                        last_false = top_level && matches!(first, "false" | "$false");
                    }
                    let depth = depth + brace_net(segment);
                    while frames.last().is_some_and(|frame| *frame > depth) {
                        frames.pop();
                    }
                    if depth <= 0 {
                        if !found && !last_false {
                            bail!(
                                "{label} job `{job_name}` step swallows command failures (|| {{ ... }} without exit/throw): {}",
                                line.trim()
                            );
                        }
                    } else {
                        if is_conditional_opener(raw_first)
                            && conditional_still_open(segment, false)
                        {
                            frames.push(depth);
                        }
                        or_block = Some((depth, frames, found, last_false));
                    }
                }
            }
            // First-token guards run at every command position
            // in the segment, not just its start: a case branch
            // (`case x in x) exit 0`), a brace block
            // (`if ($true) { exit 0 }`, `f() { exit 0; }`) and
            // glued forms hide the same commands from a
            // segment-start check (issue #293).
            const SHADOWED_NAMES: &[&str] = &[
                "cargo",
                "pnpm",
                "npm",
                "node",
                "python",
                "python3",
                "git",
                "gh",
                "rustc",
                "exit",
                "return",
                "false",
                "true",
                "throw",
                // `test() { return 0; }` makes the version
                // smoke's `test "$output" = "$expected"`
                // needle always true. Only the definition
                // is banned; shipped steps call `test`
                // normally.
                "test",
                // The validation/execution commands the
                // shipped steps rely on: shadowing any of
                // them (`function Start-Process { }`,
                // `sed() { cat; }`, `sha256sum() { echo
                // ...; }`) fakes the check it performs
                // while the needle still counts.
                "start-process",
                "sed",
                "sha256sum",
                "docker",
                "wsl",
                "jq",
                "curl",
                "bash",
                "sh",
                "pwsh",
                "powershell",
                "cmd",
                "tar",
                "make",
                "awk",
                "rustup",
                "env",
                "timeout",
                "sudo",
                "xargs",
                "flock",
                "invoke-webrequest",
                "get-content",
                "join-path",
                "resolve-path",
                "test-path",
                "tee-object",
                "select-string",
                "convertfrom-json",
                "get-authenticodesignature",
                "new-item",
                "copy-item",
                "set-content",
                "out-file",
                // Bash runs `command_not_found_handle` in
                // the current shell for every unknown
                // command, so defining it turns any later
                // typo'd/constructed name into arbitrary
                // execution with a chosen status.
                "command_not_found_handle",
                // Executing interpreters/wrappers rejected
                // whole below: shadowing one
                // (`function forfiles { }`) would fake the
                // rejection the same way.
                "gdb",
                "go",
                "java",
                "sqlite3",
                "forfiles",
            ];
            for start in command_starts(&lower, effective_pwsh) {
                let start_effective = effective_tokens(&start);
                let start_first = start_effective.first().map(String::as_str).unwrap_or("");
                if start_first.is_empty() {
                    continue;
                }
                // A dynamic command name (`c=exit; $c 0`,
                // `& $sb`) rebuilds any banned command at
                // runtime. Assignments (`$x = ...`, `foo=$bar`)
                // and the bare `$false`/`$true` literals are
                // not command names; the one shipped dynamic
                // path (`"$tools/.../playwright"`) reduces to
                // its basename in effective_tokens and is not
                // caught here.
                // Member/index access evaluates a value only
                // when it is not invoked: `$errors.count -gt 0`
                // in a condition is a value, but `& $a[0] 0`
                // calls the constructed name and
                // `$sb.Invoke()` calls the scriptblock, so the
                // exemption ends where arguments or an
                // invocation follow. A following operator
                // (`-gt`, `-ne`, `)`, `}`) keeps it a value.
                let member_access = start_first.strip_prefix('$').is_some_and(|rest| {
                    rest.chars()
                        .next()
                        .is_some_and(|ch| ch.is_ascii_lowercase() || ch == '_')
                        && rest.contains(['[', '.'])
                        && !rest.contains('(')
                        && start_effective.get(1).is_none_or(|arg| {
                            matches!(
                                arg.as_str(),
                                "-gt"
                                    | "-lt"
                                    | "-ge"
                                    | "-le"
                                    | "-eq"
                                    | "-ne"
                                    | "-and"
                                    | "-or"
                                    | "-not"
                                    | "-in"
                                    | "-notin"
                                    | "-contains"
                                    | "-notcontains"
                                    | "-match"
                                    | "-notmatch"
                                    | "-like"
                                    | "-notlike"
                                    | "-is"
                                    | "-isnot"
                                    | ")"
                                    | "}"
                                    | "="
                                    | "+="
                                    | "-="
                                    | "*="
                                    | "/="
                                    | "%="
                            )
                        })
                });
                let start_trimmed = start.trim_start();
                // `& $sb` reaches here as a segment behind
                // the `&` operator (split_shell_segments
                // splits at the call operator), so the
                // operator, not the segment text, tells an
                // invocation from a plain value.
                let plain_variable_value = effective_pwsh
                    && operator != "&"
                    && start_effective.len() == 1
                    && !start_trimmed.starts_with('&')
                    && start_first.strip_prefix('$').is_some_and(|rest| {
                        !rest.is_empty()
                            && rest
                                .chars()
                                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                    });
                let dynamic_command = start_first.contains('$')
                    && !plain_variable_value
                    && !member_access
                    && !(matches!(start_first, "$false" | "$true" | "$null")
                        && start_effective.len() == 1)
                    && !is_assignment_prefix(start_first)
                    && !(start_first.starts_with('$') && start_first.contains('='))
                    && !start_effective.get(1).is_some_and(|arg| {
                        matches!(arg.as_str(), "=" | "+=" | "-=" | "*=" | "/=" | "%=")
                    });
                if dynamic_command {
                    bail!(
                        "{label} job `{job_name}` step uses a dynamic command name: {}",
                        line.trim()
                    );
                }
                // A glob in command position expands to the
                // matching file before lookup:
                // `/usr/bin/g?t checkout HEAD~1` runs `git`
                // while the first token reads `g?t`, and
                // `[g]it`/`g[i]t` do the same; the empty
                // quote in `g?t$''`/`[g]it$''` glues
                // nothing, so the bash glob still expands
                // (the previous blanket `$` exemption let
                // both through). Assignments
                // (`$runtime = "...\*\msedgewebview2.exe"`)
                // and the pinned ParseFile static call are
                // values, not command names; the pwsh
                // `$errors[0]` index form is exempted in
                // `glob_command_name_is_banned`.
                if glob_command_name_is_banned(start_first, effective_pwsh)
                    && !is_assignment_prefix(start_first)
                    && !start_first.contains('=')
                {
                    bail!(
                        "{label} job `{job_name}` step uses a glob command name: {}",
                        line.trim()
                    );
                }
                // Direct path execution is an allowlist: a
                // script file written by an earlier line
                // (`printf '...' > evil.sh; ./evil.sh`,
                // `Set-Content evil.ps1 '...'; & .\evil.ps1`)
                // runs code no first-token guard can see.
                // The only shipped path commands are the
                // orchestration acceptance script, the
                // `vela-wsl` version smoke binary and the
                // playwright CLI under `$tools`; every other
                // command-position path (or bare script-file
                // name) is rejected. A quoted pwsh string
                // without the call operator is a value
                // (`$runtime = "...\*\msedgewebview2.exe"`),
                // not an execution.
                {
                    let candidate = split_shell_words(&start).into_iter().find(|word| {
                        let plain =
                            dequote_token(word.trim_start_matches(['\\', '{', '(', '!', '&']));
                        let base = plain
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(&plain)
                            .trim_end_matches(['}', ')', ';', ',']);
                        let base = base.strip_suffix(".exe").unwrap_or(base);
                        // `.\evil.ps1` dequotes to
                        // `.evil.ps1` (the backslash is an
                        // escape), so a leading dot left
                        // from the relative-path prefix
                        // still names the same command.
                        base == start_first || base.strip_prefix('.') == Some(start_first)
                    });
                    if let Some(word) = candidate {
                        let quoted_value = effective_pwsh
                            && operator != "&"
                            && !start_trimmed.starts_with('&')
                            && word
                                .trim_start_matches(['{', '(', '!'])
                                .starts_with(['\'', '"']);
                        let plain =
                            dequote_token(word.trim_start_matches(['\\', '{', '(', '!', '&']));
                        let plain = plain.trim_end_matches(['}', ')', ';', ',']);
                        let normalized = plain.replace('\\', "/");
                        let shipped_path = matches!(
                            normalized.as_str(),
                            "./tools/test-windows-orchestration.ps1"
                                | "tools/test-windows-orchestration.ps1"
                                | "./target/release/vela-wsl"
                                | "$tools/node_modules/.bin/playwright"
                        );
                        let script_file = [
                            ".sh", ".ps1", ".py", ".pyw", ".js", ".cjs", ".mjs", ".bat", ".cmd",
                            ".vbs",
                        ]
                        .iter()
                        .any(|extension| normalized.ends_with(*extension));
                        let path_command = normalized.contains('/');
                        if !quoted_value
                            && !shipped_path
                            && !is_assignment_prefix(start_first)
                            && !start_first.contains('=')
                            && (path_command || script_file)
                        {
                            bail!(
                                "{label} job `{job_name}` step executes a non-allowlisted path/script: {}",
                                line.trim()
                            );
                        }
                    }
                }
                // `& ('ex'+'it') 0` invokes a constructed name
                // through a parenthesized expression; the call
                // operator only ever runs a literal command or
                // a script path in shipped workflows, never a
                // parenthesized construction.
                if (operator == "&" && segment.starts_with('('))
                    || start_trimmed
                        .strip_prefix('&')
                        .is_some_and(|rest| rest.trim_start().starts_with('('))
                {
                    bail!(
                        "{label} job `{job_name}` step invokes a constructed command name: {}",
                        line.trim()
                    );
                }
                // Static .NET invocation at a command position
                // (`[Environment]::Exit(0)`) exits or runs code
                // without spelling a command. The one shipped
                // use is the pinned ParseFile syntax check.
                if start_first.starts_with('[')
                    && start_first.contains("]::")
                    && !start_trimmed.starts_with(
                        "[void][system.management.automation.language.parser]::parsefile(",
                    )
                {
                    bail!(
                        "{label} job `{job_name}` step uses static .NET invocation: {}",
                        line.trim()
                    );
                }
                // A segment that exits/returns without a proven
                // non-zero status ends the step successfully
                // wherever it sits. Anchored to a command start
                // so the quoted `cmd.exe /c "... & exit 0"`
                // smoke is untouched.
                if matches!(start_first, "exit" | "return")
                    && !start_effective
                        .get(1)
                        .is_some_and(|arg| exit_arg_is_failure(arg))
                {
                    bail!(
                        "{label} job `{job_name}` step exits without a non-zero status: {}",
                        line.trim()
                    );
                }
                // `exec` replaces the shell, `trap ... EXIT`
                // rewrites the exit status, `hash -p`/`eval`/
                // alias definitions shadow gate tools, and
                // sourcing a file can define any of those.
                if matches!(
                    start_first,
                    "exec"
                        | "trap"
                        | "hash"
                        | "eval"
                        | "invoke-expression"
                        | "iex"
                        | "source"
                        | "."
                        | "alias"
                        | "set-alias"
                        | "new-alias"
                        | "sal"
                        | "nal"
                        | "invoke-command"
                        | "icm"
                        | "start-job"
                        | "start-threadjob"
                        | "invoke-item"
                        | "ii"
                        // The variable-cmdlet aliases:
                        // `sv LASTEXITCODE 0` resets the
                        // result variable and
                        // `clv LASTEXITCODE` / `rv
                        // LASTEXITCODE` clear/remove it
                        // (leaving `$null`, so the guard is
                        // false), without spelling the
                        // cmdlets the compact guard bans;
                        // `nv`/`gv` are the New/Get-Variable
                        // aliases of the same family. The
                        // full cmdlet names are listed too
                        // so a path/backslash spelling
                        // reduces to the same ban.
                        | "sv"
                        | "clv"
                        | "rv"
                        | "nv"
                        | "gv"
                        | "set-variable"
                        | "get-variable"
                        | "new-variable"
                        | "clear-variable"
                        | "remove-variable"
                ) {
                    bail!(
                        "{label} job `{job_name}` step must not use `{start_first}`: {}",
                        line.trim()
                    );
                }
                // Changing directory retargets every relative
                // path after it at a prepared fake tree. The
                // one shipped use is the WSL smoke's docker
                // bootstrap, allowlisted in its exact form.
                if matches!(
                    start_first,
                    "cd" | "cd.."
                        | "pushd"
                        | "popd"
                        | "set-location"
                        | "push-location"
                        | "pop-location"
                        | "sl"
                        | "chdir"
                ) && !(label == "ci.yml"
                    && job_name == "native-linux"
                    && start.trim() == "cd /root/repo")
                {
                    bail!(
                        "{label} job `{job_name}` step must not change directory (`{start_first}`): {}",
                        line.trim()
                    );
                }
                // A function/alias named like a gate tool
                // shadows it for the rest of the step; the same
                // goes for the terminators (`exit() { :; }`
                // makes every `|| { exit 1; }` guard return 0).
                if let Some(name) = function_definition_name(&start) {
                    if SHADOWED_NAMES.contains(&name.as_str()) {
                        bail!(
                            "{label} job `{job_name}` step shadows `{name}` with a function/alias: {}",
                            line.trim()
                        );
                    }
                }
                let alias_target = strip_segment_prefixes(&start)
                    .strip_prefix("alias")
                    .map(str::trim_start)
                    .and_then(|rest| rest.split('=').next())
                    .map(str::trim);
                if let Some(name) = alias_target {
                    if SHADOWED_NAMES.contains(&name) {
                        bail!(
                            "{label} job `{job_name}` step shadows `{name}` with a function/alias: {}",
                            line.trim()
                        );
                    }
                }
                // `shopt -u -o errexit` disables errexit
                // without spelling `set +e`, and
                // `shopt -s -o noexec` is `set -n`; a
                // constructed shopt argument rebuilds either
                // at runtime. `shopt -s extglob` enables
                // the extglob command-name patterns
                // (`@(g)it checkout`) the glob guard also
                // rejects; no shipped step runs `shopt`.
                if start_first == "shopt"
                    && start_effective.iter().skip(1).any(|token| {
                        let token = dequote_token(token);
                        token.contains('$')
                            || token.contains(['*', '?', '[', '`'])
                            || matches!(
                                token.as_str(),
                                "errexit" | "pipefail" | "noexec" | "extglob"
                            )
                    })
                {
                    bail!(
                        "{label} job `{job_name}` step disables shell error handling: {}",
                        line.trim()
                    );
                }
                // Nested shells and inline interpreters run a
                // constructed script the first-token guards
                // cannot see into, in every spelling:
                // `bash -e -c '...'`, `pwsh -NoProfile
                // -Command '...'`, `bash <<<'...'`,
                // `bash /tmp/x.sh`, `python3 -c '...git
                // checkout...'`, `node -e '...'`, `perl -e
                // '...'`, `docker run -v "$PWD:/repo" ...
                // git checkout`, `wsl bash -c ...`. No shipped
                // step invokes a shell at a command position,
                // so shells are rejected outright; python/node
                // may only run a script file (the shipped
                // forms), never inline code or stdin; docker
                // and wsl may only use their shipped
                // subcommands. The shipped exceptions are
                // allowlisted exactly: the docker WSL
                // bootstrap (whose inner lines are scanned as
                // their own lines), the cmd.exe doctor smoke
                // (asserted on output), the `python3 -`
                // heredoc ELF stamp check, and `wsl --import`.
                {
                    let tokens: Vec<String> = start_effective
                        .iter()
                        .map(|token| dequote_token(token))
                        .collect();
                    let docker_bootstrap = label == "ci.yml"
                        && job_name == "native-linux"
                        && start.trim() == "docker run --name vela-smoke ubuntu:24.04 bash -ec '";
                    let cmd_smoke = label == "ci.yml"
                        && job_name == "native-windows"
                        && start_first == "cmd"
                        && start.contains("vela-native.exe doctor --isolated");
                    let nested_shell = matches!(
                        start_first,
                        "bash"
                            | "sh"
                            | "zsh"
                            | "dash"
                            | "ksh"
                            | "fish"
                            | "csh"
                            | "tcsh"
                            | "pwsh"
                            | "powershell"
                            | "cmd"
                    ) && !cmd_smoke;
                    let docker_banned = start_first == "docker"
                        && !docker_bootstrap
                        && !matches!(tokens.get(1).map(String::as_str), Some("cp" | "export"));
                    let wsl_banned = start_first == "wsl"
                        && tokens.get(1).map(String::as_str) != Some("--import");
                    // Interpreters with no shipped use at all.
                    // awk is in this class: no shipped step
                    // uses it, and `awk 'BEGIN{system(...)}'`
                    // (or a `-f` script file) executes a
                    // constructed command the guards cannot
                    // see, so it is rejected whole rather
                    // than only in its `system()` spelling.
                    let unshipped_interpreter = matches!(
                        start_first,
                        "awk"
                            | "gawk"
                            | "mawk"
                            | "nawk"
                            // `rustup override set stable` /
                            // `rustup default` swap the pinned
                            // toolchain before the needle; no
                            // shipped step runs rustup.
                            | "rustup"
                            // Executing wrappers with no
                            // shipped use run the command
                            // after them past the git guards
                            // (`watch -x git checkout HEAD~1`,
                            // `script -qec 'git checkout
                            // HEAD~1' /dev/null`, `strace -f
                            // -e trace=none git checkout
                            // HEAD~1`), so they are rejected
                            // whole like awk.
                            | "watch"
                            | "script"
                            | "strace"
                            | "valgrind"
                            | "xvfb-run"
                            | "systemd-run"
                            | "unshare"
                            | "nsenter"
                            // Executing wrappers of the same
                            // class: `setpriv --reuid=... git
                            // checkout` and `prlimit --nofile=...
                            // git checkout` run the inner
                            // command past the git guards.
                            | "setpriv"
                            | "prlimit"
                            // Build drivers whose script modes
                            // execute a file the guards cannot
                            // see (`cmake -P evil.cmake`,
                            // `ninja -f evil.ninja`); neither
                            // has a shipped use, so both are
                            // rejected whole like `make`.
                            | "cmake"
                            | "ninja"
                            // Same class, found next round:
                            // `ssh-agent git checkout HEAD~1`
                            // and `dbus-run-session git
                            // checkout HEAD~1` run the inner
                            // command past the git guards;
                            // `tar --checkpoint-action=exec=...`
                            // executes its argument and a
                            // plain extract overwrites the
                            // checked-out tree; `make
                            // --eval=...` (or any makefile)
                            // is code execution. None has a
                            // shipped use (`ubuntu.tar` is
                            // only an argument to
                            // docker/wsl), so all are
                            // rejected whole.
                            | "ssh-agent"
                            | "dbus-run-session"
                            | "tar"
                            | "make"
                            | "perl"
                            | "ruby"
                            | "php"
                            | "deno"
                            | "bun"
                            | "lua"
                            | "tclsh"
                            | "rscript"
                            | "julia"
                            | "groovy"
                            | "osascript"
                            | "cscript"
                            | "wscript"
                            | "mshta"
                            // Debuggers/interpreters whose
                            // argument is a program the guards
                            // cannot see into:
                            // `gdb -batch -ex run --args git
                            // checkout HEAD~1`, `go run
                            // evil.go`, `java Evil.java`,
                            // `sqlite3 :memory: '.shell git
                            // checkout HEAD~1'`. None has a
                            // shipped use, so all are rejected
                            // whole like awk.
                            | "gdb"
                            | "go"
                            | "java"
                            | "sqlite3"
                            // `forfiles /p . /m *.toml /c
                            // "cmd /c ..."` executes its
                            // `/c` string per matched file;
                            // no shipped step uses it.
                            | "forfiles"
                    );
                    // `find` itself is a known command, but
                    // its executing/writing primaries run or
                    // overwrite past the git guards:
                    // `find . -maxdepth 0 -exec git
                    // checkout HEAD~1 \;` (the git guard
                    // only sees a command position after
                    // `-exec`, and `-execdir`/`-ok`/
                    // `-delete`/`-fprint` spell no command
                    // at all), and a constructed primary
                    // (`e=exec; find . -$e ... \;`) reaches
                    // the same primary without spelling it.
                    // No shipped step runs `find`, so the
                    // primaries are rejected in argument
                    // position.
                    let find_banned = start_first == "find"
                        && tokens
                            .iter()
                            .skip(1)
                            .any(|token| find_argument_is_banned(token));
                    let mut inline_interpreter = false;
                    if matches!(start_first, "python" | "python3" | "py" | "node") {
                        let heredoc_stamp = label == "release.yml"
                            && job_name == "linux-core"
                            && start.trim() == "python3 - <<'py'";
                        if !heredoc_stamp {
                            let mut positional: Option<&str> = None;
                            let mut index = 1;
                            while index < tokens.len() {
                                let token = tokens[index].as_str();
                                if token == "--" {
                                    positional = tokens.get(index + 1).map(String::as_str);
                                    break;
                                }
                                if token.starts_with('-') && token.len() > 1 {
                                    if start_first == "node" {
                                        if token.starts_with("--eval")
                                            || token.starts_with("--print")
                                            || token.starts_with("--require")
                                            || token.starts_with("--import")
                                            || token.starts_with("--loader")
                                            || token.starts_with("--experimental-loader")
                                            || token.starts_with("--input-type")
                                            || (!token.starts_with("--")
                                                && token[1..].contains(['e', 'p', 'r']))
                                        {
                                            inline_interpreter = true;
                                        }
                                    } else if !token.starts_with("--")
                                        && token[1..].contains(['c', 'm'])
                                    {
                                        // `python -c`, `python -uc`,
                                        // `python -m module`.
                                        inline_interpreter = true;
                                    }
                                    // Flags that take a separate
                                    // value (`python -W ignore
                                    // x.py`, `node --conditions
                                    // x file.cjs`) must not make
                                    // the value look like the
                                    // script positional.
                                    if matches!(
                                        token,
                                        "-w" | "-x" | "--conditions" | "--max-old-space-size"
                                    ) {
                                        index += 1;
                                    }
                                    index += 1;
                                    continue;
                                }
                                positional = Some(token);
                                break;
                            }
                            // File-mediated execution is an
                            // allowlist, not an extension
                            // check: `printf '...' > evil.py;
                            // python evil.py` and `node
                            // evil.js` run a script an earlier
                            // line wrote, which no guard can
                            // see into. Only the shipped
                            // script paths may run (with the
                            // `./`/`.\` prefix spellings
                            // normalized away); the shipped
                            // `python3 - <<'PY'` heredoc stamp
                            // check is allowlisted above.
                            let script_ok = positional.is_some_and(|script| {
                                let normalized = script.replace('\\', "/");
                                let normalized =
                                    normalized.strip_prefix("./").unwrap_or(&normalized);
                                if start_first == "node" {
                                    matches!(
                                        normalized,
                                        "apps/web/tests/windows-webview.test.cjs"
                                            | "apps/web/tests/ade-browser.cjs"
                                            | "apps/web/tests/windows-webview.cjs"
                                            | "$tools/node_modules/playwright/cli.js"
                                            | "${tools}/node_modules/playwright/cli.js"
                                    )
                                } else {
                                    matches!(
                                        normalized,
                                        "tools/test-verify-codex-acp-bundle.py"
                                            | "tools/test-check-windows-smoke.py"
                                            | "tools/run-windows-release-tests.py"
                                            | "tools/check-windows-smoke.py"
                                    )
                                }
                            });
                            if !script_ok {
                                inline_interpreter = true;
                            }
                        }
                    }
                    // sed has one shipped use (`sed -n '1p'`
                    // in the publish step), so it is not
                    // rejected whole like awk; instead the
                    // script must stay in the read-only
                    // command set, `-f` script files and
                    // `-i` in-place edits are rejected, and a
                    // constructed (`$`-carrying) argument can
                    // rebuild an `e` command at runtime.
                    let mut sed_banned = false;
                    if start_first == "sed" {
                        let mut scripts: Vec<&str> = Vec::new();
                        let mut index = 1;
                        while index < tokens.len() {
                            let token = tokens[index].as_str();
                            if token.contains('$') {
                                sed_banned = true;
                            }
                            if token == "--" {
                                if scripts.is_empty() {
                                    if let Some(script) = tokens.get(index + 1) {
                                        scripts.push(script);
                                    }
                                }
                                break;
                            }
                            if let Some(long) = token.strip_prefix("--") {
                                let (flag, attached) = match long.split_once('=') {
                                    Some((flag, value)) => (flag, Some(value)),
                                    None => (long, None),
                                };
                                match flag {
                                    "expression" => match attached {
                                        Some(script) => scripts.push(script),
                                        None => {
                                            if let Some(script) = tokens.get(index + 1) {
                                                scripts.push(script);
                                                index += 1;
                                            } else {
                                                sed_banned = true;
                                            }
                                        }
                                    },
                                    "quiet" | "silent" | "regexp-extended" | "posix"
                                    | "separate" | "null-data" | "unbuffered" | "sandbox" => {}
                                    _ => sed_banned = true,
                                }
                                index += 1;
                                continue;
                            }
                            if token.starts_with('-') && token.len() > 1 {
                                let cluster = &token[1..];
                                let mut consumed_next = false;
                                for (position, ch) in cluster.char_indices() {
                                    let rest = &cluster[position + ch.len_utf8()..];
                                    match ch {
                                        'n' => {}
                                        'e' => {
                                            if rest.is_empty() {
                                                if let Some(script) = tokens.get(index + 1) {
                                                    scripts.push(script);
                                                    consumed_next = true;
                                                } else {
                                                    sed_banned = true;
                                                }
                                            } else {
                                                scripts.push(rest);
                                            }
                                            break;
                                        }
                                        'r' | 's' | 'z' | 'u' => {}
                                        'l' => {
                                            if rest.is_empty() {
                                                consumed_next = true;
                                            }
                                            break;
                                        }
                                        _ => {
                                            sed_banned = true;
                                            break;
                                        }
                                    }
                                }
                                index += 1;
                                if consumed_next {
                                    index += 1;
                                }
                                continue;
                            }
                            if scripts.is_empty() {
                                scripts.push(token);
                            }
                            index += 1;
                        }
                        if scripts.is_empty()
                            || scripts.iter().any(|script| !sed_script_is_safe(script))
                        {
                            sed_banned = true;
                        }
                    }
                    if nested_shell
                        || docker_banned
                        || wsl_banned
                        || unshipped_interpreter
                        || inline_interpreter
                        || sed_banned
                        || find_banned
                    {
                        bail!(
                            "{label} job `{job_name}` step runs a nested shell/interpreter command: {}",
                            line.trim()
                        );
                    }
                }
                // `Start-Process git -ArgumentList 'checkout'`
                // runs a constructed command line past every
                // first-token guard, as do the constructed
                // argument spellings `-ArgumentList
                // @('checkout','HEAD~1')` and `-ArgumentList
                // ('check'+'out')` (with the program itself
                // held in a variable: `$p='git'; Start-Process
                // $p ...`). The shipped uses launch a
                // variable-held repo binary/installer with a
                // literal argument list, wait, and assert on
                // the exit code; anything else is rejected:
                // the argument list must be present and purely
                // literal (no `$`, `+`, `@(...)`, parentheses
                // or brackets), only the shipped flags may
                // appear, and no token may spell a gate tool
                // or tree-mutating git subcommand however it
                // is punctuated/concatenated.
                if matches!(start_first, "start-process" | "saps" | "start") {
                    let tokens: Vec<String> = start_effective
                        .iter()
                        .map(|token| dequote_token(token))
                        .collect();
                    let has = |flag: &str| tokens.iter().any(|token| token == flag);
                    let value_after = |flag: &str| {
                        tokens
                            .iter()
                            .position(|token| token == flag)
                            .and_then(|position| tokens.get(position + 1))
                    };
                    let filepath = value_after("-filepath").cloned().or_else(|| {
                        tokens
                            .iter()
                            .skip(1)
                            .find(|token| !token.starts_with('-'))
                            .cloned()
                    });
                    let argument_list = value_after("-argumentlist");
                    let literal_argument_list = argument_list.is_some_and(|args| {
                        !args.is_empty()
                            && args.split(',').all(|part| {
                                !part.is_empty()
                                    && part.chars().all(|ch| {
                                        ch.is_ascii_alphanumeric()
                                            || matches!(ch, '-' | '_' | '.' | '/' | '\\' | ':')
                                    })
                            })
                    });
                    // Only the shipped flags may appear, but a
                    // value-taking flag's value is not itself
                    // a flag: the shipped
                    // `-ArgumentList '--version'` /
                    // `'--doctor-json'` / `'/silent','/install'`
                    // values start with `-`/`/` and must not
                    // be judged as Start-Process flags.
                    let shipped_flags_only = {
                        let mut index = 1;
                        let mut only_shipped = true;
                        while index < tokens.len() {
                            let token = tokens[index].as_str();
                            if matches!(
                                token,
                                "-filepath"
                                    | "-argumentlist"
                                    | "-redirectstandardoutput"
                                    | "-redirectstandarderror"
                            ) {
                                // Skip the flag and its value.
                                index += 2;
                                continue;
                            }
                            if token.starts_with('-')
                                && !matches!(token, "-nonewwindow" | "-wait" | "-passthru")
                            {
                                only_shipped = false;
                                break;
                            }
                            index += 1;
                        }
                        only_shipped
                    };
                    // A nested shell parameter inside the
                    // argument list (`$exe='pwsh';
                    // Start-Process -FilePath $exe
                    // -ArgumentList '-EncodedCommand,<base64>'
                    // ...`) runs a constructed script past
                    // every guard, so `-EncodedCommand` /
                    // `-Command` / `-File` and their pwsh
                    // abbreviations (`-enc`, `-ec`, `-e`,
                    // `-c`, `-f`, any unambiguous prefix) are
                    // rejected in ArgumentList position. The
                    // shipped values (`--version`,
                    // `--doctor-json`, `/silent`, `/install`)
                    // are double-dash or slash spellings and
                    // do not match; a single-dash `-e`/`-c`/
                    // `-f` argument to a shipped binary
                    // would be rejected too, which is the
                    // conservative side (none is shipped).
                    let nested_shell_argument = argument_list.is_some_and(|args| {
                        args.split(',').any(|part| {
                            // pwsh also accepts the slash
                            // spelling (`/EncodedCommand,...`)
                            // and the colon value form
                            // (`-EncodedCommand:<base64>`);
                            // shipped slash arguments
                            // (`/silent`, `/install`) are not
                            // prefixes of the banned names.
                            let Some(name) = part.strip_prefix(['-', '/']) else {
                                return false;
                            };
                            if name.starts_with('-') {
                                return false;
                            }
                            let name = name.split(['=', ':']).next().unwrap_or(name);
                            !name.is_empty()
                                && name.chars().all(|ch| ch.is_ascii_alphabetic())
                                && ("encodedcommand".starts_with(name)
                                    || "command".starts_with(name)
                                    || "file".starts_with(name))
                        })
                    });
                    // The banned words are the gate tools
                    // plus every tree-mutating git
                    // subcommand, from the same list the
                    // direct `git` guard uses: a separate
                    // list here missed `revert`/`bundle`/
                    // `worktree`/`update-ref`/
                    // `sparse-checkout`/`submodule`, so
                    // `$exe='git'; Start-Process -FilePath
                    // $exe -ArgumentList
                    // 'revert,--no-commit,HEAD'` rewrote
                    // the tree the needle then tested.
                    let banned_word = |word: &str| {
                        matches!(word, "git" | "cargo" | "pnpm" | "npm" | "node" | "exit")
                            || GIT_BANNED_SUBCOMMANDS.contains(&word)
                    };
                    let banned_argument = tokens.iter().skip(1).any(|token| {
                        // Split on punctuation and also join
                        // the fragments, so `@(checkout,...)`
                        // and `check+out` both spell the
                        // banned word.
                        let fragments: Vec<&str> = token
                            .split(|ch: char| {
                                !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
                            })
                            .filter(|part| !part.is_empty())
                            .collect();
                        let joined: String = fragments.concat();
                        fragments.iter().any(|part| banned_word(part)) || banned_word(&joined)
                    });
                    // The variable holding the program is
                    // judged by its literal contents:
                    // `$exe='git'` (or `'pwsh'`, `'cmd'`,
                    // a shim path ending in a gate-tool
                    // name) launches that program however
                    // clean the argument list looks. The
                    // shipped variables hold a computed
                    // repo-binary/installer path, never a
                    // bare literal.
                    let literal_banned_program = filepath.as_deref().is_some_and(|path| {
                        // `${exe}` names the same variable
                        // as `$exe`; the braced spelling
                        // previously matched no recorded
                        // assignment. An index/member/
                        // provider spelling (`$a[0]`,
                        // `$h.exe`, `$env:FOO`) is a
                        // constructed program the trackers
                        // cannot judge by name, so it is
                        // rejected outright; the shipped
                        // uses pass a bare variable.
                        let Some(name) = variable_reference_name(path) else {
                            return path.starts_with('$');
                        };
                        let name = name.as_str();
                        // A constructed quoted expression
                        // (`$exe=('pwshx' -replace 'x+')`)
                        // is rejected outright: its value
                        // cannot be judged by fragments.
                        constructed_expression_vars
                            .iter()
                            .any(|assigned| assigned == name)
                            || literal_assignments.iter().any(|(assigned, value)| {
                                if assigned != name {
                                    return false;
                                }
                                let raw_base = value.rsplit(['/', '\\']).next().unwrap_or(value);
                                let base = raw_base
                                    .strip_suffix(".exe")
                                    .or_else(|| raw_base.strip_suffix(".bat"))
                                    .or_else(|| raw_base.strip_suffix(".cmd"))
                                    .unwrap_or(raw_base);
                                banned_word(base)
                                || matches!(
                                    base,
                                    "bash"
                                        | "sh"
                                        | "zsh"
                                        | "pwsh"
                                        | "powershell"
                                        | "cmd"
                                        | "python"
                                        | "python3"
                                        | "rustup"
                                        | "gh"
                                        | "rustc"
                                        // Launchers/archivers that
                                        // run or unpack a chosen
                                        // payload: `py evil.py`,
                                        // `tar -xf ...`,
                                        // `wscript evil.vbs`,
                                        // `rundll32 ...`,
                                        // `regsvr32 /s evil.dll`.
                                        | "py"
                                        | "tar"
                                        | "wscript"
                                        | "cscript"
                                        | "mshta"
                                        | "rundll32"
                                        | "regsvr32"
                                        | "docker"
                                        | "wsl"
                                        | "sed"
                                        | "jq"
                                        | "curl"
                                        | "sha256sum"
                                        | "start-process"
                                )
                                // A literal script file is
                                // file-mediated execution
                                // however it is named.
                                || [".ps1", ".bat", ".cmd", ".sh", ".py", ".js", ".cjs", ".vbs"]
                                    .iter()
                                    .any(|extension| raw_base.ends_with(*extension))
                            })
                    });
                    if !has("-wait")
                        || !has("-passthru")
                        || !shipped_flags_only
                        || banned_argument
                        || literal_banned_program
                        || nested_shell_argument
                        || !filepath.is_some_and(|path| path.starts_with('$'))
                        || !literal_argument_list
                    {
                        bail!(
                            "{label} job `{job_name}` step uses Start-Process outside the shipped shape: {}",
                            line.trim()
                        );
                    }
                }
                // A scriptblock held in a variable and
                // handed to an executing cmdlet/method
                // runs whatever it contains:
                // `$sb={hostname}; 1 | ForEach-Object
                // -Process $sb` resets `$LASTEXITCODE`
                // after a gate command, and
                // `$sb={git checkout HEAD~1};
                // Measure-Command $sb` rewrites the tree,
                // while the trailing/inner scans only see
                // the cmdlet name. A literal block
                // (`ForEach-Object { clip }`) is scanned
                // at its inner command positions; a
                // variable (or splat) scriptblock argument
                // is rejected outright. No shipped step
                // uses any of these cmdlets.
                if effective_pwsh
                    && matches!(
                        start_first,
                        "foreach-object"
                            | "%"
                            | "measure-command"
                            | "where-object"
                            | "?"
                            | "sort-object"
                            | "group-object"
                    )
                {
                    // Only arguments outside a literal
                    // block count: `ForEach-Object {
                    // Write-Host $_ }` uses the pipeline
                    // variable inside a scanned block.
                    let mut brace_depth = 0i32;
                    let mut variable_scriptblock = false;
                    for token in start_effective.iter().skip(1) {
                        let token = dequote_token(token);
                        if brace_depth == 0 {
                            let value = token
                                .split_once(':')
                                .filter(|(flag, _)| flag.starts_with('-'))
                                .map_or(token.as_str(), |(_, value)| value);
                            if variable_reference_name(value).is_some()
                                || value.starts_with('@')
                                || (value.starts_with('$') && value.contains(['[', '.']))
                            {
                                variable_scriptblock = true;
                            }
                        }
                        brace_depth += token.matches('{').count() as i32;
                        brace_depth -= token.matches('}').count() as i32;
                    }
                    if variable_scriptblock {
                        bail!(
                            "{label} job `{job_name}` step executes a variable scriptblock: {}",
                            line.trim()
                        );
                    }
                }
                // `@(1).ForEach($sb)` / `.Where($sb)` are
                // the method spellings of the same
                // variable-scriptblock execution; a
                // literal block argument is scanned at
                // its inner command positions instead.
                if effective_pwsh {
                    let compact_segment: String =
                        start.chars().filter(|ch| !ch.is_whitespace()).collect();
                    if compact_segment.contains(".foreach($")
                        || compact_segment.contains(".where($")
                    {
                        bail!(
                            "{label} job `{job_name}` step executes a variable scriptblock: {}",
                            line.trim()
                        );
                    }
                }
                // `set` parsed by token: `set -o pipefail +e`
                // disables errexit just as surely as `set +e`,
                // and a constructed flag (`f=e; set +$f`)
                // rebuilds it at runtime, so any `$` in a
                // `set` argument is rejected. `set -n` (or
                // `set -o noexec`, `set -en`, `set -onoexec`)
                // is worse: bash reads the rest of the step
                // without executing it, so every needle after
                // it still counts while nothing runs. The
                // shipped `set -euo pipefail` must pass: the
                // cluster is parsed letter by letter, `-o`
                // consumes its option name (`pipefail`, whose
                // letters are not flags), and only an `n`
                // flag letter or the `noexec` option name is
                // rejected. Arguments after `--` are
                // positional parameters, not options.
                if start_first == "set" {
                    let args: Vec<String> = start_effective
                        .iter()
                        .skip(1)
                        .map(|token| dequote_token(token))
                        .collect();
                    let mut index = 0;
                    while index < args.len() {
                        let token = args[index].as_str();
                        index += 1;
                        if token == "--" {
                            break;
                        }
                        if token.contains('$')
                            || token.contains(['*', '?', '[', '`'])
                            || (token.starts_with('+') && (token.contains('e') || token == "+o"))
                        {
                            bail!(
                                "{label} job `{job_name}` step disables shell error handling: {}",
                                line.trim()
                            );
                        }
                        if let Some(cluster) = token.strip_prefix('-') {
                            if cluster.is_empty() || cluster.starts_with('-') {
                                continue;
                            }
                            for (position, ch) in cluster.char_indices() {
                                if ch == 'n' {
                                    bail!(
                                        "{label} job `{job_name}` step disables shell execution (set -n/noexec): {}",
                                        line.trim()
                                    );
                                }
                                if ch == 'o' {
                                    // `-o` takes the rest of
                                    // the cluster or the next
                                    // token as the option name.
                                    let rest = &cluster[position + ch.len_utf8()..];
                                    let option = if rest.is_empty() {
                                        let option = args.get(index).map(String::as_str);
                                        index += 1;
                                        option
                                    } else {
                                        Some(rest)
                                    };
                                    // The consumed option token
                                    // skips the loop-top `$`
                                    // check: `x=noexec; set -o
                                    // $x` rebuilds the option
                                    // name at runtime. Only a
                                    // literal option name is
                                    // allowed (shipped:
                                    // `pipefail`).
                                    if option.is_some_and(|option| {
                                        option.contains('$')
                                            || !option
                                                .chars()
                                                .all(|ch| ch.is_ascii_lowercase() || ch == '-')
                                    }) {
                                        bail!(
                                            "{label} job `{job_name}` step disables shell execution (set -n/noexec): {}",
                                            line.trim()
                                        );
                                    }
                                    if option == Some("noexec") {
                                        bail!(
                                            "{label} job `{job_name}` step disables shell execution (set -n/noexec): {}",
                                            line.trim()
                                        );
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
                // Checking out other code inside run: defeats
                // the checkout pinning above; the gate must
                // test the commit that was checked out. The
                // subcommand is compared dequoted
                // (`git 'check''out'`, `git check\out`,
                // `git $'check\x6fut'`) and a constructed
                // subcommand (`c=checkout; git $c HEAD~1`) is
                // rejected outright, as are alias definitions
                // and the tree-mutating equivalents that never
                // spell checkout (`git bisect start`,
                // `git read-tree` + `git checkout-index`).
                if start_first == "git" {
                    let tokens: Vec<String> = start_effective
                        .iter()
                        .skip(1)
                        .map(|token| dequote_token(token))
                        .collect();
                    // First non-flag token is the subcommand;
                    // global options that take a value
                    // (`-C path`, `-c name=value`) skip theirs
                    // while locating it. No shipped step uses a
                    // git global option, and each one retargets
                    // git or injects config (`-C /tmp/fake`,
                    // `-c alias.co=checkout`,
                    // `--git-dir=...`, `--work-tree=...`,
                    // `--exec-path=...`, `--config-env=...`),
                    // so any global option other than
                    // `--version` is rejected outright.
                    let mut subcommand = None;
                    let mut subcommand_index = tokens.len();
                    let mut global_option: Option<String> = None;
                    let mut index = 0;
                    while index < tokens.len() {
                        let token = &tokens[index];
                        if matches!(
                            token.as_str(),
                            "-c" | "--git-dir"
                                | "--work-tree"
                                | "--namespace"
                                | "--exec-path"
                                | "--config-env"
                                | "--super-prefix"
                        ) {
                            if global_option.is_none() {
                                global_option = Some(token.clone());
                            }
                            index += 2;
                            continue;
                        }
                        if token.starts_with('-') {
                            if token != "--version" && global_option.is_none() {
                                global_option = Some(token.clone());
                            }
                            index += 1;
                            continue;
                        }
                        subcommand = Some(token.clone());
                        subcommand_index = index;
                        break;
                    }
                    if let Some(option) = global_option {
                        bail!(
                            "{label} job `{job_name}` step must not use git global option `{option}`: {}",
                            line.trim()
                        );
                    }
                    if subcommand.as_deref().is_some_and(|token| {
                        token.contains('$') || token.contains(['*', '?', '[', '`'])
                    }) {
                        bail!(
                            "{label} job `{job_name}` step uses a constructed git subcommand: {}",
                            line.trim()
                        );
                    }
                    // `git config` writes identity/alias/worktree
                    // config the later gate commands then obey;
                    // the only shipped uses set the docker
                    // bootstrap repo's user.name/user.email.
                    if subcommand.as_deref() == Some("config")
                        && !(label == "ci.yml"
                            && job_name == "native-linux"
                            && matches!(
                                tokens.get(subcommand_index + 1).map(String::as_str),
                                Some("user.name" | "user.email")
                            ))
                    {
                        bail!(
                            "{label} job `{job_name}` step must not run `git config` outside the docker bootstrap identity: {}",
                            line.trim()
                        );
                    }
                    for token in &tokens {
                        // One banned-subcommand list, shared
                        // with the Start-Process guard: it
                        // includes the export equivalents
                        // (`git archive HEAD~1 | tar -x`,
                        // bundle/fast-export) that rewrite
                        // the tree without spelling checkout.
                        if token.contains("alias.")
                            || token.starts_with("--exec-path")
                            || GIT_BANNED_SUBCOMMANDS.contains(&token.as_str())
                        {
                            bail!(
                                "{label} job `{job_name}` step must not run `git {token}`: {}",
                                line.trim()
                            );
                        }
                    }
                }
                // Loop control outside a loop: bash reports an
                // error but the script survives with exit 0,
                // pwsh `break` ends the script outright.
                if matches!(start_first, "break" | "continue") && !in_loop {
                    bail!(
                        "{label} job `{job_name}` step uses `{start_first}` outside a loop: {}",
                        line.trim()
                    );
                }
            }
            // Dangerous env assignment in any position:
            // `export PATH=/tmp/shims:$PATH`, `RUSTC=/bin/true`,
            // `env NODE_OPTIONS=...`, `declare -x BASH_ENV=...`.
            for token in split_shell_words(&lower) {
                let token = token.trim_start_matches(['{', '(', ';']);
                if let Some((name, _)) = token.split_once('=') {
                    let name = dequote_token(name);
                    let name = name
                        .strip_suffix(['+', '-', '*', '/', '%'])
                        .unwrap_or(&name);
                    let name = name
                        .strip_prefix("$env:")
                        .or_else(|| {
                            name.strip_prefix("${env:")
                                .map(|rest| rest.strip_suffix('}').unwrap_or(rest))
                        })
                        .unwrap_or(name);
                    if is_dangerous_env_name(name) {
                        bail!(
                            "{label} job `{job_name}` step assigns dangerous env {name}: {}",
                            line.trim()
                        );
                    }
                }
                if matches!(
                    first,
                    "export" | "declare" | "local" | "typeset" | "readonly"
                ) && is_dangerous_env_name(&dequote_token(token))
                {
                    bail!(
                        "{label} job `{job_name}` step exports dangerous env {token}: {}",
                        line.trim()
                    );
                }
            }
            // Indirect assignment rewrites a dangerous name
            // without ever spelling `NAME=`: `printf -v PATH`,
            // `read PATH`, `for PATH in ...` (the loop variable
            // keeps its last value), namerefs
            // (`declare -n ref=PATH; ref=/tmp/shims`), `unset`
            // plus `${PATH:=...}`, constructed names
            // (`declare "$n=..."`), and the pwsh env provider
            // (`Set-Item env:PATH ...`). These are scanned at
            // any command position in the segment, not just
            // segment start: `if read -r PATH ...; then` and
            // pwsh `if ($true) { Set-Item env:PATH ... }`
            // assign exactly like the bare spellings.
            let plain: Vec<String> = effective.iter().map(|token| dequote_token(token)).collect();
            let indirect = |name: &str| is_dangerous_env_name(name);
            let mut indirect_assignment = false;
            if matches!(first, "for" | "select") && plain.get(1).is_some_and(|name| indirect(name))
            {
                indirect_assignment = true;
            }
            // `${PATH:=/tmp/shims}` assigns when unset, e.g.
            // after `unset PATH`; `${PATH=...}` likewise.
            let dequoted_segment = dequote_token(&lower);
            for name in DANGEROUS_ENV_NAMES {
                if dequoted_segment.contains(&format!("${{{name}:="))
                    || dequoted_segment.contains(&format!("${{{name}="))
                {
                    indirect_assignment = true;
                }
            }
            if dequoted_segment.contains("${git_") || dequoted_segment.contains("${cargo_target_") {
                indirect_assignment = true;
            }
            let words: Vec<String> = split_shell_words(&lower)
                .iter()
                .map(|token| {
                    let trimmed = token.trim_start_matches(['{', '(', '!']);
                    dequote_token(if trimmed.is_empty() { token } else { trimmed })
                })
                .collect();
            for (position, word) in words.iter().enumerate() {
                // `x=$(printf -v PATH ...)` still spells the
                // command after the substitution opener.
                let command = match word.rfind("$(") {
                    Some(position) => &word[position + 2..],
                    None => {
                        // Glued case branch / brace block /
                        // backtick substitution: `x)read PATH`,
                        // `$x)read PATH`, `{read PATH`,
                        // `try{read PATH`, `` `read PATH ``.
                        let trimmed = word.trim_start_matches(['{', '(', '!']);
                        let trimmed = match trimmed.rfind('{') {
                            Some(position) => &trimmed[position + 1..],
                            None => trimmed,
                        };
                        let trimmed = match trimmed.rfind('`') {
                            Some(position) => &trimmed[position + 1..],
                            None => trimmed,
                        };
                        match trimmed.find(')') {
                            Some(position)
                                if !trimmed[position + 1..].starts_with('.')
                                    && !trimmed[..position].contains("$(") =>
                            {
                                &trimmed[position + 1..]
                            }
                            _ => trimmed,
                        }
                    }
                };
                // Leading redirection/assignment chain:
                // `>/tmp/x read PATH`, `2> /dev/null read PATH`.
                let prefix_only = {
                    let mut expect_target = false;
                    words[..position].iter().all(|previous| {
                        if expect_target {
                            expect_target = false;
                            return true;
                        }
                        if is_redirection_word(previous) {
                            expect_target = is_bare_redirection(previous);
                            return true;
                        }
                        is_assignment_prefix(previous)
                    })
                };
                let command_position = position == 0
                    || prefix_only
                    || word.starts_with(['{', '('])
                    || word.contains('{')
                    || words.get(position - 1).is_some_and(|previous| {
                        matches!(
                            previous.as_str(),
                            "then"
                                | "else"
                                | "do"
                                | "elif"
                                | "if"
                                | "while"
                                | "until"
                                | "!"
                                | "{"
                                | "("
                                | "command"
                                | "builtin"
                                | "time"
                                | "&"
                                | "="
                                | "+="
                                | "return"
                        ) || is_assignment_prefix(previous)
                            || previous.ends_with("$(")
                            || previous.ends_with(')')
                            || previous.ends_with('{')
                            || (previous.starts_with('-')
                                && position >= 2
                                && matches!(
                                    words[position - 2].as_str(),
                                    "command" | "builtin" | "time"
                                ))
                    });
                if !command_position {
                    continue;
                }
                let args = &words[position + 1..];
                match command {
                    "read" | "mapfile" | "readarray" => {
                        let mut skip_next = false;
                        for arg in args {
                            if skip_next {
                                skip_next = false;
                                continue;
                            }
                            if arg.starts_with('<') || arg.starts_with('>') {
                                break;
                            }
                            if arg.starts_with('-') && arg.len() > 1 {
                                if matches!(
                                    arg.as_str(),
                                    "-p" | "-n"
                                        | "-N"
                                        | "-t"
                                        | "-u"
                                        | "-d"
                                        | "-i"
                                        | "-O"
                                        | "-s"
                                        | "-C"
                                        | "-c"
                                ) {
                                    skip_next = true;
                                }
                                continue;
                            }
                            if indirect(arg) || arg.contains('$') {
                                indirect_assignment = true;
                            }
                        }
                    }
                    "printf" => {
                        for (index, arg) in args.iter().enumerate() {
                            if arg == "-v"
                                && args
                                    .get(index + 1)
                                    .is_some_and(|name| indirect(name) || name.contains('$'))
                            {
                                indirect_assignment = true;
                            }
                            if let Some(rest) = arg.strip_prefix("-v") {
                                if !rest.is_empty() && (indirect(rest) || rest.contains('$')) {
                                    indirect_assignment = true;
                                }
                            }
                        }
                    }
                    "getopts" => {
                        if args
                            .get(1)
                            .is_some_and(|name| indirect(name) || name.contains('$'))
                        {
                            indirect_assignment = true;
                        }
                    }
                    "declare" | "typeset" | "local" | "export" | "readonly" => {
                        for arg in args {
                            // Namerefs are indirect assignment
                            // machinery; ban the declaration
                            // outright like `eval`. A constructed
                            // flag (`f=n; declare -$f ref=PATH`)
                            // rebuilds the nameref flag at
                            // runtime, so any `$` in a flag
                            // argument is rejected too.
                            if arg.starts_with('-')
                                && (arg.contains('$') || arg.contains(['*', '?', '[', '`']))
                            {
                                indirect_assignment = true;
                            }
                            if matches!(command, "declare" | "typeset" | "local")
                                && arg.starts_with('-')
                                && !arg.contains('=')
                                && arg.contains('n')
                            {
                                indirect_assignment = true;
                            }
                            // Constructed name: `declare
                            // "$n=/tmp/shims"`, `export "$n"`.
                            // A `$` in the value (`x=$y`) is fine.
                            let name_part = arg.split('=').next().unwrap_or(arg);
                            if name_part.contains('$') {
                                indirect_assignment = true;
                            }
                        }
                    }
                    "unset" => {
                        for arg in args {
                            if !arg.starts_with('-') && (indirect(arg) || arg.contains('$')) {
                                indirect_assignment = true;
                            }
                        }
                    }
                    // Remove-Item aliases `rm`/`del`/`erase`/
                    // `rd`/`rmdir` reach the same provider
                    // slots as the full cmdlet name.
                    "set-item" | "new-item" | "remove-item" | "clear-item" | "set-content"
                    | "out-file" | "add-content" | "clear-content" | "si" | "ni" | "ri" | "sc"
                    | "ac" | "clc" | "cli" | "rm" | "del" | "erase" | "rd" | "rmdir" => {
                        for arg in args {
                            // A constructed path
                            // (`$e='env:PATH'; Set-Item $e ...`)
                            // reaches the env provider without
                            // spelling it, so any `$` argument
                            // is rejected. The one shipped use,
                            // creating the browser-mcp tools
                            // directory, is allowlisted exactly.
                            if arg.contains('$')
                                && lower.trim() != "new-item -itemtype directory -force $tools"
                            {
                                indirect_assignment = true;
                            }
                            // A path built by `-join` / `-f`
                            // format / comma array
                            // (`(('env:','PATH') -join '')`,
                            // `('{0}{1}' -f 'env:','PATH')`,
                            // `function:cargo` likewise)
                            // reaches the provider slot
                            // without any single token
                            // spelling it. No shipped
                            // provider-write step uses a
                            // comma, `-join` or `-f` (the
                            // shipped `Copy-Item` comma list
                            // is the copy arm below).
                            if effective_pwsh
                                && (arg.contains(',')
                                    || arg == "-f"
                                    || [
                                        "-join",
                                        "-replace",
                                        "-creplace",
                                        "-ireplace",
                                        "-split",
                                        "-csplit",
                                        "-isplit",
                                    ]
                                    .iter()
                                    .any(|operator| arg.contains(operator))
                                    // Splatting hides the whole
                                    // argument list in a variable:
                                    // `$a=@('env:PATH','C:\\shims');
                                    // Set-Item @a` spells neither
                                    // `$` nor the provider path
                                    // at the call site.
                                    || arg.starts_with('@'))
                            {
                                indirect_assignment = true;
                            }
                            // `env:/PATH`, `env:\PATH`,
                            // `variable:LASTEXITCODE` and the
                            // fully qualified provider spellings
                            // reach the same slots as `env:PATH`.
                            if provider_path_is_dangerous(arg) {
                                indirect_assignment = true;
                            }
                        }
                    }
                    // Copy/move/rename through a provider path
                    // writes the destination slot; their other
                    // arguments are ordinary file paths (the
                    // shipped `Copy-Item ... -Destination
                    // $tools`), so only provider paths count.
                    // The `cp`/`copy`/`mv`/`move` aliases are
                    // the same cmdlets: `cp env:FAKEPATH
                    // env:PATH` writes the PATH slot.
                    "copy-item" | "move-item" | "rename-item" | "cpi" | "mi" | "rni" | "ren"
                    | "cp" | "copy" | "mv" | "move" => {
                        for arg in args {
                            if provider_path_is_dangerous(arg) {
                                indirect_assignment = true;
                            }
                            // A variable destination is judged
                            // by its literal contents:
                            // `$e='env:PATH'; Copy-Item
                            // -Path Cargo.toml -Destination
                            // $e` writes the PATH slot, and
                            // the braced/colon spellings
                            // (`-Destination ${e}`,
                            // `-Destination:${e}`) name the
                            // same variable. A constructed
                            // assignment
                            // (`$e=('env:PATHX'.Remove(8))`)
                            // is judged the same way. The
                            // shipped `-Destination $tools`
                            // holds a computed directory
                            // path, never a provider literal.
                            let destination_value = arg
                                .strip_prefix("-destination:")
                                .or_else(|| arg.strip_prefix("-path:"))
                                .or_else(|| arg.strip_prefix("-literalpath:"))
                                .or_else(|| arg.strip_prefix("-newname:"))
                                .unwrap_or(arg);
                            if let Some(name) = variable_reference_name(destination_value) {
                                if literal_assignments.iter().any(|(assigned, value)| {
                                    assigned == &name && provider_path_is_dangerous(value)
                                }) || constructed_provider_vars.contains(&name)
                                    || constructed_expression_vars.contains(&name)
                                {
                                    indirect_assignment = true;
                                }
                            } else if destination_value.starts_with('$')
                                && destination_value.contains(['[', '.', ':'])
                            {
                                // An index/member/provider
                                // destination (`$a[0]`,
                                // `$h.dest`, `$env:PATH`) is
                                // a constructed slot the
                                // trackers cannot judge by
                                // name; the shipped
                                // destination is a bare
                                // variable.
                                indirect_assignment = true;
                            }
                            // Constructed destination via
                            // `-join`/`-f`/`-replace`/`-split`
                            // or splatting (comma lists stay
                            // allowed: the shipped Copy-Item
                            // copies two files at once).
                            if effective_pwsh
                                && (arg == "-f"
                                    || [
                                        "-join",
                                        "-replace",
                                        "-creplace",
                                        "-ireplace",
                                        "-split",
                                        "-csplit",
                                        "-isplit",
                                    ]
                                    .iter()
                                    .any(|operator| arg.contains(operator))
                                    || arg.starts_with('@'))
                            {
                                indirect_assignment = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if indirect_assignment {
                bail!(
                    "{label} job `{job_name}` step assigns dangerous env indirectly: {}",
                    line.trim()
                );
            }
        }
    }
    if or_block.is_some() {
        bail!("{label} job `{job_name}` step has an unterminated || {{ ... }} guard block");
    }
    // pwsh: a native command's failure only surfaces through
    // $LASTEXITCODE at step end, so every native command must be
    // the last logical line or be followed immediately by the
    // `if ($LASTEXITCODE) { exit $LASTEXITCODE }` guard. A
    // trailing `git --version` after clippy would reset it to 0
    // — including on the same logical line
    // (`cargo clippy ...; git --version` followed by the guard
    // still sees the reset value), so segments within a line
    // are scanned in order: a second native command before a
    // guard segment swallows the first one's failure. A
    // pipeline whose later segment is a cmdlet (`cargo test
    // ... | Tee-Object`) is one command for this purpose, but
    // a pipeline into a second native command (`cargo clippy
    // ... | git --version`) leaves `$LASTEXITCODE` at the
    // second command's status, so pipeline segments are
    // scanned like any other; cmdlets between natives do not
    // reset `$LASTEXITCODE` and do not clear the pending
    // state.
    if effective_pwsh {
        for (index, logical) in logical_lines.iter().enumerate() {
            let mut pending_native = false;
            for (operator, segment) in split_shell_segments(logical) {
                let segment = segment.trim();
                // `&&` segments are one chain: the shipped
                // `cargo build ... && cargo build ...` line
                // surfaces the first failure that stops the
                // chain.
                if segment.is_empty() || operator == "&&" {
                    continue;
                }
                if segment.eq_ignore_ascii_case("if ($LASTEXITCODE) { exit $LASTEXITCODE }") {
                    pending_native = false;
                    continue;
                }
                if logical_line_runs_native(segment) {
                    if pending_native {
                        bail!(
                            "{label} job `{job_name}` pwsh step runs a native command after an unguarded native command on the same line: {logical}"
                        );
                    }
                    pending_native = true;
                }
            }
            if pending_native {
                if let Some(next) = logical_lines.get(index + 1) {
                    // Exact guard line only: a prefix check
                    // accepts weakened forms (`-eq 999`,
                    // `Write-Host ok`) that swallow the native
                    // failure.
                    if !next
                        .trim()
                        .eq_ignore_ascii_case("if ($LASTEXITCODE) { exit $LASTEXITCODE }")
                    {
                        bail!(
                            "{label} job `{job_name}` pwsh step runs a native command not followed by a LASTEXITCODE guard: {logical}"
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// Env is an allowlist, not a blacklist: every key the shipped
/// workflows use is enumerated with its exact value and placement,
/// so a top-level/job/step `env: { RUSTFLAGS: --cap-lints=allow }`
/// (or `BASH_ENV`, `RUSTC_WRAPPER`, `NODE_OPTIONS`, `HOME`, ...)
/// fails here instead of silently weakening a gate. A new
/// legitimate env key must be added deliberately.
fn check_env_guards(label: &str, job_name: &str, node: &YamlValue, level: &str) -> Result<()> {
    let Some(env) = yget(node, "env").and_then(YamlValue::as_mapping) else {
        return Ok(());
    };
    for (key, value) in env {
        let Some(key) = key.as_str() else {
            bail!("{label} job `{job_name}` env keys must be strings");
        };
        let value = match value {
            YamlValue::String(text) => text.clone(),
            YamlValue::Bool(flag) => flag.to_string(),
            YamlValue::Number(number) => number.to_string(),
            _ => bail!("{label} job `{job_name}` env {key} must be a scalar"),
        };
        let step_in = |want_label: &str, jobs: &[&str]| {
            label == want_label && level == "step" && jobs.contains(&job_name)
        };
        let allowed = match key {
            "RUSTUP_TOOLCHAIN" => level == "job" && is_pinned_toolchain(&value),
            "REPO_CHECKS" => {
                label == "ci.yml"
                    && job_name == "checks"
                    && level == "job"
                    && value == "${{ needs.repo-checks.result }}"
            }
            "NATIVE_LINUX" => {
                label == "ci.yml"
                    && job_name == "checks"
                    && level == "job"
                    && value == "${{ needs.native-linux.result }}"
            }
            "NATIVE_WINDOWS" => {
                label == "ci.yml"
                    && job_name == "checks"
                    && level == "job"
                    && value == "${{ needs.native-windows.result }}"
            }
            "WINDOWS_WORKTREES" => {
                label == "ci.yml"
                    && job_name == "checks"
                    && level == "job"
                    && value == "${{ needs.windows-worktrees.result }}"
            }
            "ADE_HEADLESS" => {
                label == "ci.yml"
                    && job_name == "checks"
                    && level == "job"
                    && value == "${{ needs.ade-headless.result }}"
            }
            "WSL_SMOKE" => {
                label == "ci.yml"
                    && job_name == "checks"
                    && level == "job"
                    && value == "${{ needs.wsl-smoke.result }}"
            }
            "VELA_GRAPH_CHECKER" => {
                step_in("ci.yml", &["ade-headless"])
                    && value == "${{ github.workspace }}/target/debug/examples/task_graph_headless"
            }
            "RUNNER_ENVIRONMENT" => {
                step_in("ci.yml", &["native-windows"]) && value == "${{ runner.environment }}"
            }
            "VELA_APPROVAL_EVIDENCE" => {
                step_in("ci.yml", &["native-windows"])
                    && value == "${{ runner.temp }}/approval-desktop-evidence"
            }
            "PLAYWRIGHT_MCP_BROWSER" => {
                step_in("ci.yml", &["native-windows"]) && value == "chromium"
            }
            "VELA_WSL_DISTRO" => step_in("ci.yml", &["wsl-smoke"]) && value == "VelaSmoke",
            "VELA_WSL_HOME" => step_in("ci.yml", &["wsl-smoke"]) && value == "/root/vela-smoke",
            "VELA_WSL_TEST_REPO" => step_in("ci.yml", &["wsl-smoke"]) && value == "/root/repo",
            "VELA_WSL_CORE" => {
                step_in("ci.yml", &["wsl-smoke"]) && value == "/usr/local/bin/vela-wsl"
            }
            "VELA_BUILD_VERSION" => {
                step_in("release.yml", &["linux-core", "windows-portable"])
                    && value == "${{ needs.prepare.outputs.version }}"
            }
            "VELA_BUILD_CHANNEL" => {
                step_in("release.yml", &["linux-core", "windows-portable"])
                    && value == "${{ needs.prepare.outputs.channel }}"
            }
            "RELEASE_VERSION" => {
                step_in("release.yml", &["windows-portable", "publish"])
                    && value == "${{ needs.prepare.outputs.version }}"
            }
            "RELEASE_CHANNEL" => {
                step_in("release.yml", &["windows-portable", "publish"])
                    && value == "${{ needs.prepare.outputs.channel }}"
            }
            "RELEASE_TAG" => {
                step_in("release.yml", &["publish"]) && value == "${{ needs.prepare.outputs.tag }}"
            }
            "RELEASE_SHA" => {
                step_in("release.yml", &["publish"]) && value == "${{ needs.prepare.outputs.sha }}"
            }
            "GH_TOKEN" => step_in("release.yml", &["publish"]) && value == "${{ github.token }}",
            "GH_REPO" => {
                step_in("release.yml", &["publish"]) && value == "${{ github.repository }}"
            }
            _ => false,
        };
        if !allowed {
            bail!(
                "{label} job `{job_name}` {level} env {key} is not allowlisted with this value/placement"
            );
        }
    }
    Ok(())
}

/// Sorted `(key, scalar value)` entries of a YAML mapping field
/// (`with:` / `env:`), for exact comparison against an allowlist.
fn mapping_entries(node: &YamlValue, field: &str) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = yget(node, field)
        .and_then(YamlValue::as_mapping)
        .map(|mapping| {
            mapping
                .iter()
                .map(|(key, value)| {
                    let key = key.as_str().unwrap_or("<non-string>").to_owned();
                    let value = match value {
                        YamlValue::String(text) => text.clone(),
                        YamlValue::Bool(flag) => flag.to_string(),
                        YamlValue::Number(number) => number.to_string(),
                        _ => "<non-scalar>".to_owned(),
                    };
                    (key, value)
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries
}

/// Action inputs are identity, not decoration: checkout
/// `ref`/`repository`, download-artifact
/// `repository`/`run-id`/`github-token` and upload-artifact
/// `path` can each swap the code or artifact a gate observes
/// while every command still runs. Each allowlisted action's
/// `with:` must match the shipped shape for its job exactly.
fn check_action_with(label: &str, job_name: &str, step: &YamlValue) -> Result<()> {
    let uses = step_uses(step);
    if uses.is_empty() {
        return Ok(());
    }
    let action = uses.split('@').next().unwrap_or("");
    let entries = mapping_entries(step, "with");
    let get = |key: &str| {
        entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    };
    let expected = |pairs: &[(&str, &str)]| {
        let mut pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        pairs.sort();
        pairs
    };
    match action {
        "actions/checkout" => {
            // `with.ref`/`repository`/`path` would check out
            // different (e.g. old green) code than the commit
            // under test. Only the release packaging jobs may pin
            // the ref, and only to the prepare-verified sha.
            for (key, value) in &entries {
                let allowed = matches!(key.as_str(), "persist-credentials" | "fetch-depth")
                    || (key == "ref"
                        && label == "release.yml"
                        && matches!(job_name, "linux-core" | "windows-portable")
                        && value == "${{ needs.prepare.outputs.sha }}");
                if !allowed {
                    bail!("{label} job `{job_name}` checkout with.{key} is not allowlisted");
                }
            }
        }
        "dtolnay/rust-toolchain" => {
            let toolchain_ok = get("toolchain").is_some_and(is_pinned_toolchain);
            let keys_ok = entries
                .iter()
                .all(|(key, _)| matches!(key.as_str(), "toolchain" | "components"));
            let components_ok = get("components").is_none_or(|value| value == "rustfmt, clippy");
            if !toolchain_ok || !keys_ok || !components_ok {
                bail!(
                    "{label} job `{job_name}` rust-toolchain with must pin toolchain and only add rustfmt/clippy components: {entries:?}"
                );
            }
        }
        "pnpm/action-setup" => {
            let ok = entries.len() == 1 && get("version").is_some_and(is_exact_version);
            if !ok {
                bail!(
                    "{label} job `{job_name}` pnpm/action-setup with must be exactly a pinned version: {entries:?}"
                );
            }
        }
        "actions/setup-node" => {
            if entries
                != expected(&[
                    ("node-version-file", ".nvmrc"),
                    ("cache", "pnpm"),
                    ("cache-dependency-path", "apps/web/pnpm-lock.yaml"),
                ])
            {
                bail!(
                    "{label} job `{job_name}` setup-node with must match the shipped shape exactly: {entries:?}"
                );
            }
        }
        "actions/upload-artifact" => {
            let allowed: Vec<Vec<(String, String)>> = match (label, job_name) {
                ("ci.yml", "native-linux") => vec![expected(&[
                    ("name", "wsl-smoke"),
                    ("path", "ubuntu.tar"),
                    ("retention-days", "1"),
                ])],
                ("ci.yml", "native-windows") => vec![
                    expected(&[
                        ("name", "windows-approval-${{ github.sha }}"),
                        (
                            "path",
                            "${{ runner.temp }}/approval-desktop.log\n${{ runner.temp }}/approval-desktop-evidence/**\n",
                        ),
                        ("if-no-files-found", "warn"),
                        ("retention-days", "3"),
                    ]),
                    expected(&[
                        ("name", "windows-smoke-${{ github.sha }}"),
                        (
                            "path",
                            "${{ runner.temp }}/windows-tests.log\n${{ runner.temp }}/mission-control.log\n${{ runner.temp }}/webview-failure.png\n",
                        ),
                        ("if-no-files-found", "error"),
                        ("retention-days", "3"),
                    ]),
                ],
                ("release.yml", "linux-core") => vec![expected(&[
                    ("name", "vela-wsl"),
                    ("path", "target/release/vela-wsl"),
                    ("if-no-files-found", "error"),
                ])],
                ("release.yml", "windows-portable") => vec![expected(&[
                    ("name", "windows-portable-release"),
                    (
                        "path",
                        "release/vela-${{ needs.prepare.outputs.version }}-win-x64.zip\nrelease/vela-${{ needs.prepare.outputs.version }}-win-x64.zip.sha256\n",
                    ),
                    ("if-no-files-found", "error"),
                ])],
                ("windows-worktree-acceptance.yml", "isolated-backend") => {
                    vec![expected(&[
                        ("name", "windows-worktree-acceptance-log"),
                        (
                            "path",
                            "${{ runner.temp }}/vela-worktree-acceptance.log",
                        ),
                        ("if-no-files-found", "error"),
                        ("retention-days", "3"),
                    ])]
                }
                _ => Vec::new(),
            };
            if !allowed.contains(&entries) {
                bail!(
                    "{label} job `{job_name}` upload-artifact with must match the shipped shape exactly: {entries:?}"
                );
            }
        }
        "actions/download-artifact" => {
            let allowed: Vec<Vec<(String, String)>> = match (label, job_name) {
                ("ci.yml", "wsl-smoke") => {
                    vec![expected(&[("name", "wsl-smoke")])]
                }
                ("release.yml", "windows-portable") => {
                    vec![expected(&[("name", "vela-wsl"), ("path", "target/wsl")])]
                }
                ("release.yml", "publish") => vec![expected(&[
                    ("name", "windows-portable-release"),
                    ("path", "release"),
                ])],
                _ => Vec::new(),
            };
            if !allowed.contains(&entries) {
                bail!(
                    "{label} job `{job_name}` download-artifact with must match the shipped shape exactly (no repository/run-id/github-token): {entries:?}"
                );
            }
        }
        _ => {}
    }
    Ok(())
}

fn job_needs(job_val: &YamlValue) -> Vec<String> {
    match yget(job_val, "needs") {
        Some(YamlValue::String(name)) => vec![name.clone()],
        Some(YamlValue::Sequence(list)) => list
            .iter()
            .filter_map(|entry| entry.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn require_needs(doc: &YamlValue, label: &str, job_name: &str, required: &[&str]) -> Result<()> {
    let needs = job_needs(job(doc, job_name, label)?);
    for dependency in required {
        if !needs.iter().any(|need| need == dependency) {
            bail!("{label} job `{job_name}` must need `{dependency}` (needs: {needs:?})");
        }
    }
    Ok(())
}

/// Strip a trailing shell comment (` # ...` outside quotes) so a
/// required command mentioned in a comment does not count as run.
fn strip_shell_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'\\' if in_double => i += 1,
            b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &line[..i];
            }
            _ => {}
        }
        i += 1;
    }
    line
}

/// Split one shell line into `(operator_before, segment)` pairs at
/// `;`, `|`, `||`, `&&` and a lone `&`, respecting quotes so an
/// operator inside a quoted string does not split.
fn split_shell_segments(line: &str) -> Vec<(&'static str, &str)> {
    let bytes = line.as_bytes();
    let mut segments = Vec::new();
    let mut operator: &'static str = "";
    let mut start = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'\\' if in_double => i += 1,
            _ if !in_single && !in_double => {
                let (op, len): (&'static str, usize) = match &bytes[i..] {
                    [b'|', b'|', ..] => ("||", 2),
                    [b'&', b'&', ..] => ("&&", 2),
                    [b';', ..] => (";", 1),
                    [b'|', ..] => ("|", 1),
                    // `2>&1` / `>&2` is fd duplication, not `&`.
                    [b'&', ..] if i == 0 || !matches!(bytes[i - 1], b'>' | b'<') => ("&", 1),
                    _ => ("", 0),
                };
                if len > 0 {
                    segments.push((operator, &line[start..i]));
                    operator = op;
                    i += len;
                    start = i;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    segments.push((operator, &line[start..]));
    segments
}

fn segment_is_false_literal(segment: &str) -> bool {
    matches!(segment.trim(), "false" | "$false" | "exit" | "return")
        || segment.trim().starts_with("exit ")
        || segment.trim().starts_with("return ")
}

fn segment_executes(segment: &str, needle: &str) -> bool {
    if segment.is_empty() || !needle.contains(' ') {
        // Bare token needles are mentions, not commands: `grep -r
        // <test-name> crates` and `ls tools/<script>.ps1` must not
        // satisfy a gate. Every required needle is a full command.
        return false;
    }
    let lower = segment.to_ascii_lowercase();
    // Mention/conditional prefixes, by first token so tab
    // spellings (`if\t[ ... ]`) cannot slip past: the command
    // after them is quoted, conditional, or a block header.
    let first_token = lower.split_whitespace().next().unwrap_or("");
    if matches!(
        first_token,
        "echo"
            | "printf"
            | "write-host"
            | "write-output"
            | ":"
            | "true"
            | "false"
            | "if"
            | "then"
            | "else"
            | "elif"
            | "for"
            | "foreach"
            | "while"
            | "until"
            | "case"
            | "switch"
            | "select"
            | "try"
            | "catch"
            | "finally"
            | "do"
            | "function"
    ) || first_token.starts_with("if(")
    {
        return false;
    }
    if segment.starts_with(['(', '{', '!']) {
        return false;
    }
    // Strip leading `NAME=value` env assignments, but only from a
    // small allowlist: `RUSTFLAGS=--cap-lints=allow cargo clippy`
    // would otherwise count while silencing the check.
    let mut rest = segment;
    while let Some((token, tail)) = rest.split_once(char::is_whitespace) {
        let Some((name, _value)) = token.split_once('=') else {
            break;
        };
        if name != "VELA_PLAYWRIGHT_MODULE" {
            break;
        }
        rest = tail.trim_start();
    }
    // The segment must be the needle exactly, or the needle plus
    // one of the few argument tails the shipped workflows use.
    // A prefix match would let `cargo test ... nonexistent_filter`,
    // `-- --list`, or clippy `--cap-lints allow` count as running
    // the gate while testing/linting nothing.
    let tail_ok = |tail: &str| -> bool {
        if tail.is_empty() {
            return true;
        }
        match needle {
            "python tools/run-windows-release-tests.py" | "python tools/check-windows-smoke.py" => {
                tail == " $log"
            }
            "cargo test --locked -p vela-core --lib live_wsl" => {
                tail == " -- --ignored --nocapture"
            }
            "cargo run --locked -p xtask -- build-portable" => {
                tail.starts_with(" --label \"") && tail.ends_with('"')
            }
            "cargo run --locked -p xtask -- verify-zip" => tail.starts_with(" \"release/vela-"),
            "test-windows-orchestration.ps1 -ConfirmIsolatedRunner" => tail == " 2>&1",
            _ => false,
        }
    };
    if let Some(tail) = rest.strip_prefix(needle) {
        if tail_ok(tail) {
            return true;
        }
    }
    // Path-prefixed invocation only for the shipped .ps1
    // needle: `.\tools\script.ps1 -Flag` for the needle
    // `script.ps1 -Flag`, with exactly the `./tools/` prefix.
    // Any other path prefix (`/tmp/shims/cargo test ...`) is a
    // shim the step wrote itself, not the gate tool.
    if needle.contains(".ps1") {
        if let Some(position) = rest.find(needle) {
            let prefix = &rest[..position];
            if matches!(prefix, "./tools/" | ".\\tools\\")
                && tail_ok(&rest[position + needle.len()..])
            {
                return true;
            }
        }
    }
    false
}

/// Strip block prefixes that can precede a command inside one
/// segment: `{`, `(`, `!` and the `then`/`else`/`do`/`elif`
/// keywords, so `then cargo() { :; }` and `{ exit() { :; }; }`
/// are recognized like the bare spellings (issue #293). The
/// `time` keyword (with its flags) is stripped too:
/// `time cargo() { :; }` still defines the shadow.
fn strip_segment_prefixes(lower: &str) -> &str {
    let mut rest = lower.trim_start();
    loop {
        rest = rest.trim_start_matches(['{', '(', '!', ' ', '\t']);
        let mut stripped = false;
        for keyword in ["then", "else", "do", "elif", "time"] {
            if let Some(tail) = rest.strip_prefix(keyword) {
                if tail.starts_with(|ch: char| ch.is_whitespace() || ch == '{') {
                    rest = tail.trim_start();
                    if keyword == "time" {
                        while rest.starts_with('-') {
                            match rest.split_once(char::is_whitespace) {
                                Some((_, tail)) => rest = tail.trim_start(),
                                None => break,
                            }
                        }
                    }
                    stripped = true;
                }
            }
        }
        if !stripped {
            return rest;
        }
    }
}

/// Name of the function a segment defines, if any: `name() {`,
/// `name( ) {`, `name () (`, `function name {`,
/// `function name($x) {`, `function global:name {`,
/// `filter name {`, or pwsh
/// `function name` with the `{` on the next line, after any
/// then/else/do/{ prefix. Bash allows whitespace anywhere in
/// `name ( )`, so parse `name\\s*\\(\\s*\\)` instead of matching
/// fixed spellings. Conditional keywords are excluded so pwsh
/// `if ($x) {` / `foreach ($i in @()) {` are not definitions.
fn function_definition_name(lower: &str) -> Option<String> {
    // Dequote first so `'cargo'() {` and `$'\\x63argo'() {`
    // parse as the definition they are.
    let dequoted = dequote_token(strip_segment_prefixes(lower));
    let rest = dequoted.as_str();
    let (rest, had_function_keyword) = ["function", "filter", "workflow"]
        .iter()
        .find_map(|keyword| {
            rest.strip_prefix(keyword)
                .filter(|tail| tail.starts_with(|ch: char| ch.is_whitespace()))
                .map(|tail| (tail.trim_start(), true))
        })
        .unwrap_or((rest, false));
    // Scoped pwsh definitions name the same command:
    // `function global:cargo { }` shadows `cargo` everywhere.
    let rest = ["global:", "script:", "local:", "private:"]
        .iter()
        .find_map(|scope| rest.strip_prefix(scope))
        .unwrap_or(rest);
    let name_len = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        .map(char::len_utf8)
        .sum::<usize>();
    if name_len == 0 {
        return None;
    }
    let name = &rest[..name_len];
    if matches!(
        name,
        "if" | "elif"
            | "while"
            | "until"
            | "for"
            | "foreach"
            | "switch"
            | "catch"
            | "try"
            | "then"
            | "else"
            | "do"
            | "select"
            | "case"
    ) {
        return None;
    }
    // A bash function body is any compound command, not just
    // `{ ... }` / `( ... )`: `cargo() if true; then return 0;
    // fi`, `cargo() while true; do return 0; done`,
    // `cargo() for i in 1; do return 0; done`,
    // `cargo() case x in *) return 0;; esac` and
    // `cargo() [[ -n x ]]` all define the shadow.
    let compound_body = |tail: &str| {
        tail.starts_with('{')
            || tail.starts_with('(')
            || tail.starts_with("[[")
            || ["if", "while", "until", "for", "case", "select"]
                .iter()
                .any(|keyword| {
                    tail.strip_prefix(keyword).is_some_and(|rest| {
                        rest.starts_with(|ch: char| {
                            ch.is_whitespace() || matches!(ch, '(' | '[' | '{')
                        })
                    })
                })
    };
    let tail = rest[name_len..].trim_start();
    // Parse the empty `()` before the compound-body check:
    // `f() {` / `name () {` / `name( ) {` have a tail starting
    // with `(`, which `compound_body` alone would claim as a
    // subshell body and (without the `function` keyword)
    // dismiss as a call, so every bash spelling slipped past.
    if let Some(after_open) = tail.strip_prefix('(') {
        if let Some(after_close) = after_open.trim_start().strip_prefix(')') {
            let after_close = after_close.trim_start();
            if after_close.is_empty() || compound_body(after_close) {
                return Some(name.to_owned());
            }
            return None;
        }
        // pwsh parameter list: `function cargo($x) { }`
        // defines `cargo` with parameters; the parenthesized
        // part is not the empty `()` of the bash spelling. A
        // bare `cargo($x)` is a call, not a definition.
        if had_function_keyword {
            return Some(name.to_owned());
        }
        return None;
    }
    if tail.is_empty() || compound_body(tail) {
        // `function name` / `function name {` (pwsh, and bash
        // without parentheses) / `function name if ...`.
        // A bare name with no `function` keyword is a call,
        // not a definition (`cargo if` passes an argument).
        if had_function_keyword {
            return Some(name.to_owned());
        }
        return None;
    }
    None
}

/// Function definition segment in either shell. The body only
/// runs if called, so it cannot satisfy a needle.
fn is_function_definition(lower: &str) -> bool {
    function_definition_name(lower).is_some()
}

/// Net `{[( ` minus `}])` outside quotes in one segment, for
/// tracking function-body depth across lines.
fn block_net(segment: &str) -> i32 {
    let bytes = segment.as_bytes();
    let mut net = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'\\' | b'`' if in_double => i += 1,
            b'{' | b'[' | b'(' if !in_single && !in_double => net += 1,
            b'}' | b']' | b')' if !in_single && !in_double => net -= 1,
            _ => {}
        }
        i += 1;
    }
    net
}

/// Every required command must execute in an unconditional step of
/// the named job itself — not in another job, not behind an `if:`,
/// not as an echoed string, and not in dead code after a top-level
/// `exit`/`return`, inside a heredoc, a conditional block, a
/// multi-line string/block comment, or a function body that may
/// never be called.
fn require_job_commands(
    doc: &YamlValue,
    label: &str,
    job_name: &str,
    required: &[&str],
) -> Result<()> {
    let job_val = job(doc, job_name, label)?;
    let unconditional_runs: Vec<(&str, bool)> = steps(job_val, job_name)?
        .into_iter()
        .filter(|step| yget(step, "if").is_none())
        .map(|step| {
            let pwsh = match yget(step, "shell").and_then(YamlValue::as_str) {
                Some("pwsh") => true,
                Some(_) => false,
                None => yget(job_val, "runs-on")
                    .and_then(YamlValue::as_str)
                    .is_some_and(|image| image.contains("windows")),
            };
            (step_run(step), pwsh)
        })
        .collect();
    for needle in required {
        let executed = unconditional_runs
            .iter()
            .any(|(run, pwsh)| run_script_executes(run, needle, *pwsh));
        if !executed {
            bail!("{label} job `{job_name}` must unconditionally run `{needle}`");
        }
    }
    Ok(())
}

/// Advance single/double quote state across one line. Approximate
/// for both bash and pwsh: backslash/backtick escape inside double
/// quotes; a doubled single quote toggles twice and nets out.
fn scan_quote_state(line: &str, in_single: &mut bool, in_double: &mut bool) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' if !*in_double => *in_single = !*in_single,
            b'"' if !*in_single => *in_double = !*in_double,
            b'\\' | b'`' if *in_double => i += 1,
            _ => {}
        }
        i += 1;
    }
}

fn run_script_executes(run: &str, needle: &str, pwsh: bool) -> bool {
    let mut dead = false;
    let mut heredoc: Option<String> = None;
    let mut in_function = false;
    let mut function_depth: i32 = 0;
    let mut function_seen_open = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_block_comment = false;
    // Depth of enclosing if/for/while/foreach/case/try/brace
    // blocks, tracked per segment so `echo x; if ...; then` and
    // `if<TAB>...` open a block just like a line-initial `if`.
    // A command inside one runs only when the condition holds, so
    // it cannot satisfy a needle however it is indented.
    let mut block_depth: i32 = 0;
    let mut paren_depth: i32 = 0;
    let mut previous_false = false;
    // Continuations join before scanning so a needle split
    // across `\<newline>` (bash) or a backtick (pwsh) still
    // counts as the command it spells.
    let joined_lines = joined_script_lines(run, pwsh);
    for raw_line in &joined_lines {
        let raw_line = raw_line.as_str();
        let line = raw_line.trim();
        if let Some(delimiter) = &heredoc {
            if line == delimiter {
                heredoc = None;
            }
            continue;
        }
        if in_block_comment {
            if line.contains("#>") {
                in_block_comment = false;
            }
            continue;
        }
        if in_single || in_double {
            // Inside a multi-line string: data, not commands.
            scan_quote_state(raw_line, &mut in_single, &mut in_double);
            continue;
        }
        if dead {
            continue;
        }
        // pwsh block comment opener.
        if let Some(position) = line.find("<#") {
            if !line[position + 2..].contains("#>") {
                in_block_comment = true;
                continue;
            }
        }
        // A needle that is the whole line (e.g. a chained build
        // line) executes exactly as written, provided it is not
        // inside a conditional block or function body.
        if line == needle && block_depth == 0 && paren_depth == 0 && !in_function {
            return true;
        }
        let segments = split_shell_segments(strip_shell_comment(raw_line));
        for (index, (operator, segment)) in segments.iter().enumerate() {
            let segment = segment.trim();
            if segment.is_empty() {
                continue;
            }
            let lower = segment.to_ascii_lowercase();
            if in_function {
                function_depth += block_net(segment);
                if function_depth > 0 {
                    function_seen_open = true;
                }
                if function_seen_open && function_depth <= 0 {
                    in_function = false;
                }
                previous_false = false;
                continue;
            }
            if is_function_definition(&lower) {
                let net = block_net(segment);
                // A body opened and closed on the same segment
                // (`f() { true; }`) does not swallow later lines.
                if net > 0 || !lower.contains('}') {
                    in_function = true;
                    function_depth = net;
                    function_seen_open = net > 0;
                }
                previous_false = false;
                continue;
            }
            let effective = effective_tokens(&lower);
            let first = effective.first().map(String::as_str).unwrap_or("");
            // Closers first so following segments on the same line
            // are top-level again.
            if matches!(first, "fi" | "done" | "esac") {
                block_depth = (block_depth - 1).max(0);
                previous_false = false;
                continue;
            }
            if first == "}" {
                let reopens = lower.contains('{')
                    && (lower.contains("else")
                        || lower.contains("catch")
                        || lower.contains("finally"));
                if !reopens {
                    block_depth = (block_depth - 1).max(0);
                }
                previous_false = false;
                continue;
            }
            if segment == ")" {
                paren_depth = (paren_depth - 1).max(0);
                previous_false = false;
                continue;
            }
            if matches!(
                first,
                "if" | "for"
                    | "foreach"
                    | "while"
                    | "until"
                    | "case"
                    | "switch"
                    | "select"
                    | "try"
                    | "catch"
                    | "finally"
            ) {
                // One-liners (`if (...) { throw }`) open and close
                // on the same segment and leave depth unchanged.
                let balanced =
                    lower.contains('{') && lower.matches('{').count() == lower.matches('}').count();
                if !balanced {
                    block_depth += 1;
                }
                previous_false = false;
                continue;
            }
            if matches!(first, "else" | "elif" | "then" | "do") {
                if lower.matches('{').count() > lower.matches('}').count() {
                    block_depth += 1;
                }
                previous_false = false;
                continue;
            }
            if segment.starts_with('{')
                || (lower.trim_end().ends_with('{') && first.starts_with('$'))
            {
                block_depth += 1;
                previous_false = false;
                continue;
            }
            if segment == "(" {
                paren_depth += 1;
                previous_false = false;
                continue;
            }
            // A lone `&` after this segment backgrounds it: the
            // step succeeds without waiting for (or failing on)
            // the command. Behind `&&` it runs only when the
            // guard passes; behind `||` only when the previous
            // command failed, unless that command is a literal
            // false/exit.
            let backgrounded = segments
                .get(index + 1)
                .is_some_and(|(next_operator, _)| *next_operator == "&");
            let runs = !dead
                && !backgrounded
                && block_depth == 0
                && paren_depth == 0
                && match *operator {
                    "||" => previous_false,
                    "&&" => false,
                    _ => true,
                };
            if runs && segment_executes(segment, needle) {
                return true;
            }
            previous_false = segment_is_false_literal(segment) && *operator != "||";
            // A top-level exit/return/exec ends the script;
            // everything after it is dead code. Exits inside a
            // conditional block do not end the whole script.
            if block_depth == 0 && *operator != "||" && matches!(first, "exit" | "return" | "exec")
            {
                dead = true;
            }
        }
        // Heredoc body lines are data, not commands.
        if let Some(position) = line.find("<<") {
            let tail = line[position + 2..].trim_start_matches(['-', ' ', '\t']);
            let tail = tail.trim_start_matches(['\'', '"']);
            let delimiter: String = tail
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            if !delimiter.is_empty() && !line[..position].contains("<<<") {
                heredoc = Some(delimiter);
            }
        }
        scan_quote_state(raw_line, &mut in_single, &mut in_double);
    }
    false
}

/// Normalize a run script for exact comparison: trimmed non-empty
/// lines, so re-indentation is free but any content change is not.
fn normalized_script(run: &str) -> Vec<String> {
    run.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Pin a step's whole script. For small aggregator/prepare scripts
/// whose logic is itself the gate, needle presence is not enough:
/// deleting the `exit 1` inside the loop or reassigning a result
/// variable keeps every needle while making the gate always green.
fn require_step_script(
    doc: &YamlValue,
    label: &str,
    job_name: &str,
    step_id: Option<&str>,
    expected: &[&str],
) -> Result<()> {
    let job_val = job(doc, job_name, label)?;
    let step = steps(job_val, job_name)?
        .into_iter()
        .find(|step| match step_id {
            Some(id) => yget(step, "id").and_then(YamlValue::as_str) == Some(id),
            None => !step_run(step).is_empty(),
        })
        .with_context(|| format!("{label} job `{job_name}` step {step_id:?} not found"))?;
    if yget(step, "if").is_some() {
        bail!("{label} job `{job_name}` pinned step must be unconditional");
    }
    let actual = normalized_script(step_run(step));
    let expected: Vec<String> = expected.iter().map(|line| (*line).to_owned()).collect();
    if actual != expected {
        bail!(
            "{label} job `{job_name}` step script must match the pinned gate script exactly; got: {actual:?}"
        );
    }
    Ok(())
}

/// Pin a named step's whole script (see require_step_script).
/// Used for the ParseFile syntax check: the ParseFile lines are
/// needles, but ParseFile itself does not throw, so the
/// `if ($errors.Count -gt 0) { throw ... }` failure lines must
/// be pinned too or a syntax error only prints and the step
/// stays green.
fn require_step_script_by_name(
    doc: &YamlValue,
    label: &str,
    job_name: &str,
    step_name: &str,
    expected: &[&str],
) -> Result<()> {
    let job_val = job(doc, job_name, label)?;
    let step = steps(job_val, job_name)?
        .into_iter()
        .find(|step| yget(step, "name").and_then(YamlValue::as_str) == Some(step_name))
        .with_context(|| format!("{label} job `{job_name}` step `{step_name}` not found"))?;
    if yget(step, "if").is_some() {
        bail!("{label} job `{job_name}` pinned step must be unconditional");
    }
    let actual = normalized_script(step_run(step));
    let expected: Vec<String> = expected.iter().map(|line| (*line).to_owned()).collect();
    if actual != expected {
        bail!(
            "{label} job `{job_name}` step `{step_name}` script must match the pinned gate script exactly; got: {actual:?}"
        );
    }
    Ok(())
}

fn check_release_workflow() -> Result<()> {
    let root = workspace_root()?;
    check_workflow_dir_exact(&root.join(".github/workflows"))?;
    let release_text = fs::read_to_string(root.join(".github/workflows/release.yml"))
        .context("read release.yml")?;
    let ci_text =
        fs::read_to_string(root.join(".github/workflows/ci.yml")).context("read ci.yml")?;
    let acceptance_text =
        fs::read_to_string(root.join(".github/workflows/windows-worktree-acceptance.yml"))
            .context("read windows-worktree-acceptance.yml")?;
    check_pinned_workflow_texts(&release_text, &ci_text, &acceptance_text)?;
    check_release_workflow_docs(&release_text, &ci_text, &acceptance_text)?;
    println!("release workflow structure check passed");
    Ok(())
}

/// Whole-file SHA-256 pin of the three guarded workflows.
///
/// PR #439 review rounds 15-17 showed the non-script surface
/// enumerates the same way the script surface did: pinning
/// every `run:` script whole closed the shell-spelling race,
/// then each round found the next unpinned field (`if:`
/// placement, permissions, `uses:` spelling, job `name:`
/// impersonating the required `checks` context, `uses:`
/// step presence/order, release `on:` input defaults,
/// workflow name and extra triggers). Pinning the files
/// whole closes that class instead of enumerating fields:
/// any byte change to a guarded workflow fails here first,
/// whatever field it touches. The structural and denylist
/// guards in `check_release_workflow_docs` remain as a
/// second layer (and keep their mutation-test isolation,
/// which is why this pin is only applied to the shipped
/// files, not inside the docs checker). Changing a guarded
/// workflow therefore requires updating this pin in the same
/// PR, where review sees the workflow diff next to the pin
/// change. Line endings are LF on every platform via
/// `.gitattributes` (`* text=auto eol=lf`), so the hash is
/// checkout-stable.
const PINNED_WORKFLOW_SHA256: &[(&str, &str)] = &[
    (
        "release.yml",
        "4076a7f7a2de2539f391d004a4b49d83a7fdc617d810bf76d620ce9a5f27663d",
    ),
    (
        "ci.yml",
        "8f4913694bc379b4fe661d43ab1efde8cfb8b5ec49b577e5be0c498e068b5bbc",
    ),
    (
        "windows-worktree-acceptance.yml",
        "abb2b5cc390cc9e90b618d39b262e349323d5a19633ca1a6572c0d35290e5cf5",
    ),
];

fn check_pinned_workflow_texts(
    release_text: &str,
    ci_text: &str,
    acceptance_text: &str,
) -> Result<()> {
    for ((label, expected), text) in
        PINNED_WORKFLOW_SHA256
            .iter()
            .zip([release_text, ci_text, acceptance_text])
    {
        let mut digest = Sha256::new();
        digest.update(text.as_bytes());
        let actual = format!("{:x}", digest.finalize());
        if actual != *expected {
            bail!(
                "{label} must match the pinned workflow file exactly (update PINNED_WORKFLOW_SHA256 in the same PR as any workflow change); got sha256 {actual}, want {expected}"
            );
        }
    }
    Ok(())
}

/// The workflows directory must contain exactly the three
/// guarded files: an added workflow could otherwise define
/// its own job named like a required check (`checks`,
/// `repo-checks`) that reports success without running the
/// gates, and a removed file is a deleted gate.
fn check_workflow_dir_exact(dir: &Path) -> Result<()> {
    let mut actual: BTreeSet<String> = BTreeSet::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry?;
        actual.insert(entry.file_name().to_string_lossy().into_owned());
    }
    let expected: BTreeSet<String> = PINNED_WORKFLOW_SHA256
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect();
    if actual != expected {
        bail!(
            "workflows directory must contain exactly the pinned workflow files; got {actual:?}, want {expected:?}"
        );
    }
    Ok(())
}

/// Exact pin of every `run:` script in the three guarded
/// workflows, per job, in step order (normalized lines:
/// trimmed, blank lines dropped).
///
/// This is the structural remedy for the shell-guard
/// denylist's non-convergence (PR #439 review rounds
/// 1-15): string-level guards kept missing the next
/// spelling of the same bypass class (quoted-word
/// trailing natives, multi-assignment, parenthesized
/// scriptblocks, cast-prefixed construction, ...).
/// With every gated script pinned whole, any script
/// content change fails here first, whatever spelling
/// it uses; the denylist guards below remain as a
/// second layer for the non-script surface (env,
/// conditions, actions) and for defense in depth.
/// Changing a workflow script therefore requires
/// updating this pin in the same PR, where review
/// sees both sides of the change.
const PINNED_CI_RUN_SCRIPTS: &[(&str, &[&[&str]])] = &[
    ("repo-checks", &[
        &[
            "cargo run --locked -p xtask -- check-release-workflow",
        ],
        &[
            "cargo run --locked -p xtask -- check-versions",
        ],
        &[
            "cargo run --locked -p xtask -- check-workflow-pins",
        ],
        &[
            "cargo run --locked -p xtask -- check-ipc-contract",
        ],
        &[
            "cargo run --locked -p xtask -- check-verify-config",
        ],
        &[
            "cargo test --locked -p xtask",
        ],
        &[
            "python3 tools/test-verify-codex-acp-bundle.py",
        ],
        &[
            "python3 tools/test-check-windows-smoke.py",
        ],
    ]),
    ("native-linux", &[
        &[
            "cargo test --locked -p vela-core",
        ],
        &[
            "cargo build --release --locked -p vela-core --bin vela-wsl",
            "docker run --name vela-smoke ubuntu:24.04 bash -ec '",
            "apt-get update",
            "apt-get install -y --no-install-recommends git",
            "git init -b main /root/repo",
            "cd /root/repo",
            "git config user.name Vela",
            "git config user.email vela@example.invalid",
            "echo base > README.md",
            "git add README.md",
            "git commit -m base",
            "'",
            "docker cp target/release/vela-wsl vela-smoke:/usr/local/bin/vela-wsl",
            "docker export --output=ubuntu.tar vela-smoke",
        ],
    ]),
    ("ade-headless", &[
        &[
            "node --test apps/web/tests/windows-webview.test.cjs",
        ],
        &[
            "pnpm --dir apps/web install --frozen-lockfile",
            "pnpm --dir apps/web build",
        ],
        &[
            "cargo build --locked -p vela-core --example task_graph_headless",
        ],
        &[
            "tools=\"$RUNNER_TEMP/vela-ade-tests\"",
            "npm install --prefix \"$tools\" --ignore-scripts --no-audit --no-fund playwright@1.59.1",
            "\"$tools/node_modules/.bin/playwright\" install --with-deps chromium --only-shell",
            "VELA_PLAYWRIGHT_MODULE=\"$tools/node_modules/playwright\" node apps/web/tests/ade-browser.cjs",
        ],
    ]),
    ("windows-worktrees", &[
    ]),
    ("native-windows", &[
        &[
            "$tokens = $null",
            "$errors = $null",
            "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-windows-live-acp.ps1').Path, [ref]$tokens, [ref]$errors)",
            "if ($errors.Count -gt 0) { throw \"Parse errors in tools/test-windows-live-acp.ps1: $($errors[0].Message)\" }",
            "$tokens = $null",
            "$errors = $null",
            "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-webview-accessibility.ps1').Path, [ref]$tokens, [ref]$errors)",
            "if ($errors.Count -gt 0) { throw \"Parse errors in tools/test-webview-accessibility.ps1: $($errors[0].Message)\" }",
        ],
        &[
            "pnpm --dir apps/web install --frozen-lockfile",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "pnpm --dir apps/web typecheck",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "pnpm --dir apps/web test",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "pnpm --dir apps/web build",
        ],
        &[
            "cargo fmt --all -- --check",
        ],
        &[
            "cargo clippy --release --locked --workspace --all-targets -- -D warnings",
        ],
        &[
            "cargo build --release --locked -p vela-desktop -p vela-native && cargo build --release --locked -p vela-core --bin vela-mcp && cargo build --release --locked -p vela-core --features test-fixture --bin vela-test-model",
        ],
        &[
            "$homeDir = Join-Path $env:RUNNER_TEMP 'vela-native-smoke'",
            "$outFile = Join-Path $env:RUNNER_TEMP 'vela-native-doctor.txt'",
            "cmd.exe /c \"set VELA_HOME=$homeDir&& target\\release\\vela-native.exe doctor --isolated > `\"$outFile`\" 2>&1 & exit 0\"",
            "$text = Get-Content -Raw -Encoding UTF8 $outFile",
            "$expectedLines = @(",
            "'Windows 11: OK (',",
            "'Credential Manager: OK (read/write/delete)',",
            "'Job Object: OK (kill-on-close)',",
            "'WSL2: SKIPPED (isolated smoke)',",
            "'ACP profiles: FAILED (unconfigured',",
            "'MCP profiles: FAILED (unconfigured',",
            "'Claude login: SKIPPED (isolated smoke)',",
            "'Codex login: SKIPPED (isolated smoke)'",
            ")",
            "foreach ($expected in $expectedLines) {",
            "if (-not $text.Contains($expected)) { throw \"Missing '$expected' in doctor output: $text\" }",
            "}",
        ],
        &[
            "$env:VELA_HOME = Join-Path $env:RUNNER_TEMP 'vela-desktop-doctor'",
            "$exe = (Resolve-Path .\\target\\release\\vela-desktop.exe).Path",
            "$verOut = Join-Path $env:RUNNER_TEMP 'vela-ver-out.txt'",
            "$p1 = Start-Process -FilePath $exe -ArgumentList '--version' -NoNewWindow -Wait -PassThru -RedirectStandardOutput $verOut",
            "$versionOut = (Get-Content -Raw -Encoding UTF8 $verOut).Trim()",
            "if ($p1.ExitCode -ne 0 -or -not $versionOut.StartsWith('Vela ')) { throw \"Unexpected --version output: $versionOut\" }",
            "$docOut = Join-Path $env:RUNNER_TEMP 'vela-doc-out.txt'",
            "$docErr = Join-Path $env:RUNNER_TEMP 'vela-doc-err.txt'",
            "$p2 = Start-Process -FilePath $exe -ArgumentList '--doctor-json' -NoNewWindow -Wait -PassThru -RedirectStandardOutput $docOut -RedirectStandardError $docErr",
            "if ($p2.ExitCode -ne 0) { throw \"doctor-json failed: $(Get-Content -Raw $docErr)\" }",
            "$report = Get-Content -Raw -Encoding UTF8 $docOut | ConvertFrom-Json",
            "if (-not $report.home) { throw \"doctor-json missing home\" }",
        ],
        &[
            "$log = Join-Path $env:RUNNER_TEMP 'windows-tests.log'",
            "# The runner merges cargo stderr (per-binary `Running ...`",
            "# headers) into the log so check-windows-smoke.py can",
            "# attribute passes to the vela-core lib tests.",
            "python tools/run-windows-release-tests.py $log",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "python tools/check-windows-smoke.py $log",
        ],
        &[
            "$runtime = \"${env:ProgramFiles(x86)}\\Microsoft\\EdgeWebView\\Application\\*\\msedgewebview2.exe\"",
            "if (!(Test-Path $runtime)) {",
            "$installer = Join-Path $env:RUNNER_TEMP 'WebView2Setup.exe'",
            "Invoke-WebRequest 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $installer",
            "$signature = Get-AuthenticodeSignature $installer",
            "if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'CN=Microsoft Corporation,') {",
            "throw 'Invalid WebView2 installer signature'",
            "}",
            "$setup = Start-Process $installer -ArgumentList '/silent','/install' -Wait -PassThru",
            "if ($setup.ExitCode) { throw \"WebView2 setup failed: $($setup.ExitCode)\" }",
            "}",
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'",
            "npm install --prefix $tools --ignore-scripts --no-audit --no-fund playwright@1.59.1",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "$env:VELA_PLAYWRIGHT_MODULE = Join-Path $tools 'node_modules/playwright'",
            "node apps/web/tests/windows-webview.cjs",
        ],
        &[
            "$log = Join-Path $env:RUNNER_TEMP 'approval-desktop.log'",
            "cargo test --release --locked -p vela-core --lib tests::approval_controls_gate_builtin_tools_in_windows_desktop -- --ignored --exact --nocapture |",
            "Tee-Object -FilePath $log",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "if (!(Select-String -Path $log -SimpleMatch 'PASS: Windows desktop approval gates')) { throw 'Missing approval acceptance evidence' }",
        ],
        &[
            "$log = Join-Path $env:RUNNER_TEMP 'mission-control.log'",
            "cargo test --release --locked -p vela-core --lib tests::mission_control_isolates_three_worktrees -- --ignored --exact --nocapture |",
            "Tee-Object -FilePath $log",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "if (!(Select-String -Path $log -SimpleMatch 'PASS: Mission Control verified three worktrees')) { throw 'Missing Mission Control evidence' }",
        ],
        &[
            "$tools = Join-Path $env:RUNNER_TEMP 'browser-mcp'",
            "New-Item -ItemType Directory -Force $tools | Out-Null",
            "Copy-Item tools/browser-mcp/package.json, tools/browser-mcp/package-lock.json -Destination $tools",
            "npm ci --prefix $tools --ignore-scripts --no-audit --no-fund",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "$env:VELA_PLAYWRIGHT_CLI = Join-Path $tools 'node_modules/@playwright/mcp/cli.js'",
            "node \"$tools/node_modules/playwright/cli.js\" install chromium",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "cargo test --release --locked -p vela-core --lib live_playwright -- --ignored --nocapture",
        ],
    ]),
    ("wsl-smoke", &[
        &[
            "cargo build --locked -p vela-native",
        ],
        &[
            "cargo test --locked -p vela-core --lib --no-run",
        ],
        &[
            "wsl.exe --import VelaSmoke \"$env:RUNNER_TEMP\\VelaSmoke\" ubuntu.tar --version 2",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "cargo test --locked -p vela-core --lib live_wsl -- --ignored --nocapture",
        ],
    ]),
    ("checks", &[
        &[
            "for result in \"$REPO_CHECKS\" \"$NATIVE_LINUX\" \"$NATIVE_WINDOWS\" \"$WINDOWS_WORKTREES\" \"$ADE_HEADLESS\"; do",
            "if [ \"$result\" != \"success\" ]; then",
            "echo \"Required job failed: $result\"",
            "exit 1",
            "fi",
            "done",
            "if [ \"$WSL_SMOKE\" != \"success\" ] && [ \"$WSL_SMOKE\" != \"skipped\" ]; then",
            "echo \"Optional job failed: $WSL_SMOKE\"",
            "exit 1",
            "fi",
        ],
    ]),
];

const PINNED_RELEASE_RUN_SCRIPTS: &[(&str, &[&[&str]])] = &[
    ("prepare", &[
        &[
            "set -euo pipefail",
            "git fetch origin main --no-tags",
            "sha=\"$(git rev-parse HEAD)\"",
            "if ! git merge-base --is-ancestor \"$sha\" origin/main; then",
            "echo \"Target commit $sha is not on origin/main; merge to main first, then release from a main ref.\" >&2",
            "exit 1",
            "fi",
            "echo \"sha=$sha\" >> \"$GITHUB_OUTPUT\"",
        ],
        &[
            "set -euo pipefail",
            "cargo run --quiet --locked -p xtask -- check-versions",
            "cargo test --locked -p xtask",
            "python3 tools/test-verify-codex-acp-bundle.py",
        ],
        &[
            "set -euo pipefail",
            "git fetch origin '+refs/tags/*:refs/tags/*' --force",
            "existing=\"$(git tag --list 'v*' | tr '\\n' ' ')\"",
            "args=(resolve-release --channel \"${{ inputs.channel }}\" --existing-tags \"$existing\")",
            "base=\"${{ inputs.base_version }}\"",
            "if [ -n \"$base\" ]; then",
            "args+=(--base \"$base\")",
            "fi",
            "result=\"$(cargo run --quiet --locked -p xtask -- \"${args[@]}\")\"",
            "tag=\"$(printf '%s' \"$result\" | jq -r .tag)\"",
            "version=\"$(printf '%s' \"$result\" | jq -r .version)\"",
            "channel_name=\"$(printf '%s' \"$result\" | jq -r .channel)\"",
            "echo \"Resolved tag=$tag version=$version channel=$channel_name\"",
            "{",
            "echo \"tag=$tag\"",
            "echo \"version=$version\"",
            "echo \"channel=$channel_name\"",
            "} >> \"$GITHUB_OUTPUT\"",
        ],
    ]),
    ("ci-gates", &[
    ]),
    ("linux-core", &[
        &[
            "set -euo pipefail",
            "cargo build --release --locked -p vela-core --bin vela-wsl",
        ],
        &[
            "set -euo pipefail",
            "expected=\"vela-wsl ${{ needs.prepare.outputs.version }}\"",
            "output=\"$(./target/release/vela-wsl --version)\"",
            "test \"$output\" = \"$expected\" || { echo \"Expected '$expected', got '$output'\"; exit 1; }",
        ],
        &[
            "set -euo pipefail",
            "python3 - <<'PY'",
            "from pathlib import Path",
            "data = Path(\"target/release/vela-wsl\").read_bytes()",
            "stamp = b\"vela-wsl ${{ needs.prepare.outputs.version }}\\0\"",
            "if stamp not in data:",
            "raise SystemExit(\"ELF missing NUL-terminated version stamp\")",
            "print(\"ELF version stamp verified\")",
            "PY",
        ],
    ]),
    ("windows-portable", &[
        &[
            "pnpm --dir apps/web install --frozen-lockfile",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "pnpm --dir apps/web build",
        ],
        &[
            "cargo fmt --all -- --check",
        ],
        &[
            "cargo clippy --release --locked --workspace --all-targets -- -D warnings",
        ],
        &[
            "cargo build --release --locked -p vela-desktop -p vela-native && cargo build --release --locked -p vela-core --bin vela-mcp && cargo build --release --locked -p vela-core --features test-fixture --bin vela-test-model",
        ],
        &[
            "$log = Join-Path $env:RUNNER_TEMP 'windows-release-tests.log'",
            "# The runner merges cargo stderr (per-binary `Running ...`",
            "# headers) into the log so check-windows-smoke.py can",
            "# attribute passes to the vela-core lib tests.",
            "python tools/run-windows-release-tests.py $log",
            "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
            "python tools/check-windows-smoke.py $log",
        ],
        &[
            "cargo run --locked -p xtask -- build-portable --label \"${{ needs.prepare.outputs.version }}\"",
        ],
        &[
            "set -euo pipefail",
            "cargo run --locked -p xtask -- verify-zip \"release/vela-${RELEASE_VERSION}-win-x64.zip\" --version \"$RELEASE_VERSION\" --channel \"$RELEASE_CHANNEL\"",
        ],
    ]),
    ("publish", &[
        &[
            "set -euo pipefail",
            "folder=\"release/vela-${RELEASE_VERSION}-win-x64\"",
            "zip=\"${folder}.zip\"",
            "sha_asset=\"${zip}.sha256\"",
            "for f in \"$zip\" \"$sha_asset\"; do",
            "test -f \"$f\" || { echo \"Missing artifact: $f\" >&2; exit 1; }",
            "done",
            "# Ensure the tag points at the exact verified commit. Only create it",
            "# now, after CI and packaging have both passed.",
            "if tag_sha=\"$(gh api \"repos/${GITHUB_REPOSITORY}/git/ref/tags/${RELEASE_TAG}\" --jq .object.sha 2>/dev/null)\"; then",
            "commit_sha=\"$(gh api \"repos/${GITHUB_REPOSITORY}/commits/${RELEASE_TAG}\" --jq .sha)\"",
            "if [ \"$commit_sha\" != \"$RELEASE_SHA\" ]; then",
            "echo \"Tag $RELEASE_TAG already exists at $commit_sha, expected $RELEASE_SHA; refusing to move it.\" >&2",
            "exit 1",
            "fi",
            "echo \"Tag $RELEASE_TAG already exists at $RELEASE_SHA.\"",
            "else",
            "gh api -X POST \"repos/${GITHUB_REPOSITORY}/git/refs\" \\",
            "-f \"ref=refs/tags/${RELEASE_TAG}\" \\",
            "-f \"sha=${RELEASE_SHA}\" > /dev/null",
            "echo \"Created tag $RELEASE_TAG at $RELEASE_SHA.\"",
            "fi",
            "if [ \"$RELEASE_CHANNEL\" = \"preview\" ]; then",
            "header=\"> **尝鲜版（Beta）**：与稳定版完全隔离，可同时安装运行。程序为 Vela-Preview.exe，默认数据目录为 %USERPROFILE%\\\\.vela-preview（可与稳定版 %USERPROFILE%\\\\.vela 并行使用）。未经完整真机验收，仅供尝鲜。\"",
            "channel_flags=(--prerelease --latest=false)",
            "title=\"Vela ${RELEASE_VERSION}（尝鲜版）\"",
            "else",
            "header=\"> **稳定版（Stable）**：默认数据目录为 %USERPROFILE%\\\\.vela。本次发布以全量 CI 与打包自动验收通过为准，真机交互验收情况以正文披露为准。\"",
            "channel_flags=(--latest)",
            "title=\"Vela ${RELEASE_VERSION}\"",
            "fi",
            "view_err=\"$(mktemp)\"",
            "if gh release view \"$RELEASE_TAG\" > /dev/null 2>\"$view_err\"; then",
            "echo \"Release $RELEASE_TAG already exists; completing missing assets only.\"",
            "assets_json=\"$(gh release view \"$RELEASE_TAG\" --json assets,isDraft --jq '(.isDraft|tostring), (.assets[] | [.state, .name, .url] | @tsv)')\"",
            "is_draft=\"$(printf '%s\\n' \"$assets_json\" | sed -n '1p')\"",
            "existing_lines=\"$(printf '%s\\n' \"$assets_json\" | tail -n +3)\"",
            "for asset in \"$zip\" \"$sha_asset\"; do",
            "base=\"$(basename \"$asset\")\"",
            "uploaded=\"\"",
            "while IFS=\"$(printf '\\t')\" read -r state name url; do",
            "[ \"$name\" = \"$base\" ] || continue",
            "if [ \"$state\" = \"uploaded\" ]; then",
            "uploaded=1",
            "else",
            "gh api -X DELETE \"repos/${GITHUB_REPOSITORY}/releases/assets/${url##*/}\"",
            "fi",
            "done <<< \"$existing_lines\"",
            "if [ -z \"$uploaded\" ]; then",
            "gh release upload \"$RELEASE_TAG\" \"$asset\"",
            "fi",
            "done",
            "if [ \"$is_draft\" = \"true\" ]; then",
            "gh release edit \"$RELEASE_TAG\" --draft=false",
            "fi",
            "elif grep -qi \"release not found\" \"$view_err\"; then",
            "gh release create \"$RELEASE_TAG\" \\",
            "\"$zip\" \"$sha_asset\" \\",
            "--title \"$title\" \\",
            "--generate-notes \\",
            "--notes \"$header\" \\",
            "--target \"$RELEASE_SHA\" \\",
            "\"${channel_flags[@]}\"",
            "else",
            "cat \"$view_err\" >&2",
            "echo \"gh release view $RELEASE_TAG failed for a reason other than not found; aborting.\" >&2",
            "exit 1",
            "fi",
        ],
    ]),
];

const PINNED_ACCEPTANCE_RUN_SCRIPTS: &[(&str, &[&[&str]])] = &[(
    "isolated-backend",
    &[
        &["cargo fetch --locked --target x86_64-pc-windows-msvc"],
        &[
            "$ErrorActionPreference = 'Stop'",
            "$log = Join-Path $env:RUNNER_TEMP 'vela-worktree-acceptance.log'",
            ".\\tools\\test-windows-orchestration.ps1 -ConfirmIsolatedRunner 2>&1 |",
            "Tee-Object -FilePath $log",
        ],
    ],
)];

/// Enforce PINNED_*_RUN_SCRIPTS for one workflow document: the
/// job set must match exactly (a new job could run unguarded
/// scripts; a removed job is a deleted gate), and each job's
/// `run:` scripts must match the pin in order, line for line.
/// A non-string `run:` is rejected rather than read as empty.
fn check_pinned_run_scripts(
    label: &str,
    doc: &YamlValue,
    expected: &[(&str, &[&[&str]])],
) -> Result<()> {
    let jobs_map = yget(doc, "jobs")
        .and_then(YamlValue::as_mapping)
        .with_context(|| format!("{label} jobs must be a mapping"))?;
    let actual_jobs: BTreeSet<&str> = jobs_map.keys().filter_map(YamlValue::as_str).collect();
    let expected_jobs: BTreeSet<&str> = expected.iter().map(|(name, _)| *name).collect();
    if jobs_map.len() != expected.len() || actual_jobs != expected_jobs {
        bail!(
            "{label} job set must match the pinned gate jobs exactly; got {actual_jobs:?}, want {expected_jobs:?}"
        );
    }
    for (job_name, expected_scripts) in expected {
        let job_val = job(doc, job_name, label)?;
        let mut actual_scripts: Vec<Vec<String>> = Vec::new();
        for step in steps(job_val, job_name)? {
            if let Some(run) = yget(step, "run") {
                let Some(run) = run.as_str() else {
                    bail!("{label} job `{job_name}` run script must be a string");
                };
                actual_scripts.push(normalized_script(run));
            }
        }
        let expected_scripts: Vec<Vec<String>> = expected_scripts
            .iter()
            .map(|script| script.iter().map(|line| (*line).to_owned()).collect())
            .collect();
        if actual_scripts != expected_scripts {
            bail!(
                "{label} job `{job_name}` run scripts must match the pinned gate scripts exactly (update PINNED_*_RUN_SCRIPTS in the same PR as any workflow script change); got: {actual_scripts:?}"
            );
        }
    }
    Ok(())
}

fn check_release_workflow_docs(
    release_text: &str,
    ci_text: &str,
    acceptance_text: &str,
) -> Result<()> {
    let release = parse_yaml(release_text, "release.yml")?;
    let ci = parse_yaml(ci_text, "ci.yml")?;
    let acceptance = parse_yaml(acceptance_text, "windows-worktree-acceptance.yml")?;

    for (label, doc, pinned) in [
        ("release.yml", &release, PINNED_RELEASE_RUN_SCRIPTS),
        ("ci.yml", &ci, PINNED_CI_RUN_SCRIPTS),
        (
            "windows-worktree-acceptance.yml",
            &acceptance,
            PINNED_ACCEPTANCE_RUN_SCRIPTS,
        ),
    ] {
        // Structural pin first: any gated script content change
        // fails here regardless of spelling (see the pin tables).
        check_pinned_run_scripts(label, doc, pinned)?;
        if !permissions_exactly(doc, "read") {
            bail!("{label} top-level permissions must be exactly contents: read");
        }
        if let Some(concurrency) = yget(doc, "concurrency") {
            let serialized = serde_yaml::to_string(concurrency)?;
            if serialized.contains("github.workflow") {
                bail!("{label} concurrency must not key on github.workflow");
            }
        }

        // A `defaults.run.shell` override can turn every `run:` in the
        // workflow into a no-op while all textual checks still pass.
        if yget(doc, "defaults").is_some() {
            bail!("{label} must not set top-level defaults (shell override bypass)");
        }
        // Top-level env reaches every job: `env: { RUSTFLAGS:
        // --cap-lints=allow }` there silences clippy everywhere
        // while every command still runs. Job/step env is an
        // allowlist (check_env_guards); top-level env is banned.
        if yget(doc, "env").is_some() {
            bail!("{label} must not set top-level env");
        }
        let jobs_map = yget(doc, "jobs")
            .and_then(YamlValue::as_mapping)
            .with_context(|| format!("{label} jobs must be a mapping"))?;
        for (job_key, job_val) in jobs_map {
            let job_name = job_key.as_str().unwrap_or("<non-string>");
            // Job permissions, when present, are exact too: only
            // release `publish` may hold contents: write, every
            // other job at most exactly contents: read (no extra
            // write scopes beside it, no read-all/write-all).
            if yget(job_val, "permissions").is_some() {
                let level = if label == "release.yml" && job_name == "publish" {
                    "write"
                } else {
                    "read"
                };
                if !permissions_exactly(job_val, level) {
                    bail!("{label} job `{job_name}` permissions must be exactly contents: {level}");
                }
            }
            check_job_execution_guards(label, job_name, job_val)?;
            check_env_guards(label, job_name, job_val, "job")?;
            // Duplicate step ids make `steps.<id>.outputs`
            // ambiguous: a second `id: verify` step writing an old
            // sha would overwrite the pinned prepare outputs.
            let mut step_ids = BTreeSet::new();
            for step in steps(job_val, job_name)? {
                if let Some(id) = yget(step, "id").and_then(YamlValue::as_str) {
                    if !step_ids.insert(id.to_owned()) {
                        bail!("{label} job `{job_name}` has duplicate step id `{id}`");
                    }
                }
                check_step_execution_guards(label, job_name, job_val, step)?;
                check_action_with(label, job_name, step)?;
                let uses = step_uses(step);
                if uses.starts_with("./") || uses.starts_with("docker://") {
                    bail!(
                        "{label} job `{job_name}` step must not use a local/docker action `{uses}`"
                    );
                }
                if is_checkout_step(step) && !step_persist_credentials_is_false(step) {
                    bail!("{label} job `{job_name}` checkout must set persist-credentials: false");
                }
                for line in step_run(step).lines() {
                    let line = line.trim();
                    if (line.starts_with("npm install") || line.starts_with("npm ci"))
                        && !line.contains("--ignore-scripts")
                    {
                        bail!(
                            "{label} job `{job_name}` runs npm install/ci without --ignore-scripts: {line}"
                        );
                    }
                }
            }
        }
    }

    // CI itself is the release gate, so its structure is guarded as
    // strictly as release.yml: every required job must exist, the
    // aggregator must need all of them, and the commands that make
    // each job meaningful must run inside that job (issue #293).
    // Deleting a job, adding `continue-on-error` / `if: false`, or
    // moving a required command into a job that does not gate the
    // release must fail here instead of silently weakening the gate.
    let ci_on = yget(&ci, "on").context("ci.yml missing on")?;
    for trigger in ["workflow_call", "workflow_dispatch", "pull_request", "push"] {
        if yget(ci_on, trigger).is_none() {
            bail!("ci.yml must declare on.{trigger}");
        }
    }
    // Trigger filters can stop PR/push CI from ever starting
    // (`branches: [nonexistent]`, `paths:` that never match), so
    // pull_request/push may carry exactly `branches: [main]`.
    for trigger in ["pull_request", "push"] {
        let node = yget(ci_on, trigger).context("ci trigger")?;
        let mapping = node
            .as_mapping()
            .with_context(|| format!("ci.yml on.{trigger} must be a mapping"))?;
        let branches: Vec<&str> = yget(node, "branches")
            .and_then(YamlValue::as_sequence)
            .map(|list| list.iter().filter_map(YamlValue::as_str).collect())
            .unwrap_or_default();
        if mapping.len() != 1 || branches != ["main"] {
            bail!("ci.yml on.{trigger} must be exactly branches: [main]");
        }
    }
    if yget(&acceptance, "on")
        .and_then(|on| yget(on, "workflow_call"))
        .is_none()
    {
        bail!("windows-worktree-acceptance.yml must declare on.workflow_call");
    }

    // Security-relevant tooling must stay wired into CI: the bundle
    // verifier tests run on Linux, and the live-ACP acceptance script
    // is at least syntax-checked on Windows, so neither can rot until
    // acceptance day (issue #177). The WebView smoke CDP fallback tests
    // (issue #183), the Windows smoke checker tests (issue #184) and the
    // UIA fallback script syntax check (issue #185) are guarded the
    // same way, each inside the job that actually runs it.
    let ci_required: &[(&str, &[&str])] = &[
        (
            "repo-checks",
            &[
                "cargo run --locked -p xtask -- check-release-workflow",
                "cargo run --locked -p xtask -- check-versions",
                "cargo run --locked -p xtask -- check-workflow-pins",
                "cargo run --locked -p xtask -- check-ipc-contract",
                "cargo run --locked -p xtask -- check-verify-config",
                "cargo test --locked -p xtask",
                "python3 tools/test-verify-codex-acp-bundle.py",
                "python3 tools/test-check-windows-smoke.py",
            ],
        ),
        ("native-linux", &["cargo test --locked -p vela-core"]),
        (
            "ade-headless",
            &[
                "node --test apps/web/tests/windows-webview.test.cjs",
                "pnpm --dir apps/web install --frozen-lockfile",
                "pnpm --dir apps/web build",
                "cargo build --locked -p vela-core --example task_graph_headless",
                "node apps/web/tests/ade-browser.cjs",
            ],
        ),
        (
            "native-windows",
            &[
                "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-windows-live-acp.ps1').Path, [ref]$tokens, [ref]$errors)",
                "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-webview-accessibility.ps1').Path, [ref]$tokens, [ref]$errors)",
                "pnpm --dir apps/web install --frozen-lockfile",
                "pnpm --dir apps/web typecheck",
                "pnpm --dir apps/web test",
                "pnpm --dir apps/web build",
                "cargo fmt --all -- --check",
                "cargo clippy --release --locked --workspace --all-targets -- -D warnings",
                "cargo build --release --locked -p vela-desktop -p vela-native && cargo build --release --locked -p vela-core --bin vela-mcp && cargo build --release --locked -p vela-core --features test-fixture --bin vela-test-model",
                "python tools/run-windows-release-tests.py",
                "python tools/check-windows-smoke.py",
                "node apps/web/tests/windows-webview.cjs",
                "cargo test --release --locked -p vela-core --lib tests::approval_controls_gate_builtin_tools_in_windows_desktop -- --ignored --exact --nocapture",
                "cargo test --release --locked -p vela-core --lib tests::mission_control_isolates_three_worktrees -- --ignored --exact --nocapture",
            ],
        ),
        (
            "wsl-smoke",
            &["cargo test --locked -p vela-core --lib live_wsl"],
        ),
    ];
    for (job_name, required) in ci_required {
        require_job_commands(&ci, "ci.yml", job_name, required)?;
    }
    require_step_script_by_name(
        &ci,
        "ci.yml",
        "native-windows",
        "Check PowerShell acceptance script syntax",
        &[
            "$tokens = $null",
            "$errors = $null",
            "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-windows-live-acp.ps1').Path, [ref]$tokens, [ref]$errors)",
            "if ($errors.Count -gt 0) { throw \"Parse errors in tools/test-windows-live-acp.ps1: $($errors[0].Message)\" }",
            "$tokens = $null",
            "$errors = $null",
            "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-webview-accessibility.ps1').Path, [ref]$tokens, [ref]$errors)",
            "if ($errors.Count -gt 0) { throw \"Parse errors in tools/test-webview-accessibility.ps1: $($errors[0].Message)\" }",
        ],
    )?;
    // The aggregator script is pinned whole: needle presence would
    // survive deleting the loop's `exit 1` or reassigning a result
    // variable before the loop.
    require_step_script(
        &ci,
        "ci.yml",
        "checks",
        None,
        &[
            "for result in \"$REPO_CHECKS\" \"$NATIVE_LINUX\" \"$NATIVE_WINDOWS\" \"$WINDOWS_WORKTREES\" \"$ADE_HEADLESS\"; do",
            "if [ \"$result\" != \"success\" ]; then",
            "echo \"Required job failed: $result\"",
            "exit 1",
            "fi",
            "done",
            "if [ \"$WSL_SMOKE\" != \"success\" ] && [ \"$WSL_SMOKE\" != \"skipped\" ]; then",
            "echo \"Optional job failed: $WSL_SMOKE\"",
            "exit 1",
            "fi",
        ],
    )?;
    // The reusable-workflow job has no steps of its own; pin where it
    // points and guard the workflow it calls below.
    let windows_worktrees = job(&ci, "windows-worktrees", "ci.yml")?;
    if yget(windows_worktrees, "uses").and_then(YamlValue::as_str)
        != Some("./.github/workflows/windows-worktree-acceptance.yml")
    {
        bail!("ci.yml windows-worktrees must call windows-worktree-acceptance.yml");
    }
    require_job_commands(
        &acceptance,
        "windows-worktree-acceptance.yml",
        "isolated-backend",
        &[
            "cargo fetch --locked --target x86_64-pc-windows-msvc",
            "test-windows-orchestration.ps1 -ConfirmIsolatedRunner",
        ],
    )?;
    // The aggregator is what branch protection and the release gate
    // ultimately observe; it must wait for every required job and
    // must itself always run to report their results.
    require_needs(
        &ci,
        "ci.yml",
        "checks",
        &[
            "repo-checks",
            "native-linux",
            "native-windows",
            "windows-worktrees",
            "ade-headless",
            "wsl-smoke",
        ],
    )?;
    require_needs(&ci, "ci.yml", "wsl-smoke", &["native-linux"])?;
    let checks_job = job(&ci, "checks", "ci.yml")?;
    if condition_text(yget(checks_job, "if")).as_deref() != Some("always()") {
        bail!("ci.yml checks job must run with if: always()");
    }
    let wsl_job = job(&ci, "wsl-smoke", "ci.yml")?;
    if condition_text(yget(wsl_job, "if")).as_deref() != Some(DISPATCH_ONLY_IF) {
        bail!("ci.yml wsl-smoke job must keep its workflow_dispatch-only condition");
    }
    // The aggregator only means something if its env really carries
    // each needed job's result; literal `success` values (or a step
    // env shadowing them) would make checks always green.
    let checks_env = yget(checks_job, "env")
        .and_then(YamlValue::as_mapping)
        .context("ci.yml checks job must set env from needs results")?;
    let expected_env: [(&str, &str); 6] = [
        ("REPO_CHECKS", "${{ needs.repo-checks.result }}"),
        ("NATIVE_LINUX", "${{ needs.native-linux.result }}"),
        ("NATIVE_WINDOWS", "${{ needs.native-windows.result }}"),
        ("WINDOWS_WORKTREES", "${{ needs.windows-worktrees.result }}"),
        ("ADE_HEADLESS", "${{ needs.ade-headless.result }}"),
        ("WSL_SMOKE", "${{ needs.wsl-smoke.result }}"),
    ];
    if checks_env.len() != expected_env.len() {
        bail!("ci.yml checks env must contain exactly the six needs results");
    }
    for (key, expected) in expected_env {
        let actual = checks_env
            .get(YamlValue::String(key.to_owned()))
            .and_then(YamlValue::as_str);
        if actual != Some(expected) {
            bail!("ci.yml checks env {key} must be {expected}, got {actual:?}");
        }
    }
    for step in steps(checks_job, "checks")? {
        if let Some(step_env) = yget(step, "env").and_then(YamlValue::as_mapping) {
            for (key, _) in expected_env {
                if step_env.get(YamlValue::String(key.to_owned())).is_some() {
                    bail!("ci.yml checks step must not shadow env {key}");
                }
            }
        }
    }

    let mut write_jobs = Vec::new();
    let jobs_map = yget(&release, "jobs")
        .and_then(YamlValue::as_mapping)
        .context("release jobs mapping")?;
    for (key, val) in jobs_map {
        let name = key.as_str().unwrap_or("");
        if has_write_permission(val) {
            write_jobs.push(name.to_owned());
        }
    }
    if write_jobs != vec!["publish".to_owned()] {
        bail!("only `publish` may hold write permissions, found: {write_jobs:?}");
    }

    let prepare = job(&release, "prepare", "release.yml")?;
    if job_mentions_secrets(prepare)? {
        bail!("prepare job must not reference secrets");
    }
    // Outputs must map exactly to the verify/meta steps: a literal
    // old sha here would point the allowlisted checkout ref and
    // the publish target at old code while every gate stays green.
    let prepare_outputs = yget(prepare, "outputs")
        .and_then(YamlValue::as_mapping)
        .context("prepare job must publish resolved version outputs")?;
    let expected_outputs: [(&str, &str); 4] = [
        ("sha", "${{ steps.verify.outputs.sha }}"),
        ("tag", "${{ steps.meta.outputs.tag }}"),
        ("version", "${{ steps.meta.outputs.version }}"),
        ("channel", "${{ steps.meta.outputs.channel }}"),
    ];
    if prepare_outputs.len() != expected_outputs.len() {
        bail!("prepare outputs must be exactly sha/tag/version/channel");
    }
    for (key, expected) in expected_outputs {
        let actual = prepare_outputs
            .get(YamlValue::String(key.to_owned()))
            .and_then(YamlValue::as_str);
        if actual != Some(expected) {
            bail!("prepare output {key} must be {expected}, got {actual:?}");
        }
    }
    // The verify/meta scripts are pinned whole for the same
    // reason: substring presence survives echoing the commands.
    require_step_script(
        &release,
        "release.yml",
        "prepare",
        Some("verify"),
        &[
            "set -euo pipefail",
            "git fetch origin main --no-tags",
            "sha=\"$(git rev-parse HEAD)\"",
            "if ! git merge-base --is-ancestor \"$sha\" origin/main; then",
            "echo \"Target commit $sha is not on origin/main; merge to main first, then release from a main ref.\" >&2",
            "exit 1",
            "fi",
            "echo \"sha=$sha\" >> \"$GITHUB_OUTPUT\"",
        ],
    )?;
    require_step_script(
        &release,
        "release.yml",
        "prepare",
        Some("meta"),
        &[
            "set -euo pipefail",
            "git fetch origin '+refs/tags/*:refs/tags/*' --force",
            "existing=\"$(git tag --list 'v*' | tr '\\n' ' ')\"",
            "args=(resolve-release --channel \"${{ inputs.channel }}\" --existing-tags \"$existing\")",
            "base=\"${{ inputs.base_version }}\"",
            "if [ -n \"$base\" ]; then",
            "args+=(--base \"$base\")",
            "fi",
            "result=\"$(cargo run --quiet --locked -p xtask -- \"${args[@]}\")\"",
            "tag=\"$(printf '%s' \"$result\" | jq -r .tag)\"",
            "version=\"$(printf '%s' \"$result\" | jq -r .version)\"",
            "channel_name=\"$(printf '%s' \"$result\" | jq -r .channel)\"",
            "echo \"Resolved tag=$tag version=$version channel=$channel_name\"",
            "{",
            "echo \"tag=$tag\"",
            "echo \"version=$version\"",
            "echo \"channel=$channel_name\"",
            "} >> \"$GITHUB_OUTPUT\"",
        ],
    )?;

    require_job_commands(
        &release,
        "release.yml",
        "prepare",
        &[
            "cargo run --quiet --locked -p xtask -- check-versions",
            "cargo test --locked -p xtask",
            "python3 tools/test-verify-codex-acp-bundle.py",
        ],
    )?;

    // The full needs chain is the release gate: packaging must wait
    // for the CI gates and the Linux core, and publishing must wait
    // for packaging. Dropping any link lets a release ship without
    // the stage it skipped (issue #293).
    require_needs(&release, "release.yml", "ci-gates", &["prepare"])?;
    require_needs(
        &release,
        "release.yml",
        "linux-core",
        &["prepare", "ci-gates"],
    )?;
    require_needs(
        &release,
        "release.yml",
        "windows-portable",
        &["prepare", "linux-core"],
    )?;
    require_needs(
        &release,
        "release.yml",
        "publish",
        &["prepare", "windows-portable"],
    )?;
    let ci_gates = job(&release, "ci-gates", "release.yml")?;
    if yget(ci_gates, "uses").and_then(YamlValue::as_str) != Some("./.github/workflows/ci.yml") {
        bail!("ci-gates must call ./.github/workflows/ci.yml");
    }

    let windows = job(&release, "windows-portable", "release.yml")?;
    require_job_commands(
        &release,
        "release.yml",
        "windows-portable",
        &[
            "pnpm --dir apps/web install --frozen-lockfile",
            "pnpm --dir apps/web build",
            "cargo fmt --all -- --check",
            "cargo clippy --release --locked --workspace --all-targets -- -D warnings",
            "cargo build --release --locked -p vela-desktop -p vela-native && cargo build --release --locked -p vela-core --bin vela-mcp && cargo build --release --locked -p vela-core --features test-fixture --bin vela-test-model",
            "python tools/run-windows-release-tests.py",
            "python tools/check-windows-smoke.py",
            "cargo run --locked -p xtask -- build-portable",
            "cargo run --locked -p xtask -- verify-zip",
        ],
    )?;
    if job_mentions_secrets(windows)? {
        bail!("windows-portable build job must not reference secrets");
    }
    let windows_runs: String = steps(windows, "windows-portable")?
        .iter()
        .map(|s| step_run(s))
        .collect::<Vec<_>>()
        .join("\n");
    if windows_runs.contains("docs/release/") {
        bail!("release must not require pre-existing docs/release notes files");
    }

    require_job_commands(
        &release,
        "release.yml",
        "linux-core",
        &[
            "cargo build --release --locked -p vela-core --bin vela-wsl",
            "output=\"$(./target/release/vela-wsl --version)\"",
            "test \"$output\" = \"$expected\"",
        ],
    )?;

    let publish = job(&release, "publish", "release.yml")?;
    let publish_steps = steps(publish, "publish")?;
    let mut publish_runs = String::new();
    for step in &publish_steps {
        let run = step_run(step);
        for forbidden in ["cargo ", "pnpm ", "npm ", "rustc "] {
            if run.contains(forbidden) {
                bail!("publish job must not execute build tools (`{forbidden}`)");
            }
        }
        publish_runs.push_str(run);
        publish_runs.push('\n');
    }
    // Exact trimmed lines, not substrings: an echo mentioning
    // --prerelease must not satisfy the publish shape.
    let publish_lines: Vec<&str> = publish_runs.lines().map(str::trim).collect();
    for required in [
        "channel_flags=(--prerelease --latest=false)",
        "channel_flags=(--latest)",
        "gh release create \"$RELEASE_TAG\" \\",
        "--generate-notes \\",
        "--target \"$RELEASE_SHA\" \\",
    ] {
        if !publish_lines.contains(&required) {
            bail!("publish job must contain exact line `{required}`");
        }
    }
    // The publish script is pinned whole: exact-line presence
    // survives reassigning channel_flags after the conditional
    // or wrapping `gh release create` in a never-true block.
    require_step_script_by_name(
        &release,
        "release.yml",
        "publish",
        "Publish release",
        &[
            "set -euo pipefail",
            "folder=\"release/vela-${RELEASE_VERSION}-win-x64\"",
            "zip=\"${folder}.zip\"",
            "sha_asset=\"${zip}.sha256\"",
            "for f in \"$zip\" \"$sha_asset\"; do",
            "test -f \"$f\" || { echo \"Missing artifact: $f\" >&2; exit 1; }",
            "done",
            "# Ensure the tag points at the exact verified commit. Only create it",
            "# now, after CI and packaging have both passed.",
            "if tag_sha=\"$(gh api \"repos/${GITHUB_REPOSITORY}/git/ref/tags/${RELEASE_TAG}\" --jq .object.sha 2>/dev/null)\"; then",
            "commit_sha=\"$(gh api \"repos/${GITHUB_REPOSITORY}/commits/${RELEASE_TAG}\" --jq .sha)\"",
            "if [ \"$commit_sha\" != \"$RELEASE_SHA\" ]; then",
            "echo \"Tag $RELEASE_TAG already exists at $commit_sha, expected $RELEASE_SHA; refusing to move it.\" >&2",
            "exit 1",
            "fi",
            "echo \"Tag $RELEASE_TAG already exists at $RELEASE_SHA.\"",
            "else",
            "gh api -X POST \"repos/${GITHUB_REPOSITORY}/git/refs\" \\",
            "-f \"ref=refs/tags/${RELEASE_TAG}\" \\",
            "-f \"sha=${RELEASE_SHA}\" > /dev/null",
            "echo \"Created tag $RELEASE_TAG at $RELEASE_SHA.\"",
            "fi",
            "if [ \"$RELEASE_CHANNEL\" = \"preview\" ]; then",
            "header=\"> **尝鲜版（Beta）**：与稳定版完全隔离，可同时安装运行。程序为 Vela-Preview.exe，默认数据目录为 %USERPROFILE%\\\\.vela-preview（可与稳定版 %USERPROFILE%\\\\.vela 并行使用）。未经完整真机验收，仅供尝鲜。\"",
            "channel_flags=(--prerelease --latest=false)",
            "title=\"Vela ${RELEASE_VERSION}（尝鲜版）\"",
            "else",
            "header=\"> **稳定版（Stable）**：默认数据目录为 %USERPROFILE%\\\\.vela。本次发布以全量 CI 与打包自动验收通过为准，真机交互验收情况以正文披露为准。\"",
            "channel_flags=(--latest)",
            "title=\"Vela ${RELEASE_VERSION}\"",
            "fi",
            "view_err=\"$(mktemp)\"",
            "if gh release view \"$RELEASE_TAG\" > /dev/null 2>\"$view_err\"; then",
            "echo \"Release $RELEASE_TAG already exists; completing missing assets only.\"",
            "assets_json=\"$(gh release view \"$RELEASE_TAG\" --json assets,isDraft --jq '(.isDraft|tostring), (.assets[] | [.state, .name, .url] | @tsv)')\"",
            "is_draft=\"$(printf '%s\\n' \"$assets_json\" | sed -n '1p')\"",
            "existing_lines=\"$(printf '%s\\n' \"$assets_json\" | tail -n +3)\"",
            "for asset in \"$zip\" \"$sha_asset\"; do",
            "base=\"$(basename \"$asset\")\"",
            "uploaded=\"\"",
            "while IFS=\"$(printf '\\t')\" read -r state name url; do",
            "[ \"$name\" = \"$base\" ] || continue",
            "if [ \"$state\" = \"uploaded\" ]; then",
            "uploaded=1",
            "else",
            "gh api -X DELETE \"repos/${GITHUB_REPOSITORY}/releases/assets/${url##*/}\"",
            "fi",
            "done <<< \"$existing_lines\"",
            "if [ -z \"$uploaded\" ]; then",
            "gh release upload \"$RELEASE_TAG\" \"$asset\"",
            "fi",
            "done",
            "if [ \"$is_draft\" = \"true\" ]; then",
            "gh release edit \"$RELEASE_TAG\" --draft=false",
            "fi",
            "elif grep -qi \"release not found\" \"$view_err\"; then",
            "gh release create \"$RELEASE_TAG\" \\",
            "\"$zip\" \"$sha_asset\" \\",
            "--title \"$title\" \\",
            "--generate-notes \\",
            "--notes \"$header\" \\",
            "--target \"$RELEASE_SHA\" \\",
            "\"${channel_flags[@]}\"",
            "else",
            "cat \"$view_err\" >&2",
            "echo \"gh release view $RELEASE_TAG failed for a reason other than not found; aborting.\" >&2",
            "exit 1",
            "fi",
        ],
    )?;
    // The publish step env is pinned exactly: RELEASE_SHA (and
    // tag/version/channel) must be the prepare-verified outputs,
    // not a literal old commit the tag/release would target
    // while the assets come from the new zip. No other publish
    // step (or the job) may carry env at all.
    if yget(publish, "env").is_some() {
        bail!("publish job must not set job-level env");
    }
    let env_steps: Vec<&YamlValue> = publish_steps
        .iter()
        .copied()
        .filter(|step| yget(step, "env").is_some())
        .collect();
    if env_steps.len() != 1 {
        bail!("publish job must have exactly one step with env");
    }
    let publish_step = env_steps[0];
    if !step_run(publish_step).contains("gh release create") {
        bail!("publish env must sit on the gh release create step");
    }
    let mut expected_env: Vec<(String, String)> = [
        ("GH_TOKEN", "${{ github.token }}"),
        ("GH_REPO", "${{ github.repository }}"),
        ("RELEASE_TAG", "${{ needs.prepare.outputs.tag }}"),
        ("RELEASE_VERSION", "${{ needs.prepare.outputs.version }}"),
        ("RELEASE_CHANNEL", "${{ needs.prepare.outputs.channel }}"),
        ("RELEASE_SHA", "${{ needs.prepare.outputs.sha }}"),
    ]
    .iter()
    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
    .collect();
    expected_env.sort();
    let actual_env = mapping_entries(publish_step, "env");
    if actual_env != expected_env {
        bail!(
            "publish step env must match the pinned prepare outputs exactly; got: {actual_env:?}"
        );
    }
    Ok(())
}

/// Floating refs (`actions/checkout@v4`, `rust-toolchain@nightly`,
/// `windows-latest`, pnpm `11`) let a green tree go red, or a release
/// become unreproducible, with no code change at all. Every action is
/// pinned to a full commit SHA, every toolchain to an exact version,
/// and Dependabot proposes the bumps as reviewable PRs instead.
fn check_workflow_pins() -> Result<()> {
    let root = workspace_root()?;
    let workflows = root.join(".github/workflows");
    let mut names: Vec<PathBuf> = fs::read_dir(&workflows)
        .with_context(|| format!("read {}", workflows.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            matches!(
                path.extension().and_then(OsStr::to_str),
                Some("yml" | "yaml")
            )
        })
        .collect();
    names.sort();
    if names.is_empty() {
        bail!("no workflow files under {}", workflows.display());
    }
    let mut pnpm_versions: Vec<String> = Vec::new();
    for path in &names {
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("workflow");
        pnpm_versions.extend(check_workflow_pins_text(name, &text)?);
    }
    let dependabot_path = root.join(".github/dependabot.yml");
    let dependabot = fs::read_to_string(&dependabot_path)
        .with_context(|| format!("read {}", dependabot_path.display()))?;
    check_dependabot_text(&dependabot)?;
    let nvmrc = fs::read_to_string(root.join(".nvmrc")).context("read .nvmrc")?;
    if !is_exact_version(nvmrc.trim()) {
        bail!(".nvmrc must pin an exact Node version (x.y.z), got {nvmrc:?}");
    }
    let package = fs::read_to_string(root.join("apps/web/package.json"))
        .context("read apps/web/package.json")?;
    let manager = package
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"packageManager\": \"pnpm@"))
        .and_then(|rest| rest.split('"').next())
        .context("apps/web/package.json must pin packageManager pnpm@x.y.z")?;
    if !is_exact_version(manager) {
        bail!("packageManager must pin an exact pnpm version, got pnpm@{manager}");
    }
    if pnpm_versions.iter().any(|version| version != manager) {
        bail!(
            "workflow pnpm version(s) {pnpm_versions:?} must match              packageManager pnpm@{manager}"
        );
    }
    Ok(())
}

fn is_exact_version(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
}

fn is_pinned_toolchain(value: &str) -> bool {
    if is_exact_version(value) {
        return true;
    }
    let Some(date) = value.strip_prefix("nightly-") else {
        return false;
    };
    let parts: Vec<&str> = date.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts
            .iter()
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()))
}

/// Every `uses:` value in the parsed YAML must be a local path or
/// pinned to a full commit SHA. Walking the parsed tree (instead
/// of scanning lines for a `uses:` prefix) also catches flow-style
/// steps (`- {uses: actions/checkout@v4, ...}`), quoted keys
/// (`"uses": ...`) and spaced keys (`uses : ...`), which a line
/// scan silently missed (PR #439 round 16).
fn check_uses_pinned(name: &str, node: &YamlValue) -> Result<()> {
    match node {
        YamlValue::Mapping(map) => {
            for (key, value) in map {
                if key.as_str() == Some("uses") {
                    let Some(uses) = value.as_str() else {
                        bail!("{name} uses value must be a string");
                    };
                    if !uses.starts_with("./") {
                        let pinned = uses.rsplit_once('@').is_some_and(|(_, reference)| {
                            reference.len() == 40
                                && reference.chars().all(|ch| ch.is_ascii_hexdigit())
                        });
                        if !pinned {
                            bail!("{name} action must be pinned to a full commit SHA: {uses}");
                        }
                    }
                }
                check_uses_pinned(name, value)?;
            }
            Ok(())
        }
        YamlValue::Sequence(items) => {
            for item in items {
                check_uses_pinned(name, item)?;
            }
            Ok(())
        }
        YamlValue::Tagged(tagged) => check_uses_pinned(name, &tagged.value),
        _ => Ok(()),
    }
}

/// Returns the pnpm versions the workflow pins, for cross-checking
/// against `packageManager`.
fn check_workflow_pins_text(name: &str, text: &str) -> Result<Vec<String>> {
    let doc = parse_yaml(text, name)?;
    check_uses_pinned(name, &doc)?;
    let mut pnpm_versions = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim().trim_start_matches("- ").trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let at = format!("{name}:{}", index + 1);
        if let Some(value) = trimmed.strip_prefix("uses:") {
            let value = value.trim();
            if value.starts_with("./") {
                continue;
            }
            let pinned = value.rsplit_once('@').is_some_and(|(_, reference)| {
                let sha = reference.split_whitespace().next().unwrap_or("");
                sha.len() == 40 && sha.chars().all(|ch| ch.is_ascii_hexdigit())
            });
            if !pinned {
                bail!("{at} action must be pinned to a full commit SHA: {value}");
            }
        }
        if let Some(value) = trimmed.strip_prefix("runs-on:") {
            if value.trim().ends_with("-latest") {
                bail!("{at} runner must be pinned, not floating: {}", value.trim());
            }
        }
        for key in ["toolchain:", "RUSTUP_TOOLCHAIN:"] {
            if let Some(value) = trimmed.strip_prefix(key) {
                if !is_pinned_toolchain(value.trim()) {
                    bail!(
                        "{at} Rust toolchain must be exact (x.y.z or                          nightly-YYYY-MM-DD): {}",
                        value.trim()
                    );
                }
            }
        }
        if let Some(value) = trimmed.strip_prefix("node-version:") {
            if !is_exact_version(value.trim()) {
                bail!("{at} node-version must be exact (x.y.z): {}", value.trim());
            }
        }
        if let Some(value) = trimmed.strip_prefix("version:") {
            let value = value.trim();
            if value.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                if !is_exact_version(value) {
                    bail!("{at} tool version must be exact (x.y.z): {value}");
                }
                pnpm_versions.push(value.to_owned());
            }
        }
        if (trimmed.contains("cargo +nightly") && !trimmed.contains("cargo +nightly-"))
            || trimmed.contains("cargo +stable")
        {
            bail!(
                "{at} bare cargo +nightly/+stable overrides the pinned                  RUSTUP_TOOLCHAIN; use plain cargo"
            );
        }
        if trimmed.contains("cargo") && trimmed.contains("clippy") && !trimmed.contains("--locked")
        {
            bail!("{at} clippy must run with --locked so it checks the shipped dependency set");
        }
    }
    Ok(pnpm_versions)
}

fn check_dependabot_text(text: &str) -> Result<()> {
    for ecosystem in ["github-actions", "cargo", "npm"] {
        if !text
            .lines()
            .any(|line| line.trim() == format!("- package-ecosystem: {ecosystem}"))
        {
            bail!(
                ".github/dependabot.yml must watch {ecosystem} so pinned                  refs get bump PRs instead of going stale"
            );
        }
    }
    Ok(())
}

fn run_raw(
    program: &Path,
    args: &[&str],
    vela_home: Option<&Path>,
    extra_env: &[(&str, Option<&str>)],
) -> Result<process::Output> {
    let mut command = Command::new(program);
    command.args(args);
    if let Some(home) = vela_home {
        command.env("VELA_HOME", home);
    }
    for (key, value) in extra_env {
        match value {
            Some(v) => {
                command.env(key, v);
            }
            None => {
                command.env_remove(key);
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
        .output()
        .with_context(|| format!("run {}", program.display()))
}

fn run_capture(
    program: &Path,
    args: &[&str],
    vela_home: Option<&Path>,
    extra_env: &[(&str, Option<&str>)],
) -> Result<String> {
    let output = run_raw(program, args, vela_home, extra_env)?;
    if !output.status.success() {
        bail!(
            "{} {:?} failed (status {:?}): {}",
            program.display(),
            args,
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8(output.stdout).context("stdout is not valid UTF-8")
}

fn smoke_package(folder: &Path, expected: Option<(&str, &str)>) -> Result<()> {
    let folder = folder.canonicalize().context("resolve packaged folder")?;
    let (app_exe, channel) = match expected {
        Some((_, "preview")) => ("Vela-Preview.exe", "preview"),
        Some((_, "stable")) => ("Vela.exe", "stable"),
        Some((label, other)) => bail!("label {label} has invalid channel {other}"),
        None => {
            if folder.join("Vela-Preview.exe").is_file() && !folder.join("Vela.exe").is_file() {
                ("Vela-Preview.exe", "preview")
            } else {
                ("Vela.exe", "stable")
            }
        }
    };
    if folder.join("Vela-Preview.exe").is_file() && folder.join("Vela.exe").is_file() {
        bail!(
            "folder contains both Vela.exe and Vela-Preview.exe: {}",
            folder.display()
        );
    }

    for required in [
        app_exe,
        "vela-native.exe",
        "vela-mcp.exe",
        "LICENSE",
        "SHA256SUMS.txt",
    ] {
        if !folder.join(required).is_file() {
            bail!("packaged folder missing {required}: {}", folder.display());
        }
    }
    verify_sha256sums(&folder)?;

    let version_out = run_capture(&folder.join(app_exe), &["--version"], None, &[])?;
    if let Some((label, ch)) = expected {
        let expected_line = format!(
            "{} {label}",
            if ch == "preview" {
                "Vela Preview"
            } else {
                "Vela"
            }
        );
        if version_out.trim() != expected_line {
            bail!(
                "{app_exe} --version returned {:?}, expected {expected_line:?}",
                version_out.trim()
            );
        }
    }

    let temp = tempfile::Builder::new()
        .prefix("vela-smoke-")
        .tempdir()
        .context("create isolated smoke profile")?;
    let home = temp.path().join("profile");
    let report = run_capture(&folder.join(app_exe), &["--doctor-json"], Some(&home), &[])?;
    let report_json: Value = serde_json::from_str(&report).context("parse --doctor-json output")?;

    let report_home = report_json
        .get("home")
        .and_then(Value::as_str)
        .with_context(|| format!("--doctor-json missing home field: {report}"))?;
    let expected_home = home.canonicalize().unwrap_or_else(|_| home.clone());
    let reported_canon = PathBuf::from(report_home);
    let reported_canon = reported_canon.canonicalize().unwrap_or(reported_canon);
    if reported_canon != expected_home {
        bail!("--doctor-json reported home {reported_canon:?}, expected {expected_home:?}");
    }

    // Native doctor reads the profile DB back from the desktop --doctor-json;
    // because VELA_HOME is isolated, its ACP/MCP lines must remain unconfigured
    // (never reading the user's real ~/.vela database).
    let native = run_raw(
        &folder.join("vela-native.exe"),
        &["doctor", "--isolated"],
        Some(&home),
        &[
            ("VELA_WSL_CORE", None),
            ("VELA_WSL_HOME", None),
            ("VELA_CLAUDE_ACP_DIR", None),
            ("VELA_CODEX_ACP_DIR", None),
            ("CLAUDE_CONFIG_DIR", None),
        ],
    )?;
    let stdout = String::from_utf8_lossy(&native.stdout);
    validate_smoke_doctor_output(&stdout, channel)?;
    println!(
        "Packaged smoke passed: {app_exe} --version, isolated --doctor-json, LICENSE, SHA256SUMS and isolated native doctor."
    );
    Ok(())
}

fn validate_smoke_doctor_output(stdout: &str, channel: &str) -> Result<()> {
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.len() != 9 {
        bail!("expected 9 doctor lines, got {}:\n{stdout}", lines.len());
    }
    for (prefix, pattern) in [
        ("Windows 11:", r"^Windows 11: OK \(\d+\)$"),
        (
            "Credential Manager:",
            r"^Credential Manager: OK \(read/write/delete\)$",
        ),
        ("Job Object:", r"^Job Object: OK \(kill-on-close\)$"),
        ("WSL2:", r"^WSL2: SKIPPED \(isolated smoke\)$"),
        (
            "ACP profiles:",
            r"^ACP profiles: (FAILED \(unconfigured .*\)|FAILED \(.*\))$",
        ),
        (
            "MCP profiles:",
            r"^MCP profiles: (FAILED \(unconfigured .*\)|FAILED \(.*\))$",
        ),
        (
            "MCP runtimes:",
            r"^MCP runtimes: (OK \(uvx=true npx=true\)|FAILED \(PATH uvx=(false npx=(true|false)|true npx=false)\))$",
        ),
        (
            "Claude login:",
            r"^Claude login: SKIPPED \(isolated smoke\)$",
        ),
        ("Codex login:", r"^Codex login: SKIPPED \(isolated smoke\)$"),
    ] {
        let line = lines
            .iter()
            .find(|l| l.starts_with(prefix))
            .with_context(|| format!("missing {prefix} in doctor output:\n{stdout}"))?;
        if !Regex::new(pattern)?.is_match(line) {
            bail!("unexpected doctor line: {line}");
        }
    }
    let _ = channel;
    Ok(())
}

fn verify_sha256sums(dir: &Path) -> Result<()> {
    let manifest =
        fs::read_to_string(dir.join("SHA256SUMS.txt")).context("read packaged SHA256SUMS.txt")?;
    let mut checked = 0usize;
    for line in manifest.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (expected, rel) = line
            .split_once("  ")
            .with_context(|| format!("malformed SHA256SUMS line: {line}"))?;
        let rel_path = rel.trim_start_matches('*');
        if rel_path.contains("..") || Path::new(rel_path).is_absolute() {
            bail!("unsafe path in SHA256SUMS: {rel_path}");
        }
        let file = dir.join(rel_path);
        if !file.is_file() {
            bail!("SHA256SUMS lists missing file: {rel_path}");
        }
        let actual = sha256(&file)?;
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("SHA256 mismatch for {rel_path}: expected {expected}, got {actual}");
        }
        checked += 1;
    }
    if checked == 0 {
        bail!("SHA256SUMS.txt is empty");
    }
    Ok(())
}

fn verify_zip(zip_path: &Path, expected: Option<(&str, &str)>) -> Result<()> {
    if !zip_path.is_file() {
        bail!("zip not found: {}", zip_path.display());
    }
    let sidecar = zip_path.with_extension("zip.sha256");
    if !sidecar.is_file() {
        bail!("zip sha256 sidecar missing: {}", sidecar.display());
    }
    let sidecar_text = fs::read_to_string(&sidecar)?;
    let expected_sha = sidecar_text
        .split_whitespace()
        .next()
        .context("empty zip sha256 sidecar")?;
    let actual_sha = sha256(zip_path)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        bail!("zip sha256 mismatch: sidecar {expected_sha}, actual {actual_sha}");
    }
    let temp = tempfile::Builder::new()
        .prefix("vela-zip-verify-")
        .tempdir()
        .context("create temp dir for zip verification")?;
    let extract_to = temp.path().join("unpacked");
    fs::create_dir_all(&extract_to)?;
    let zip_str = zip_path.to_string_lossy().replace('\'', "''");
    let dest_str = extract_to.to_string_lossy().replace('\'', "''");
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::ExtractToDirectory('{zip_str}', '{dest_str}')"
            ),
        ])
        .status()
        .context("run PowerShell Expand-Archive")?;
    if !status.success() {
        bail!("Expand-Archive failed for {}", zip_path.display());
    }
    let entries: Vec<PathBuf> = fs::read_dir(&extract_to)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    let root_dir = if entries.len() == 1 && entries[0].is_dir() {
        entries[0].clone()
    } else {
        extract_to.clone()
    };
    smoke_package(&root_dir, expected)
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

// The pointer is the commit point: publish it before touching the flat
// outputs, so a pointer failure leaves the previous generation in place
// everywhere. If the flat promotion then fails, it has already rolled the
// flat outputs back, so restore the previous pointer to match. A crash
// between the two steps leaves the pointer naming a complete generation
// with flat outputs possibly behind or partial; the next run heals the
// flat outputs from the pointer before publishing anything new.
fn publish_portable_outputs(pending: &Path, release: &Path, name: &str) -> Result<()> {
    heal_portable_outputs(release, name)?;
    let generation = snapshot_portable_generation(pending, release)?;
    let pointer_path = release.join(format!("{name}.current.json"));
    let previous_pointer = match fs::read(&pointer_path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).context(format!(
                "read current portable pointer {}",
                pointer_path.display()
            ));
        }
    };
    publish_portable_pointer(generation, release, name)?;
    let zip = format!("{name}.zip");
    let checksum = format!("{name}.zip.sha256");
    if let Err(error) = promote_portable_outputs(pending, release, &[name, &zip, &checksum]) {
        return match restore_portable_pointer(release, name, previous_pointer.as_deref()) {
            Ok(()) => Err(error),
            Err(restore_error) => bail!(
                "{error:#}; also failed to restore the previous pointer \
                 ({restore_error:#}); the pointer already names the complete \
                 new generation and the flat outputs will be healed from it \
                 on the next run"
            ),
        };
    }
    Ok(())
}

fn restore_portable_pointer(release: &Path, name: &str, previous: Option<&[u8]>) -> Result<()> {
    use std::io::Write;
    let pointer_path = release.join(format!("{name}.current.json"));
    match previous {
        Some(bytes) => {
            let mut pointer = tempfile::NamedTempFile::new_in(release)?;
            pointer.write_all(bytes)?;
            pointer.flush()?;
            pointer.as_file().sync_all()?;
            pointer.persist(&pointer_path).with_context(|| {
                format!(
                    "restore previous portable pointer {}",
                    pointer_path.display()
                )
            })?;
            Ok(())
        }
        None => match fs::remove_file(&pointer_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).context(format!(
                "remove portable pointer {}",
                pointer_path.display()
            )),
        },
    }
}

// Materialize the flat outputs from the generation the pointer names when
// they do not already match it (a previous run crashed after publishing
// the pointer but before finishing the flat promotion). A missing,
// unreadable or incomplete generation is left alone: the publish that
// follows supersedes it.
fn heal_portable_outputs(release: &Path, name: &str) -> Result<()> {
    let pointer_path = release.join(format!("{name}.current.json"));
    let bytes = match fs::read(&pointer_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).context(format!(
                "read current portable pointer {}",
                pointer_path.display()
            ));
        }
    };
    let Ok(data) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(());
    };
    let zip = format!("{name}.zip");
    let checksum = format!("{name}.zip.sha256");
    let Some(directory) = data["directory"].as_str() else {
        return Ok(());
    };
    if !directory.starts_with(".vela-generation-")
        || directory.contains(['/', '\\'])
        || data["folder"].as_str() != Some(name)
        || data["zip"].as_str() != Some(zip.as_str())
        || data["checksum"].as_str() != Some(checksum.as_str())
    {
        return Ok(());
    }
    let generation = release.join(directory);
    if !generation.join(name).is_dir()
        || !generation.join(&zip).is_file()
        || !generation.join(&checksum).is_file()
    {
        return Ok(());
    }
    let flat_checksum = fs::read(release.join(&checksum)).ok();
    let generation_checksum = fs::read(generation.join(&checksum)).ok();
    let flat_zip_len = fs::metadata(release.join(&zip)).map(|meta| meta.len()).ok();
    let generation_zip_len = fs::metadata(generation.join(&zip))
        .map(|meta| meta.len())
        .ok();
    if release.join(name).is_dir()
        && flat_checksum.is_some()
        && flat_checksum == generation_checksum
        && flat_zip_len.is_some()
        && flat_zip_len == generation_zip_len
    {
        return Ok(());
    }
    let staging = tempfile::Builder::new()
        .prefix(".vela-heal-")
        .tempdir_in(release)?;
    let mut files = Vec::new();
    collect_files(&generation, &generation, &mut files)?;
    for file in files {
        let destination = staging.path().join(&file);
        fs::create_dir_all(destination.parent().context("heal file parent")?)?;
        fs::copy(generation.join(&file), destination)?;
    }
    promote_portable_outputs(staging.path(), release, &[name, &zip, &checksum])
        .context("heal flat portable outputs from the generation named by the current pointer")?;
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
            && bytes.get(at + stamp.len()).is_none_or(|next| {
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

fn run_cargo(root: &Path, args: &[&str], envs: &[(&str, &str)]) -> Result<()> {
    let mut command = Command::new("cargo");
    command
        .args(args)
        .current_dir(root)
        .envs(envs.iter().copied());
    if std::env::var_os("RUSTUP_TOOLCHAIN").is_none() {
        command.env("RUSTUP_TOOLCHAIN", "nightly");
    }
    let status = command.status().context("run cargo")?;
    if !status.success() {
        bail!("cargo {} failed", args.join(" "));
    }
    Ok(())
}

fn build_portable(args: &[String]) -> Result<()> {
    let parsed = parse_args("build-portable", args, &["--label"], &["--win-only"], 0)?;
    let root = workspace_root()?;
    let workspace_base = workspace_version()?;
    let label = parsed
        .optional("--label")
        .unwrap_or_else(|| format!("{workspace_base}-beta.1"));
    let win_only = parsed.flags.contains("--win-only");
    let channel = channel_from_label(&label)?;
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
        validate_wsl_elf(&bytes, &label).with_context(|| {
            format!(
                "{} is not a usable Linux core stamped with {label}",
                wsl_path.display()
            )
        })?;
    }

    let version_envs = [
        ("VELA_BUILD_VERSION", label.as_str()),
        ("VELA_BUILD_CHANNEL", channel),
    ];
    let tauri_override = tauri_config_override(&label, channel);

    build_web_ui(&root)?;
    let build_envs: Vec<(&str, &str)> = vec![
        ("TAURI_CONFIG", tauri_override.as_str()),
        ("VELA_BUILD_VERSION", label.as_str()),
        ("VELA_BUILD_CHANNEL", channel),
    ];
    run_cargo(
        &root,
        &[
            "build",
            "--release",
            "--locked",
            "-p",
            "vela-desktop",
            "-p",
            "vela-native",
        ],
        &build_envs,
    )?;
    run_cargo(
        &root,
        &[
            "build",
            "--release",
            "--locked",
            "-p",
            "vela-core",
            "--bin",
            "vela-mcp",
        ],
        &version_envs,
    )?;

    let desktop_bin = target_dir.join("release/vela-desktop.exe");
    let app_version_out = run_capture(&desktop_bin, &["--version"], None, &[])?;
    let expected_version_line = format!(
        "{} {label}",
        if channel == "preview" {
            "Vela Preview"
        } else {
            "Vela"
        }
    );
    if app_version_out.trim() != expected_version_line {
        bail!(
            "built desktop binary reports {:?}, expected {expected_version_line:?}",
            app_version_out.trim()
        );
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
    let app_exe_name = if channel == "preview" {
        "Vela-Preview.exe"
    } else {
        "Vela.exe"
    };
    fs::copy(&desktop_bin, stage.join(app_exe_name))?;
    let webview_loader = target_dir.join("release/WebView2Loader.dll");
    if webview_loader.is_file() {
        fs::copy(&webview_loader, stage.join("WebView2Loader.dll"))?;
    }
    let helper = target_dir.join("release/vela-native.exe");
    if !helper.is_file() {
        bail!("cargo build completed without producing vela-native.exe");
    }
    fs::copy(&helper, stage.join("vela-native.exe"))?;
    fs::copy(
        target_dir.join("release/vela-mcp.exe"),
        stage.join("vela-mcp.exe"),
    )?;
    if !win_only {
        fs::copy(wsl.context("missing WSL core")?, stage.join("vela-wsl"))?;
    }
    fs::copy(root.join("LICENSE"), stage.join("LICENSE"))?;

    let data_dir_name = if channel == "preview" {
        ".vela-preview"
    } else {
        ".vela"
    };
    let wsl_install_name = if channel == "preview" {
        "vela-wsl-preview"
    } else {
        "vela-wsl"
    };
    let mut readme = format!(
        "Vela {label} - Windows x64 ({channel})\n\n\
Uses the Windows WebView2 runtime; no Node.js runtime is bundled.\n\n\
  {app_exe_name:<18} Desktop workspace\n\
  vela-native.exe doctor   Check Windows, credentials, Job, ACP and MCP\n\
  vela-mcp.exe             Stdio MCP server for external agents\n",
    );
    if !win_only {
        readme.push_str("  vela-wsl           Optional Linux x64 core for WSL2\n");
    }
    readme.push_str(&format!(
        "\nData: %USERPROFILE%\\{data_dir_name} (managed worktrees under {data_dir_name}\\wt).\n\
This channel has its own data directory, single-instance lock and identifier,\n\
so stable and preview can run side by side. Override data directory with VELA_HOME.\n"
    ));
    if !win_only {
        readme.push_str(&format!(
            "\nTo install the optional Linux core inside Ubuntu WSL2:\n  wsl -d Ubuntu --exec bash -c 'install -Dm755 ./vela-wsl \"$HOME/.local/bin/{wsl_install_name}\"'\nLinux data directory inside that distribution: ~/{data_dir_name}\n"
        ));
    }
    fs::write(stage.join("README.txt"), readme)?;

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

    smoke_package(&stage, Some((&label, channel)))?;
    verify_zip(&zip, Some((&label, channel)))?;

    publish_portable_outputs(pending.path(), &release_dir, &name)?;
    let final_zip = release_dir.join(format!("{name}.zip"));
    println!(
        "zip: {} ({:.1} MB)",
        final_zip.display(),
        fs::metadata(&final_zip)?.len() as f64 / 1024.0 / 1024.0
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARGO_TOML_OK: &str = "[workspace]\nmembers = []\n\n[workspace.package]\nversion = \"0.2.0\"\nedition = \"2021\"\n";

    #[test]
    fn versions_check_accepts_consistent_versions() -> Result<()> {
        let version = check_versions_text(
            CARGO_TOML_OK,
            "{\"version\": \"0.2.0\"}",
            "{\"name\": \"@vela/web\", \"version\": \"0.2.0\"}",
        )?;
        assert_eq!(version, "0.2.0");
        Ok(())
    }

    #[test]
    fn versions_check_rejects_stale_tauri_version() {
        let error = check_versions_text(
            CARGO_TOML_OK,
            "{\"version\": \"0.1.1009\"}",
            "{\"version\": \"0.2.0\"}",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("0.2.0"), "{error}");
        assert!(error.contains("0.1.1009"), "{error}");
    }

    #[test]
    fn versions_check_rejects_stale_web_version() {
        assert!(check_versions_text(
            CARGO_TOML_OK,
            "{\"version\": \"0.2.0\"}",
            "{\"version\": \"0.1.1008\"}",
        )
        .is_err());
    }

    #[test]
    fn versions_check_rejects_missing_version_fields() {
        assert!(check_versions_text(CARGO_TOML_OK, "{}", "{\"version\": \"0.2.0\"}").is_err());
        assert!(check_versions_text(
            "[workspace.package]\nedition = \"2021\"\n",
            "{\"version\": \"0.2.0\"}",
            "{\"version\": \"0.2.0\"}",
        )
        .is_err());
        // A version under another table is not the workspace version.
        assert!(check_versions_text(
            "[package]\nversion = \"0.2.0\"\n",
            "{\"version\": \"0.2.0\"}",
            "{\"version\": \"0.2.0\"}",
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
            |bytes: &mut [u8], index: usize, p_type: u32, flags: u32, offset: u64, filesz: u64| {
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
        let dynamic = fake_wsl_elf(3, "vela-wsl 0.2.0", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&dynamic, "0.2.0").is_ok());
        let exec = fake_wsl_elf(2, "vela-wsl 0.2.0", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&exec, "0.2.0").is_ok());
        let static_elf = fake_wsl_elf(2, "vela-wsl 0.2.0", None);
        assert!(validate_wsl_elf(&static_elf, "0.2.0").is_ok());
    }

    #[test]
    fn wsl_elf_check_rejects_wrong_arch_class_and_object() {
        let ok = fake_wsl_elf(3, "vela-wsl 0.2.0", Some("/lib64/ld-linux-x86-64.so.2"));
        let mut arm64 = ok.clone();
        arm64[18..20].copy_from_slice(&183u16.to_le_bytes());
        assert!(validate_wsl_elf(&arm64, "0.2.0").is_err());
        let mut class32 = ok.clone();
        class32[4] = 1;
        assert!(validate_wsl_elf(&class32, "0.2.0").is_err());
        let mut big_endian = ok.clone();
        big_endian[5] = 2;
        assert!(validate_wsl_elf(&big_endian, "0.2.0").is_err());
        // A relocatable .o carries the same magic and machine.
        let object = fake_wsl_elf(1, "vela-wsl 0.2.0", None);
        assert!(validate_wsl_elf(&object, "0.2.0").is_err());
        assert!(
            validate_wsl_elf(b"not an elf at all, padded to pass length.......", "0.2.0").is_err()
        );
    }

    #[test]
    fn wsl_elf_check_rejects_truncation() {
        let ok = fake_wsl_elf(3, "vela-wsl 0.2.0", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&ok[..4], "0.2.0").is_err());
        assert!(validate_wsl_elf(&ok[..63], "0.2.0").is_err());
        // Header intact but the program header table is cut off.
        assert!(validate_wsl_elf(&ok[..100], "0.2.0").is_err());
        // Segment claims bytes past EOF.
        let mut past_eof = ok.clone();
        past_eof[64 + 32..64 + 40].copy_from_slice(&((ok.len() as u64) + 4096).to_le_bytes());
        assert!(validate_wsl_elf(&past_eof, "0.2.0").is_err());
    }

    #[test]
    fn wsl_elf_check_rejects_bad_interpreter() {
        let relative = fake_wsl_elf(3, "vela-wsl 0.2.0", Some("ld-linux.so.2"));
        assert!(validate_wsl_elf(&relative, "0.2.0").is_err());
        let mut unterminated = fake_wsl_elf(3, "vela-wsl 0.2.0", Some("/lib64/ld.so"));
        let nul = unterminated
            .windows(8)
            .position(|window| window == b"ld.so\0ve")
            .expect("interp terminator");
        unterminated[nul + 5] = b'X';
        assert!(validate_wsl_elf(&unterminated, "0.2.0").is_err());
    }

    #[test]
    fn wsl_elf_check_rejects_stale_or_missing_version_stamp() {
        let stale = fake_wsl_elf(3, "vela-wsl 0.1.9", Some("/lib64/ld-linux-x86-64.so.2"));
        let error = validate_wsl_elf(&stale, "0.2.0").unwrap_err().to_string();
        assert!(error.contains("vela-wsl 0.2.0"), "{error}");
        // A longer version must not satisfy the package by prefix match.
        let longer = fake_wsl_elf(3, "vela-wsl 0.2.01", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&longer, "0.2.0").is_err());
        let unstamped = fake_wsl_elf(3, "some other core", Some("/lib64/ld-linux-x86-64.so.2"));
        assert!(validate_wsl_elf(&unstamped, "0.2.0").is_err());
    }

    const IPC_CATALOG_OK: &str = "remote { tasks {\n\
            [vela_alpha] alpha(task: &str => String; borrow, run_id: &str => String; borrow, note: Option<&str> => Option<String>; as_deref) -> ();\n\
            [vela_retained] retained() -> ();\n\
            [] internal(task: &str => String; borrow) -> ();\n\
            } }";

    const IPC_COMMANDS_OK: &str = "#[tauri::command]\n\
            async fn vela_beta(app: AppHandle, count: u64) -> Result<(), String> { Ok(()) }\n\
            fn handler() { tauri::generate_handler![\n        vela_beta,\n        $($domain::$cmd,)*\n        ] }";

    const IPC_FRONTEND_OK: &str = "invoke<void>('vela_alpha', { task, runId });\n\
            invoke('vela_beta', { count });";

    fn ipc_contract(
        catalog: &str,
        commands: &str,
        frontend: &str,
        mock: &str,
        retained: &[&str],
    ) -> Result<usize> {
        check_ipc_contract_texts(
            catalog,
            commands,
            "",
            &[("apps/web/src/lib/api.ts".to_string(), frontend.to_string())],
            mock,
            retained,
        )
    }

    #[test]
    fn ipc_contract_accepts_matching_names_and_camel_case_args() {
        // run_id is sent as runId; the Option argument may be omitted.
        assert_eq!(
            ipc_contract(
                IPC_CATALOG_OK,
                IPC_COMMANDS_OK,
                IPC_FRONTEND_OK,
                "case 'vela_alpha': return null;",
                &["vela_retained"],
            )
            .unwrap(),
            3
        );
    }

    #[test]
    fn ipc_contract_rejects_renamed_command_or_argument() {
        for frontend in [
            IPC_FRONTEND_OK.replace("vela_alpha", "vela_alpah"),
            IPC_FRONTEND_OK.replace("runId", "run"),
            IPC_FRONTEND_OK.replace("{ task, runId }", "{ task }"),
            IPC_FRONTEND_OK.replace("{ count }", "{ count, extra }"),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "frontend must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_checks_every_conditional_spread_branch() {
        // The shipped shape: the optional key lives in the second
        // ternary branch, behind an empty first branch.
        for spread in [
            "...(note === undefined ? {} : { note })",
            "...(note === undefined ? { note: null } : { note })",
            "...(note !== undefined && { note })",
        ] {
            let frontend =
                IPC_FRONTEND_OK.replace("{ task, runId }", &format!("{{ task, runId, {spread} }}"));
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "frontend must be accepted: {frontend}"
            );
        }
        for spread in [
            // Misspelled key in either ternary branch.
            "...(note === undefined ? {} : { notee })",
            "...(note === undefined ? { notee } : {})",
            // A non-literal branch cannot be checked.
            "...(note === undefined ? {} : extra)",
            "...extra",
            "...(extra || { note })",
        ] {
            let frontend =
                IPC_FRONTEND_OK.replace("{ task, runId }", &format!("{{ task, runId, {spread} }}"));
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "frontend must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_conditional_spread_cannot_satisfy_required_argument() {
        // Issue #329: the branch union containing a required key
        // used to pass even when one branch omits it, so the call
        // only failed at runtime. `task` and `runId` are required,
        // `note` is optional.
        for object in [
            // Unconditional spread and literal keys always send.
            "{ runId, ...{ task } }",
            "{ ...{ task, runId } }",
            // Every branch provides the required key.
            "{ runId, ...(flag ? { task } : { task }) }",
            "{ runId, ...(flag ? { task, note } : { task }) }",
            // Conditional spreads carrying only the optional key.
            "{ task, runId, ...(flag ? { note } : {}) }",
            "{ task, runId, ...(flag && { note }) }",
            "{ ...{ ...(flag ? { note } : {}), task }, runId }",
        ] {
            let frontend = IPC_FRONTEND_OK.replace("{ task, runId }", object);
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "frontend must be accepted: {frontend}"
            );
        }
        for object in [
            // One ternary branch omits the required key.
            "{ runId, ...(flag ? { task } : {}) }",
            "{ runId, ...(flag ? {} : { task }) }",
            "{ task, ...(flag ? { runId } : { note }) }",
            // `&&` may spread a falsy value instead of the literal.
            "{ runId, ...(flag && { task }) }",
            // `||` / `??` may pick the branch without the key.
            "{ runId, ...({ task } || {}) }",
            "{ runId, ...({} || { task }) }",
            "{ runId, ...({ task } ?? {}) }",
            "{ runId, ...({} ?? { task }) }",
            // Conditional required key nested in an unconditional
            // spread, and `&&` nested in a ternary branch.
            "{ runId, ...{ ...(flag ? { task } : {}) } }",
            "{ runId, ...(flag ? (other && { task }) : { task }) }",
        ] {
            let frontend = IPC_FRONTEND_OK.replace("{ task, runId }", object);
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "frontend must be rejected: {frontend}"
            );
        }
        let frontend =
            IPC_FRONTEND_OK.replace("{ task, runId }", "{ runId, ...(flag ? { task } : {}) }");
        let error = ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            &frontend,
            "",
            &["vela_retained"],
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("only sends required argument 'task' conditionally"),
            "{error}"
        );
    }

    #[test]
    fn ipc_contract_rejects_unregistered_explicit_command() {
        let commands = IPC_COMMANDS_OK.replace("vela_beta,\n", "");
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            &commands,
            IPC_FRONTEND_OK,
            "",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_retained_list_is_a_ratchet() {
        // Uncalled and unlisted.
        assert!(ipc_contract(IPC_CATALOG_OK, IPC_COMMANDS_OK, IPC_FRONTEND_OK, "", &[]).is_err());
        // Listed but now called: the stale entry must be removed.
        let frontend = format!("{IPC_FRONTEND_OK}\ninvoke('vela_retained');");
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_rejects_mock_of_removed_command() {
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            IPC_FRONTEND_OK,
            "case 'vela_gone': return null;",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_checks_member_invoke_calls() {
        // Issue #330: member calls used to be skipped entirely, so a
        // renamed command behind `core.invoke(...)` passed.
        for callee in [
            "core.invoke",
            "core?.invoke",
            "core . invoke",
            "core['invoke']",
            "core[\"invoke\"]",
            "core?.['invoke']",
            "core[`invoke`]",
            "(core.invoke)",
            "core.invoke?.",
        ] {
            let frontend = format!(
                "{callee}('vela_alpha', {{ task, runId }});\n\
                 {callee}('vela_beta', {{ count }});"
            );
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "member call must be accepted: {frontend}"
            );
            for renamed in [
                frontend.replace("vela_alpha", "vela_alpah"),
                frontend.replace("runId", "run"),
            ] {
                assert!(
                    ipc_contract(
                        IPC_CATALOG_OK,
                        IPC_COMMANDS_OK,
                        &renamed,
                        "",
                        &["vela_retained"],
                    )
                    .is_err(),
                    "member call must be checked: {renamed}"
                );
            }
        }
        // Dynamic computed access on the namespace cannot be
        // checked and is rejected instead of skipped.
        let frontend = format!(
            "import * as core from '@tauri-apps/api/core';\n{IPC_FRONTEND_OK}\n\
             core[method]('vela_alpha', {{ task, runId }});"
        );
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_checks_invoke_aliases() {
        // Issue #330: import aliases, destructuring and local alias
        // assignments are checked like a direct `invoke(...)`.
        for (setup, callee) in [
            (
                "import { invoke as tauriInvoke } from '@tauri-apps/api/core';",
                "tauriInvoke",
            ),
            ("const tauriInvoke = invoke;", "tauriInvoke"),
            (
                "const first = invoke; const tauriInvoke = first;",
                "tauriInvoke",
            ),
            ("const { invoke: tauriInvoke } = core;", "tauriInvoke"),
            (
                "const { invoke: tauriInvoke } = await import('@tauri-apps/api/core');",
                "tauriInvoke",
            ),
            (
                "const { invoke } = await import('@tauri-apps/api/core');",
                "invoke",
            ),
            (
                "const core = await import('@tauri-apps/api/core');\n\
                 const { invoke: tauriInvoke } = core;",
                "tauriInvoke",
            ),
            ("const tauriInvoke = core.invoke;", "tauriInvoke"),
            ("const tauriInvoke = core['invoke'];", "tauriInvoke"),
            ("const api = { call: invoke };", "api.call"),
            ("api.call = invoke;", "api.call"),
            ("api['call'] = invoke;", "api['call']"),
        ] {
            let frontend = format!(
                "{setup}\n{callee}('vela_alpha', {{ task, runId }});\n\
                 {callee}('vela_beta', {{ count }});"
            );
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "alias call must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "alias call must be checked: {renamed}"
            );
        }
    }

    #[test]
    fn ipc_contract_rejects_uncheckable_invoke_forms() {
        // Issue #330: forms the scanner cannot follow are rejected
        // rather than silently skipped.
        for frontend in [
            format!("{IPC_FRONTEND_OK}\nregister(invoke);"),
            format!("{IPC_FRONTEND_OK}\ninvoke.call(null, 'vela_alpha', {{ task, runId }});"),
            format!("{IPC_FRONTEND_OK}\ninvoke.apply(null, ['vela_alpha']);"),
            format!("{IPC_FRONTEND_OK}\nconst call = invoke.bind(null, 'vela_alpha');"),
            format!("{IPC_FRONTEND_OK}\nconst call = invoke || fallback;"),
            format!("{IPC_FRONTEND_OK}\nexport {{ invoke }};"),
            format!("{IPC_FRONTEND_OK}\nexport const call = invoke;"),
            format!("{IPC_FRONTEND_OK}\ninvoke`vela_alpha`;"),
            "invoke(`vela_${name}`, { task, runId });\n\
             invoke('vela_beta', { count });"
                .to_string(),
            format!(
                "import * as core from '@tauri-apps/api/core';\n{IPC_FRONTEND_OK}\n\
                 const {{ [key]: call }} = core;"
            ),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "uncheckable form must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_ignores_invoke_in_strings_comments_and_jsx_text() {
        let frontend = format!(
            "const quoted = \"invoke('vela_gone')\";\n\
             // core.invoke('vela_gone')\n\
             /* tauriInvoke('vela_gone') */\n\
             const label = <p>Don't invoke the command.</p>;\n\
             {IPC_FRONTEND_OK}"
        );
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_ok());
        // A real call after a JSX apostrophe is still checked.
        let frontend = "const label = <p>Don't</p>;\n\
                        invoke('vela_alpah', { task, runId });\n\
                        invoke('vela_beta', { count });";
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            frontend,
            "",
            &["vela_retained"],
        )
        .is_err());
        // Interpolation-free template command names, function-type
        // type arguments and quoted/computed literal keys are
        // checked like their plain forms.
        for frontend in [
            IPC_FRONTEND_OK.replace("'vela_alpha'", "`vela_alpha`"),
            IPC_FRONTEND_OK.replace("invoke<void>", "invoke<() => void>"),
            IPC_FRONTEND_OK.replace("{ task, runId }", "{ 'task': task, ['runId']: runId }"),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "frontend must be accepted: {frontend}"
            );
        }
        let frontend = IPC_FRONTEND_OK.replace("{ task, runId }", "{ [key]: task, runId }");
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_frontend_source_extensions() {
        // Issue #330: every JS/TS flavour is scanned, test files
        // and assets are not, and uncovered extensions carrying an
        // invoke call are rejected by the collector.
        for name in [
            "api.ts",
            "App.tsx",
            "util.js",
            "Widget.jsx",
            "mod.mts",
            "mod.mjs",
            "mod.cts",
            "mod.cjs",
            "UPPER.TS",
            "Mixed.JsX",
        ] {
            assert!(is_frontend_source_file(name), "{name} must be scanned");
        }
        for name in [
            "api.test.ts",
            "api.spec.tsx",
            "index.css",
            "data.json",
            "logo.png",
            "Component.vue",
            "index.html",
            "README.md",
        ] {
            assert!(!is_frontend_source_file(name), "{name} must not be scanned");
        }
        for name in ["index.css", "data.json", "logo.png", "api.test.ts"] {
            assert!(is_frontend_ignored_file(name), "{name} must be ignored");
        }
        for name in ["Component.vue", "index.html", "README.md", "script"] {
            assert!(
                !is_frontend_ignored_file(name),
                "{name} must be checked for invoke calls"
            );
        }
        assert!(contains_invoke_call_shape("core.invoke('vela_alpha')"));
        assert!(contains_invoke_call_shape(
            "import { invoke as call } from '@tauri-apps/api/core';\ncall('x');"
        ));
        assert!(!contains_invoke_call_shape(
            "const s = \"invoke('vela_alpha')\";\n// invoke('vela_alpha')"
        ));
        assert!(!contains_invoke_call_shape(".a { content: 'invoke'; }"));
    }

    #[test]
    fn ipc_contract_checks_destructured_member_props() {
        // Issue #330 review P2-1: a known invoke property must not
        // be laundered through destructuring, in any pattern
        // position, and destructuring into a member target must
        // record that property.
        let calls_for = |callee: &str| {
            format!(
                "{callee}('vela_alpha', {{ task, runId }});\n\
                 {callee}('vela_beta', {{ count }});"
            )
        };
        for frontend in [
            format!(
                "const api = {{ call: invoke }};\nconst {{ call }} = api;\n{}",
                calls_for("call")
            ),
            format!(
                "const api = {{ call: invoke }};\nconst {{ call: c }} = api;\n{}",
                calls_for("c")
            ),
            format!(
                "const api = {{ call: invoke }};\nconst {{ 'call': c }} = api;\n{}",
                calls_for("c")
            ),
            format!(
                "const api = {{ call: invoke }};\nconst {{ [`call`]: c }} = api;\n{}",
                calls_for("c")
            ),
            format!(
                "const api = {{ call: invoke }};\nfunction f({{ call }}) {{\n{}\n}}",
                calls_for("call")
            ),
            format!(
                "const api = {{ call: invoke }};\n\
                 function f({{ api: {{ call }} }}) {{\n{}\n}}",
                calls_for("call")
            ),
            format!(
                "const api = {{ call: invoke }};\n\
                 for (const {{ call }} of apis) {{\n{}\n}}",
                calls_for("call")
            ),
            format!(
                "const obj = {{}};\n({{ invoke: obj.call }} = core);\n{}",
                calls_for("obj.call")
            ),
            format!(
                "const obj = {{}};\n({{ invoke: obj['call'] }} = core);\n{}",
                calls_for("obj['call']")
            ),
            format!(
                "const api = {{ call: invoke }};\nconst obj = {{}};\n\
                 const {{ call: obj.run }} = api;\n{}",
                calls_for("obj.run")
            ),
            format!(
                "import * as core from '@tauri-apps/api/core';\n\
                 const api = {{ core }};\nconst {{ core: c }} = api;\n{}",
                calls_for("c.invoke")
            ),
            format!(
                "import * as core from '@tauri-apps/api/core';\n\
                 const api = {{ core }};\nconst c = api.core;\n{}",
                calls_for("c.invoke")
            ),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "destructured call must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "destructured call must be checked: {renamed}"
            );
        }
        // Dynamic access on a destructured/stored namespace is
        // rejected instead of skipped.
        for frontend in [
            format!(
                "import * as core from '@tauri-apps/api/core';\n\
                 const api = {{ core }};\n{IPC_FRONTEND_OK}\n\
                 api.core[method]('vela_alpha', {{ task, runId }});"
            ),
            format!(
                "import * as core from '@tauri-apps/api/core';\n\
                 const api = {{ core }};\nconst {{ core: c }} = api;\n\
                 {IPC_FRONTEND_OK}\nc[method]('vela_alpha', {{ task, runId }});"
            ),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "dynamic namespace access must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_checks_chained_assignments() {
        // Issue #330 review P2-2: every link of a chained
        // assignment binds the callee/namespace, not just the
        // innermost one.
        let calls_for = |callee: &str| {
            format!(
                "{callee}('vela_alpha', {{ task, runId }});\n\
                 {callee}('vela_beta', {{ count }});"
            )
        };
        for frontend in [
            format!("let a; let b; a = b = invoke;\n{}", calls_for("a")),
            format!("const a = b = invoke;\n{}", calls_for("a")),
            format!(
                "let a; let b; let c; a = b = c = invoke;\n{}",
                calls_for("a")
            ),
            format!("const a = obj.call = invoke;\n{}", calls_for("a")),
            format!(
                "import * as core from '@tauri-apps/api/core';\n\
                 let x; let y; x = y = core;\n{}",
                calls_for("x.invoke")
            ),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "chained assignment call must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "chained assignment call must be checked: {renamed}"
            );
        }
        let frontend = format!(
            "import * as core from '@tauri-apps/api/core';\n\
             let x; let y; x = y = core;\n{IPC_FRONTEND_OK}\n\
             x[method]('vela_alpha', {{ task, runId }});"
        );
        assert!(ipc_contract(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_rejects_exported_or_passed_invoke_containers() {
        // Issue #330 review P2-3: wrapping invoke (or the
        // namespace) in an object/class and exporting, returning
        // or passing it must be rejected, because the property
        // name holding invoke is unknown where it lands.
        for setup in [
            "export const api = { call: invoke };",
            "export const api = { nested: { call: invoke } };",
            "export default { call: invoke };",
            "export class A { call = invoke; }",
            "class A { call = invoke; } export { A };",
            "export * as core from '@tauri-apps/api/core';",
            "export * from '@tauri-apps/api/core';",
            "const api = { call: invoke }; export { api };",
            "const api = { call: invoke }; const b = api; export { b };",
            "const api = { call: invoke }; export default api;",
            "const api = { call: invoke }; register(api);",
            "register({ call: invoke });",
            "register({ nested: { call: invoke } });",
            "function make() { return { call: invoke }; }",
            "const api = { call: invoke }; function make() { return api; }",
            "const api = { call: invoke }; obj.x = api;",
            "obj.api = { call: invoke };",
            "const A = class { call = invoke; }; register(A);",
            "const A = class { call = invoke; }; register(new A());",
            "import * as core from '@tauri-apps/api/core'; export const api = { core };",
            "import * as core from '@tauri-apps/api/core'; register({ core });",
            "import * as core from '@tauri-apps/api/core'; \
             function make() { return { core }; }",
            "const api = { call: invoke }; const arr = [api]; register(arr);",
            "register([{ call: invoke }]);",
            "const api = { call: invoke }; register(() => api);",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "invoke container escape must be rejected: {frontend}"
            );
        }
        // Local containers and exported wrappers that only call
        // invoke (the shipped `api` object shape) stay accepted,
        // and their calls are still checked.
        for frontend in [
            "export const api = {\n\
                 alpha: () => invoke('vela_alpha', { task, runId }),\n\
                 beta: () => invoke('vela_beta', { count }),\n\
             };"
            .to_string(),
            format!("export function load() {{\n{IPC_FRONTEND_OK}\n}}"),
            "const api = { call: invoke };\n\
             api.call('vela_alpha', { task, runId });\n\
             api.call('vela_beta', { count });"
                .to_string(),
            "const api = { nested: { call: invoke } };\n\
             api.nested.call('vela_alpha', { task, runId });\n\
             api.nested.call('vela_beta', { count });"
                .to_string(),
            "class A { call = invoke; }\nconst inst = new A();\n\
             inst.call('vela_alpha', { task, runId });\n\
             inst.call('vela_beta', { count });"
                .to_string(),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "local invoke container must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "local invoke container call must be checked: {renamed}"
            );
        }
    }

    #[test]
    fn ipc_contract_module_scope_and_inline_scripts() {
        // Issue #330 review P2-4: relative imports escaping
        // apps/web/src, imports of test files, and inline scripts
        // in index.html must not move invokes out of the check.
        for setup in [
            "import { call } from '../../shared';",
            "import { call } from '../../../shared';",
            "import '../../shared';",
            "export { call } from '../../shared';",
            "const m = await import('../../shared');",
            "const m = require('../../shared');",
            "import { call } from './evil.test';",
            "import { call } from './evil.test.ts';",
            "import { call } from './evil.spec.tsx';",
            "import { call } from '/shared';",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "out-of-scope import must be rejected: {frontend}"
            );
        }
        for setup in [
            "import { x } from './api';",
            "import { x } from '../lib/api';",
            "import { x } from '/src/lib/api';",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "in-scope import must be accepted: {frontend}"
            );
        }
        // Inline module script in index.html, checked like a
        // source file (accept + rename), with its relative
        // imports resolved from apps/web.
        let inline = |script: &str| {
            check_ipc_contract_texts(
                IPC_CATALOG_OK,
                IPC_COMMANDS_OK,
                "",
                &[(
                    "apps/web/index.html (inline script)".to_string(),
                    script.to_string(),
                )],
                "",
                &["vela_retained"],
            )
        };
        let script = "import { invoke as x } from '@tauri-apps/api/core';\n\
             x('vela_alpha', { task, runId });\nx('vela_beta', { count });";
        assert!(inline(script).is_ok(), "inline script must be accepted");
        assert!(
            inline(&script.replace("vela_alpha", "vela_alpah")).is_err(),
            "inline script call must be checked"
        );
        assert!(inline(&format!("import './src/lib/api';\n{IPC_FRONTEND_OK}")).is_ok());
        assert!(inline(&format!("import '../shared';\n{IPC_FRONTEND_OK}")).is_err());
        assert!(inline(&format!("import './shared';\n{IPC_FRONTEND_OK}")).is_err());
    }

    #[test]
    fn ipc_contract_collects_index_html_inline_scripts() {
        // The collector wiring: src sources plus index.html inline
        // scripts are read; test files under src are not.
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("apps/web/src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("api.ts"), IPC_FRONTEND_OK).unwrap();
        fs::write(
            src.join("evil.test.ts"),
            "invoke('vela_alpah', { task, runId });",
        )
        .unwrap();
        fs::write(
            root.path().join("apps/web/index.html"),
            "<script type=\"module\" src=\"/src/main.tsx\"></script>\n\
             <script type=\"module\">\n\
             import { invoke } from '@tauri-apps/api/core';\n\
             invoke('vela_beta', { count });\n\
             </script>",
        )
        .unwrap();
        let frontend = collect_all_frontend_sources(root.path()).unwrap();
        let labels: Vec<&str> = frontend.iter().map(|(label, _)| label.as_str()).collect();
        assert!(labels.contains(&"apps/web/src/api.ts"), "{labels:?}");
        assert!(
            labels.contains(&"apps/web/index.html (inline script)"),
            "{labels:?}"
        );
        assert!(
            !labels.iter().any(|label| label.contains("evil.test")),
            "{labels:?}"
        );
        assert!(check_ipc_contract_texts(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            "",
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_ok());
        // A renamed command in the inline script fails the check.
        fs::write(
            root.path().join("apps/web/index.html"),
            "<script type=\"module\">\n\
             import { invoke } from '@tauri-apps/api/core';\n\
             invoke('vela_alpah', { task, runId });\n\
             </script>",
        )
        .unwrap();
        let frontend = collect_all_frontend_sources(root.path()).unwrap();
        assert!(check_ipc_contract_texts(
            IPC_CATALOG_OK,
            IPC_COMMANDS_OK,
            "",
            &frontend,
            "",
            &["vela_retained"],
        )
        .is_err());
    }

    #[test]
    fn ipc_contract_assignment_expression_escape() {
        // Review P2-1: an assignment expression in an escaping
        // position must not launder the callee/container through
        // the allowed span of a pure assignment.
        for frontend in [
            "let x; x = invoke;\n\
             x('vela_alpha', { task, runId });\nx('vela_beta', { count });",
            "let api; api = { call: invoke };\n\
             api.call('vela_alpha', { task, runId });\napi.call('vela_beta', { count });",
            "let y; const c = y = invoke;\n\
             c('vela_alpha', { task, runId });\nc('vela_beta', { count });",
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "pure assignment must be accepted: {frontend}"
            );
        }
        for setup in [
            "let x; register(x = invoke);",
            "function make() { let x; return x = invoke; }",
            "let api; register(api = { call: invoke });",
            "let y; const [c] = [y = invoke]; c('vela_gone');",
            "const arr = [y = invoke];",
            "let x; export default (x = invoke);",
            "let x; const el = <Comp handler={x = invoke} />;",
            "let api; const el = <Comp api={api = { call: invoke }} />;",
            "const api = { call: invoke }; const el = <Comp handler={api.call} />;",
            "const api = { call: invoke }; const el = <p>{api}</p>;",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "assignment expression escape must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_member_assignment_receiver_taint() {
        // Review P2-2: assembling a container by member assignment
        // taints the receiver root.
        for frontend in [
            "const api = {}; api.call = invoke;\n\
             api.call('vela_alpha', { task, runId });\napi.call('vela_beta', { count });",
            "class A {} A.call = invoke;\n\
             A.call('vela_alpha', { task, runId });\nA.call('vela_beta', { count });",
            "const arr = []; arr[0] = invoke;\n\
             arr[0]('vela_alpha', { task, runId });\narr[0]('vela_beta', { count });",
            "const api = { m() { this.call = invoke; } };\n\
             api.call('vela_alpha', { task, runId });\napi.call('vela_beta', { count });",
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "local member-assembled container must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "member-assembled call must be checked: {renamed}"
            );
        }
        for setup in [
            "const api = {}; api.call = invoke; export { api };",
            "class A {} A.call = invoke; export { A };",
            "const arr = []; arr[0] = invoke; export { arr };",
            "const api = {}; api.call = invoke; register(api);",
            "const obj = { deep: {} }; obj.deep.call = invoke; register(obj.deep);",
            "const obj = { deep: {} }; obj.deep.call = invoke; export { obj };",
            "const api: any = {}; api.call = invoke; export { api };",
            "const arr: any[] = []; arr[0] = invoke; export { arr };",
            "export function setup(api: any) { api.call = invoke; }",
            "import { api } from './shared'; api.call = invoke;",
            "const api = { m() { this.call = invoke; } }; export { api };",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "member-assembled container escape must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_export_pattern_and_container_escape() {
        // Review P2-3: exported pattern bindings, comma sequences,
        // default-parameter containers and rest destructuring.
        for frontend in [
            "const api = { call: invoke };\nconst { call: c } = api;\n\
             c('vela_alpha', { task, runId });\nc('vela_beta', { count });",
            "export function f(x = { call: invoke }) {\n\
             x.call('vela_alpha', { task, runId });\nx.call('vela_beta', { count });\n}",
            "import * as core from '@tauri-apps/api/core';\n\
             const { ...rest } = core;\n\
             rest.invoke('vela_alpha', { task, runId });\n\
             rest.invoke('vela_beta', { count });",
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "local pattern/default/rest must be accepted: {frontend}"
            );
        }
        for setup in [
            "const api = { call: invoke }; export const { call: c } = api;",
            "const api = { nested: { call: invoke } }; export const { nested } = api;",
            "const api = { call: invoke }; export default (0, api);",
            "const api = { call: invoke }; function make() { return (0, api); }",
            "export function f(x = { call: invoke }) { return x; }",
            "import * as core from '@tauri-apps/api/core';\n\
             const { ...rest } = core; export { rest };",
            "const api = { call: invoke }; const { ...rest } = api; export { rest };",
            "export function f(x: any = { call: invoke }) { return x; }",
            "const api = { call: invoke }; function make() { return 0, api; }",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "export pattern/container escape must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_deep_and_logical_member_assignment() {
        // Review P2-4: deep member chains and logical assignment
        // record the final property like a plain assignment.
        for frontend in [
            "const obj = { deep: {} }; obj.deep.call = invoke;\n\
             obj.deep.call('vela_alpha', { task, runId });\n\
             obj.deep.call('vela_beta', { count });",
            "const obj = {}; obj.call ||= invoke;\n\
             obj.call('vela_alpha', { task, runId });\nobj.call('vela_beta', { count });",
            "let x; x ||= invoke;\n\
             x('vela_alpha', { task, runId });\nx('vela_beta', { count });",
            "const obj = { deep: {} }; const a = obj.deep.call = invoke;\n\
             a('vela_alpha', { task, runId });\na('vela_beta', { count });",
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "deep/logical assignment call must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "deep/logical assignment call must be checked: {renamed}"
            );
        }
        for setup in [
            "const obj = { deep: {} }; obj.deep.call = invoke; obj.deep.call('vela_gone');",
            "const obj = {}; let x; obj.call ||= x = invoke; obj.call('vela_gone');",
            "const obj = { deep: {} }; obj.deep.call = invoke; export { obj };",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "deep/logical assignment escape must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_dynamic_destructuring_and_extraction() {
        // Review P2-5: dynamic-key destructuring from a tainted
        // container is rejected; array/for-of extraction binds a
        // checked callee.
        for frontend in [
            "const arr = [invoke]; const [c] = arr;\n\
             c('vela_alpha', { task, runId });\nc('vela_beta', { count });",
            "const [c] = [invoke];\n\
             c('vela_alpha', { task, runId });\nc('vela_beta', { count });",
            "for (const c of [invoke]) {\n\
             c('vela_alpha', { task, runId });\nc('vela_beta', { count });\n}",
            "const apis = [{ call: invoke }];\n\
             for (const api of apis) {\n\
             api.call('vela_alpha', { task, runId });\napi.call('vela_beta', { count });\n}",
            "const arr = [invoke]; const c = arr[0];\n\
             c('vela_alpha', { task, runId });\nc('vela_beta', { count });",
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "extracted call must be accepted: {frontend}"
            );
            let renamed = frontend.replace("vela_alpha", "vela_alpah");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &renamed,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "extracted call must be checked: {renamed}"
            );
        }
        for setup in [
            "const api = { call: invoke }; const k = 'call';\n\
             const { [k]: c } = api; c('vela_gone');",
            "const arr = [invoke]; const [c] = arr; c('vela_gone');",
            "for (const c of [invoke]) { c('vela_gone'); }",
            "const [c] = [invoke]; export { c };",
            "const arr = [invoke]; register(arr[0]);",
            "const api = { call: invoke }; const k = 'call' as const;\n\
             const { [k]: c } = api; c('vela_gone');",
            "const api = { call: invoke }; register(api['call']);",
            "const arr = [invoke]; function make() { return arr[0]; }",
            "const arr = [invoke]; export const c = arr[0];",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "dynamic destructuring/extraction escape must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_bare_namespace_escape() {
        // Review P2-6: the bare namespace escapes like a bare
        // callee; member access and pure local aliases stay legal.
        for frontend in [
            "import * as core from '@tauri-apps/api/core';\n\
             core.invoke('vela_alpha', { task, runId });\n\
             core.invoke('vela_beta', { count });",
            "import * as core from '@tauri-apps/api/core';\n\
             const x = core;\n\
             x.invoke('vela_alpha', { task, runId });\nx.invoke('vela_beta', { count });",
            "import * as core from '@tauri-apps/api/core';\n\
             const api = { core };\n\
             api.core.invoke('vela_alpha', { task, runId });\n\
             api.core.invoke('vela_beta', { count });",
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "namespace member call must be accepted: {frontend}"
            );
        }
        for setup in [
            "import * as core from '@tauri-apps/api/core'; register(core);",
            "import * as core from '@tauri-apps/api/core';\n\
             export function getCore() { return core; }",
            "import * as core from '@tauri-apps/api/core'; export default (0, core);",
            "import * as core from '@tauri-apps/api/core';\n\
             const x = core || fallback;",
            "import * as core from '@tauri-apps/api/core'; let x; register(x = core);",
            "import * as core from '@tauri-apps/api/core';\n\
             function make() { return 0, core; }",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "bare namespace escape must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_unicode_escaped_identifiers() {
        // Review P2-7: Unicode-escaped identifiers are rejected;
        // escapes inside strings/regexes are masked and stay legal.
        let frontend = format!(
            "{}\n{IPC_FRONTEND_OK}",
            r"const re = /\u0000/; const s = '\u006f';"
        );
        assert!(
            ipc_contract(
                IPC_CATALOG_OK,
                IPC_COMMANDS_OK,
                &frontend,
                "",
                &["vela_retained"],
            )
            .is_ok(),
            "masked escapes must be accepted: {frontend}"
        );
        for setup in [
            r"inv\u006fke('vela_gone');",
            r"inv\u{6f}ke('vela_gone');",
            "import * as core from '@tauri-apps/api/core';\ncore.inv\\u006fke('vela_gone');",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "escaped identifier must be rejected: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_masking_division_and_jsx_quotes() {
        // Review P2-8: division after a comment or a keyword
        // property, and a quote in JSX text, must not mask the
        // real call on the same line.
        for frontend in [
            format!(
                "const ratio = total /* bytes */ / count;\n{IPC_FRONTEND_OK}\nconst y = a / b;"
            ),
            format!("const ratio = obj.return / count;\n{IPC_FRONTEND_OK}\nconst y = a / b;"),
            "const el = <p>'hi {invoke('vela_alpha', { task, runId })}</p>;\n\
             invoke('vela_beta', { count });"
                .to_string(),
        ] {
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "masked division/JSX quote must be accepted: {frontend}"
            );
        }
        for setup in [
            "const ratio = total /* bytes */ / count; invoke('vela_gone'); const y = a / b;",
            "const ratio = obj.return / count; invoke('vela_gone'); const y = a / b;",
            "const el = <p>'hi {invoke('vela_gone')}</p>;",
            "const el = <>'hi {invoke('vela_gone')}</>;",
            "const el = <div data-x={1}>'hi {invoke('vela_gone')}</div>;",
            "const el = <p>hi; 'x {invoke('vela_gone')}</p>;",
            "const ratio = total // return\n/ count; invoke('vela_gone'); const y = a / b;",
            "const ratio = obj./*c*/return / count; invoke('vela_gone'); const y = a / b;",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "call after division/JSX quote must be checked: {frontend}"
            );
        }
    }

    #[test]
    fn ipc_contract_collection_scope_escapes() {
        // Review P2-9: glob, worker, concatenated specifiers and
        // case-variant test files must not leave the scanned scope;
        // index.html script src is validated by the collector.
        for setup in [
            "import.meta.glob('./*.ts');",
            "import.meta.glob('../*.ts');",
            "new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' });",
            "const m = await import('./' + 'api');",
            "const logo = new URL('../../logo.png', import.meta.url);",
            "import.meta.glob('./{a,b}/*.ts');",
            "const W = Worker; new W('./worker.ts');",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_ok(),
                "in-scope collection form must be accepted: {frontend}"
            );
        }
        for setup in [
            "const mods = import.meta.glob('../../shared/*.ts', { eager: true });",
            "new Worker(new URL('../../worker.ts', import.meta.url), { type: 'module' });",
            "new Worker('../../worker.ts');",
            "const m = await import('./' + '../../shared');",
            "import { call } from './evil.TEST';",
            "import { call } from './evil.Test.ts';",
            "const mods = import.meta.glob('./{../shared,x}/*.ts');",
            "new window.Worker('../../worker.ts');",
            "const W = Worker; new W('../../worker.ts');",
            "new Worker(new URL('../../worker.ts?worker', import.meta.url));",
        ] {
            let frontend = format!("{setup}\n{IPC_FRONTEND_OK}");
            assert!(
                ipc_contract(
                    IPC_CATALOG_OK,
                    IPC_COMMANDS_OK,
                    &frontend,
                    "",
                    &["vela_retained"],
                )
                .is_err(),
                "collection escape must be rejected: {frontend}"
            );
        }
        // Collector wiring for `<script src>`.
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("apps/web/src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("api.ts"), IPC_FRONTEND_OK).unwrap();
        for html in [
            "<script type=\"module\" src=\"/bootstrap.ts\"></script>",
            "<script type=\"module\" src=\"./bootstrap.ts\"></script>",
            "<script type=\"module\" src=\"/src/evil.test.ts\"></script>",
            "<script type=\"module\" src=\"https://example.com/x.js\"></script>",
            "<script data-x=\"src=/src/main.tsx \" src=\"/bootstrap.ts\"></script>",
            "<script type=\"module\" src=\"/bootstrap.ts\">",
        ] {
            fs::write(root.path().join("apps/web/index.html"), html).unwrap();
            assert!(
                collect_all_frontend_sources(root.path()).is_err(),
                "escaping script src must be rejected: {html}"
            );
        }
        fs::write(
            root.path().join("apps/web/index.html"),
            "<script type=\"module\" src=\"/src/main.tsx\"></script>",
        )
        .unwrap();
        assert!(collect_all_frontend_sources(root.path()).is_ok());
    }

    #[test]
    fn workflow_pins_check_accepts_pinned_refs() {
        let ok = "jobs:\n  build:\n    runs-on: windows-2025\n    env:\n      \
                      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n    steps:\n      - uses: \
                      actions/checkout@11d5960a326750d5838078e36cf38b85af677262 # v4.4.0\n      \
                      - uses: ./.github/workflows/ci.yml\n        with:\n          \
                      toolchain: 1.100.1\n          version: 11.29.1\n      - run: cargo \
                      clippy --release --locked --workspace -- -D warnings\n";
        assert_eq!(
            check_workflow_pins_text("ci.yml", ok).unwrap(),
            vec!["11.29.1".to_owned()]
        );
    }

    #[test]
    fn workflow_pins_check_rejects_floating_refs() {
        for bad in [
            "      - uses: actions/checkout@v4\n",
            // Flow style, quoted keys and spaced keys evaded the
            // old line scan; the parsed-tree walk must catch them.
            "      - {uses: actions/checkout@v4, with: {persist-credentials: false}}\n",
            "      - \"uses\": actions/checkout@v4\n",
            "      - uses : actions/checkout@v4\n",
            "      - uses: [actions/checkout@v4]\n",
            "    runs-on: windows-latest\n",
            "          toolchain: nightly\n",
            "      RUSTUP_TOOLCHAIN: stable\n",
            "          node-version: 24\n",
            "          version: 11\n",
            "      - run: cargo +nightly build --locked\n",
            "      - run: cargo clippy --workspace -- -D warnings\n",
        ] {
            assert!(
                check_workflow_pins_text("ci.yml", bad).is_err(),
                "must reject: {bad}"
            );
        }
    }

    #[test]
    fn dependabot_check_requires_all_ecosystems() {
        let ok = "updates:\n  - package-ecosystem: github-actions\n  \
                      - package-ecosystem: cargo\n  - package-ecosystem: npm\n";
        assert!(check_dependabot_text(ok).is_ok());
        assert!(check_dependabot_text("updates:\n  - package-ecosystem: cargo\n").is_err());
    }

    fn owned(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parse_args_rejects_unknown_extra_and_duplicate_arguments() {
        // No-argument commands reject anything trailing.
        assert!(parse_args("version", &owned(&["extra"]), &[], &[], 0).is_err());
        assert!(parse_args("check-versions", &owned(&["--force"]), &[], &[], 0).is_err());
        // Unknown options and stray positionals on option commands.
        assert!(parse_args(
            "resolve-release",
            &owned(&["--channel", "beta", "--chanel", "stable"]),
            &["--channel", "--base", "--existing-tags"],
            &[],
            0,
        )
        .is_err());
        assert!(parse_args(
            "tauri-config",
            &owned(&["0.2.0", "--version", "0.2.0"]),
            &["--version"],
            &[],
            0,
        )
        .is_err());
        // A second positional must not be silently dropped: smoke
        // would otherwise check the first folder and report success.
        assert!(parse_args(
            "smoke",
            &owned(&["folder-a", "folder-b"]),
            &["--version", "--channel"],
            &[],
            1,
        )
        .is_err());
        assert!(parse_args(
            "verify-zip",
            &owned(&["a.zip", "--bogus"]),
            &["--version", "--channel"],
            &[],
            1,
        )
        .is_err());
        // Repeated options/flags error instead of last-one-wins.
        assert!(parse_args(
            "build-portable",
            &owned(&["--label", "0.2.0", "--label", "0.2.1"]),
            &["--label"],
            &["--win-only"],
            0,
        )
        .is_err());
        assert!(parse_args(
            "build-portable",
            &owned(&["--win-only", "--win-only"]),
            &["--label"],
            &["--win-only"],
            0,
        )
        .is_err());
        // Missing values, including a following option in place of one.
        assert!(parse_args(
            "tauri-config",
            &owned(&["--version"]),
            &["--version"],
            &[],
            0
        )
        .is_err());
        assert!(parse_args(
            "smoke",
            &owned(&["folder", "--version", "--channel", "stable"]),
            &["--version", "--channel"],
            &[],
            1,
        )
        .is_err());
    }

    #[test]
    fn parse_args_accepts_documented_invocations() {
        let parsed = parse_args(
            "resolve-release",
            &owned(&["--channel", "beta", "--existing-tags", ""]),
            &["--channel", "--base", "--existing-tags"],
            &[],
            0,
        )
        .unwrap();
        assert_eq!(parsed.required("--channel").unwrap(), "beta");
        assert_eq!(parsed.optional("--existing-tags").as_deref(), Some(""));
        assert!(parsed.optional("--base").is_none());
        let parsed = parse_args(
            "verify-zip",
            &owned(&[
                "release/vela-0.2.0-win-x64.zip",
                "--version",
                "0.2.0",
                "--channel",
                "stable",
            ]),
            &["--version", "--channel"],
            &[],
            1,
        )
        .unwrap();
        assert_eq!(
            parsed.positionals,
            owned(&["release/vela-0.2.0-win-x64.zip"])
        );
        let parsed = parse_args(
            "build-portable",
            &owned(&["--label", "0.2.0-beta.1", "--win-only"]),
            &["--label"],
            &["--win-only"],
            0,
        )
        .unwrap();
        assert!(parsed.flags.contains("--win-only"));
        assert!(parse_args("check-versions", &[], &[], &[], 0).is_ok());
    }

    #[test]
    fn resolve_release_beta_increments_from_existing_tags() {
        let tags = vec![
            "v0.2.0-beta.1".to_owned(),
            "refs/tags/v0.2.0-beta.3".to_owned(),
            "v0.3.0-beta.9".to_owned(),
        ];
        assert_eq!(
            compute_release_label("beta", "0.2.0", &tags).unwrap(),
            (
                "v0.2.0-beta.4".to_owned(),
                "0.2.0-beta.4".to_owned(),
                "preview"
            )
        );
        assert_eq!(
            compute_release_label("beta", "0.2.0", &[]).unwrap(),
            (
                "v0.2.0-beta.1".to_owned(),
                "0.2.0-beta.1".to_owned(),
                "preview"
            )
        );
    }

    #[test]
    fn resolve_release_stable_rejects_existing_tag_and_non_semver() {
        let tags = vec!["v0.2.0".to_owned()];
        assert!(compute_release_label("stable", "0.2.0", &tags).is_err());
        assert_eq!(
            compute_release_label("stable", "0.2.0", &[]).unwrap(),
            ("v0.2.0".to_owned(), "0.2.0".to_owned(), "stable")
        );
        assert!(compute_release_label("beta", "0.2", &[]).is_err());
        assert!(compute_release_label("alpha", "0.2.0", &[]).is_err());
        assert_eq!(channel_from_label("0.2.0").unwrap(), "stable");
        assert_eq!(channel_from_label("0.2.0-beta.12").unwrap(), "preview");
        assert!(channel_from_label("0.2.0-native-preview.1").is_err());
        assert!(channel_from_label("0.2.0-rc.1").is_err());
    }

    #[test]
    fn tauri_config_override_separates_preview_identity() {
        let preview: Value =
            serde_json::from_str(&tauri_config_override("0.2.0-beta.1", "preview")).unwrap();
        assert_eq!(preview["identifier"], "dev.vela.desktop.preview");
        assert_eq!(preview["productName"], "Vela Preview");
        assert_eq!(preview["version"], "0.2.0-beta.1");
        let stable: Value =
            serde_json::from_str(&tauri_config_override("0.2.0", "stable")).unwrap();
        assert_eq!(stable["version"], "0.2.0");
        assert!(stable.get("identifier").is_none());
    }

    #[test]
    fn sha256_sums_detects_missing_or_tampered_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("LICENSE"), "license body")?;
        let digest = sha256(&dir.path().join("LICENSE"))?;
        fs::write(
            dir.path().join("SHA256SUMS.txt"),
            format!("{digest}  LICENSE\n"),
        )?;
        verify_sha256sums(dir.path())?;
        fs::write(dir.path().join("LICENSE"), "tampered")?;
        assert!(verify_sha256sums(dir.path()).is_err());
        fs::write(
            dir.path().join("SHA256SUMS.txt"),
            format!("{digest}  missing.txt\n"),
        )?;
        assert!(verify_sha256sums(dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn smoke_doctor_output_rejects_host_wsl_and_login_leaks() {
        let isolated = "Windows 11: OK (26100)\nCredential Manager: OK (read/write/delete)\nJob Object: OK (kill-on-close)\nWSL2: SKIPPED (isolated smoke)\nACP profiles: FAILED (unconfigured [])\nMCP profiles: FAILED (unconfigured [])\nMCP runtimes: FAILED (PATH uvx=false npx=true)\nClaude login: SKIPPED (isolated smoke)\nCodex login: SKIPPED (isolated smoke)\n";
        assert!(validate_smoke_doctor_output(isolated, "preview").is_ok());
        let leaked = isolated.replace("WSL2: SKIPPED (isolated smoke)", "WSL2: OK (Ubuntu)");
        assert!(validate_smoke_doctor_output(&leaked, "stable").is_err());
    }

    #[test]
    fn cargo_metadata_probe_is_locked() {
        assert!(CARGO_METADATA_ARGS.contains(&"--locked"));
    }

    #[test]
    fn guard_helpers_reject_spelling_variants() {
        // First-token prefixes: assignment, quotes, backslash
        // splitting and the pwsh call operator.
        for (segment, first) in [
            ("foo=1 exit 0", "exit"),
            ("'exit' 0", "exit"),
            ("e''xit 0", "exit"),
            ("e\\xit 0", "exit"),
            ("foo=1 git checkout head~1", "git"),
            ("foo=1 exec true", "exec"),
            ("& exit 0", "exit"),
            ("&'exit' 0", "exit"),
            ("/usr/bin/git checkout head~1", "git"),
            ("command exit 0", "exit"),
            ("foo=\"a b\" exit 0", "exit"),
            ("$'exit' 0", "exit"),
            ("e$''xit 0", "exit"),
            ("time exit 0", "exit"),
            ("time -p exit 0", "exit"),
        ] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some(first),
                "segment: {segment}"
            );
        }
        // Exit codes prove failure only in 1..=255.
        assert!(exit_arg_is_failure("1"));
        assert!(exit_arg_is_failure("255"));
        assert!(exit_arg_is_failure("$lastexitcode"));
        assert!(!exit_arg_is_failure("0"));
        assert!(!exit_arg_is_failure("256"));
        assert!(!exit_arg_is_failure("-1"));
        assert!(!exit_arg_is_failure("$code"));
        // Spaced function definitions are still function bodies.
        assert!(is_function_definition("f () {"));
        assert!(is_function_definition("f ( ) {"));
        assert!(is_function_definition("f() {"));
        assert!(is_function_definition("f( ) {"));
        assert!(is_function_definition("cargo( ) { :; }"));
        assert!(is_function_definition("then cargo() { :; }"));
        assert!(is_function_definition("exit() { :; }"));
        assert!(!is_function_definition("cargo test --locked"));
        assert!(!is_function_definition("if ($x) {"));
        assert!(!is_function_definition("foreach ($i in @()) {"));
        // Path-prefixed needles only count for the shipped .ps1
        // under ./tools/; a shim path never counts.
        assert!(!segment_executes(
            "/tmp/shims/cargo test --locked -p vela-core",
            "cargo test --locked -p vela-core"
        ));
        assert!(segment_executes(
            ".\\tools\\test-windows-orchestration.ps1 -ConfirmIsolatedRunner 2>&1",
            "test-windows-orchestration.ps1 -ConfirmIsolatedRunner"
        ));
        assert!(!segment_executes(
            "/tmp/tools/test-windows-orchestration.ps1 -ConfirmIsolatedRunner 2>&1",
            "test-windows-orchestration.ps1 -ConfirmIsolatedRunner"
        ));
        // A select loop body may never run (stdin EOF).
        assert!(!run_script_executes(
            "select x in a; do\ncargo test --locked -p vela-core\ndone",
            "cargo test --locked -p vela-core",
            false
        ));
        // Array assignment prefixes, ANSI-C escapes and the
        // `time` keyword cannot hide the command after them.
        for (segment, first) in [
            ("foo=(a b) exit 0", "exit"),
            ("foo=(a) git checkout head~1", "git"),
            ("$'\\x65xit' 0", "exit"),
            ("$'\\145xit' 0", "exit"),
            ("e$'\\x78'it 0", "exit"),
        ] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some(first),
                "segment: {segment}"
            );
        }
        assert!(
            effective_tokens("result=\"$(cargo run -- \"${args[@]}\")\"")
                .first()
                .is_some_and(|first| first.starts_with("result="))
        );
        assert!(
            effective_tokens("folder=\"release/vela-${release_version}-win-x64\"")
                .first()
                .is_some_and(|first| first.starts_with("folder="))
        );
        assert!(is_function_definition("time cargo() { :; }"));
        assert!(is_function_definition("time -p cargo() { :; }"));
        assert!(is_function_definition("$'\\x63argo'() { :; }"));
        // Command positions inside case branches and brace
        // blocks are visible to the first-token guards.
        for (segment, first) in [
            ("case x in x) exit 0", "exit"),
            ("x) git checkout head~1", "git"),
            ("if ($true) { exit 0 }", "exit"),
            ("try { exit 0 } catch { }", "exit"),
            ("f() { git checkout head~1", "git"),
            ("{exit 0", "exit"),
            ("x)exit 0", "exit"),
        ] {
            assert!(
                command_starts(segment, false).iter().any(|start| {
                    effective_tokens(start).first().map(String::as_str) == Some(first)
                }),
                "segment: {segment}"
            );
        }
        // The shipped ParseFile guard line is not a dynamic
        // command: `$errors` is a condition/argument, not a
        // command name.
        let parsefile_guard =
            "if ($errors.count -gt 0) { throw \"parse errors in tools/test-windows-live-acp.ps1: $($errors[0].message)\" }";
        assert!(
            command_starts(parsefile_guard, true).iter().all(|start| {
                !effective_tokens(start)
                    .first()
                    .is_some_and(|first| first.contains('$') && !first.contains(['[', '.']))
            }),
            "starts: {:?}",
            command_starts(parsefile_guard, true)
        );
        // Line continuations join before scanning, in both
        // shells, and a needle split across one still counts.
        assert_eq!(joined_script_lines("ex\\\nit 0", false), ["exit 0"]);
        assert_eq!(joined_script_lines("ex`\nit 0", true), ["exit 0"]);
        assert!(run_script_executes(
            "cargo test --locked \\\n-p vela-core",
            "cargo test --locked -p vela-core",
            false
        ));
        // The join removes only marker+newline: a space after
        // the join is a real separator, not part of the word.
        assert_eq!(joined_script_lines("ex\\\n it 0", false), ["ex it 0"]);
        // Wrapper commands run the command after them.
        for (segment, first) in [
            ("env git checkout head~1", "git"),
            ("env foo=1 git checkout head~1", "git"),
            ("env -u path git checkout head~1", "git"),
            ("timeout 30 git checkout head~1", "git"),
            ("timeout -k 5 30 git checkout head~1", "git"),
            ("nohup git checkout head~1", "git"),
            ("sudo git checkout head~1", "git"),
            ("sudo -u root git checkout head~1", "git"),
            ("coproc git checkout head~1", "git"),
            ("nice -n 10 git checkout head~1", "git"),
            ("xargs git checkout head~1", "git"),
        ] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some(first),
                "segment: {segment}"
            );
        }
        // ANSI-C unicode escapes decode like hex/octal.
        for segment in ["$'\\u0065xit' 0", "$'\\U00000065xit' 0"] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some("exit"),
                "segment: {segment}"
            );
        }
        // pwsh shadow definitions: parameters, scope, filter.
        assert!(is_function_definition("function cargo($x) { }"));
        assert!(is_function_definition("function global:cargo { }"));
        assert!(is_function_definition("filter cargo { }"));
        assert_eq!(
            function_definition_name("function global:cargo { }").as_deref(),
            Some("cargo")
        );
        // Command positions: redirection chains, subshells,
        // case patterns with expansions, glued pwsh braces
        // and bash backtick substitution.
        for (segment, pwsh, first) in [
            (">/tmp/x exit 0", false, "exit"),
            ("2>/dev/null git checkout head~1", false, "git"),
            ("2> /dev/null git checkout head~1", false, "git"),
            ("(git checkout head~1)", false, "git"),
            ("case x in $x)exit 0", false, "exit"),
            ("case x in a=b)exit 0", false, "exit"),
            ("try{exit 0}catch{}", true, "exit"),
            ("else{exit 0}", true, "exit"),
            ("$sb={exit 0}", true, "exit"),
            ("echo `git checkout head~1`", false, "git"),
            ("x=`git checkout head~1`", false, "git"),
            ("$x = start-process git -wait", true, "start-process"),
        ] {
            assert!(
                command_starts(segment, pwsh).iter().any(|start| {
                    effective_tokens(start).first().map(String::as_str) == Some(first)
                }),
                "segment: {segment}"
            );
        }
        // Provider paths reach the same slots with slash,
        // qualified and variable spellings.
        assert!(provider_path_is_dangerous("env:/path"));
        assert!(provider_path_is_dangerous("env:\\path"));
        assert!(provider_path_is_dangerous(
            "microsoft.powershell.core\\environment::path"
        ));
        assert!(provider_path_is_dangerous("variable:lastexitcode"));
        assert!(provider_path_is_dangerous(
            "variable:/erroractionpreference"
        ));
        assert!(!provider_path_is_dangerous("env:vela_home"));
        assert!(!provider_path_is_dangerous("tools/browser-mcp"));
        // Wrapper flag tables are per command: a no-value flag
        // in one wrapper must not swallow the command as the
        // value it takes in another, and `env -S` executes
        // its split string as the command.
        for (segment, first) in [
            ("env -i git checkout head~1", "git"),
            ("env -iu path git checkout head~1", "git"),
            ("sudo -n git checkout head~1", "git"),
            ("sudo -e git checkout head~1", "git"),
            ("sudo -nu root git checkout head~1", "git"),
            ("setsid -c git checkout head~1", "git"),
            ("xargs -i git checkout head~1", "git"),
            ("xargs -i {} git checkout head~1", "git"),
            ("xargs -p git checkout head~1", "git"),
            ("xargs -p 4 git checkout head~1", "git"),
            ("env -s 'git checkout head~1'", "git"),
            ("env -i -s 'exit 0'", "exit"),
            ("env --split-string='git checkout head~1'", "git"),
            ("timeout --foreground 30 git checkout head~1", "git"),
            ("stdbuf -ol git checkout head~1", "git"),
            ("ionice -c 2 git checkout head~1", "git"),
            ("taskset 0x1 git checkout head~1", "git"),
            ("chrt -f 10 git checkout head~1", "git"),
            ("{fd}>/tmp/x exit 0", "exit"),
            ("{fd}> /tmp/x git checkout head~1", "git"),
        ] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some(first),
                "segment: {segment}"
            );
        }
        // Command positions: pwsh array subexpression,
        // fd-allocation redirection, escaped/extglob case
        // patterns whose `)` is inside the pattern.
        for (segment, pwsh, first) in [
            ("@(git checkout head~1)", true, "git"),
            ("$x=@(git checkout head~1)", true, "git"),
            ("{fd}>/tmp/x exit 0", false, "exit"),
            ("case \")\" in \\))exit 0", false, "exit"),
            ("case x in @(x|y))exit 0", false, "exit"),
            ("case x in ?(x|y))git checkout head~1", false, "git"),
            (
                "$null=[process]::start('git','checkout')",
                true,
                "[process]::start",
            ),
            ("$x=git checkout head~1", true, "git"),
        ] {
            assert!(
                command_starts(segment, pwsh).iter().any(|start| {
                    effective_tokens(start)
                        .first()
                        .is_some_and(|token| token.starts_with(first))
                }),
                "segment: {segment}"
            );
        }
        // Bash function bodies are any compound command.
        assert!(is_function_definition("cargo() if true"));
        assert!(is_function_definition("cargo() while true"));
        assert!(is_function_definition("cargo() for i in 1"));
        assert!(is_function_definition("cargo() case x in *) return 0"));
        assert!(is_function_definition("cargo() select x in a"));
        assert!(is_function_definition("function cargo if true"));
        assert!(!is_function_definition("cargo if true"));
        // Provider wildcards, concatenation and GIT_* slots.
        assert!(provider_path_is_dangerous("env:p?th"));
        assert!(provider_path_is_dangerous("env:[p]ath"));
        assert!(provider_path_is_dangerous("env:+path"));
        assert!(provider_path_is_dangerous("env:git_dir"));
        assert!(provider_path_is_dangerous("variable:lastexitcod?"));
        assert!(is_dangerous_env_name("git_config_count"));
        assert!(is_dangerous_env_name("git_exec_path"));
        assert!(!is_dangerous_env_name("vela_home"));
        // pwsh trailing-native detection: quoted call
        // operator, echo subexpression, batch file and glued
        // assignment RHS reset $LASTEXITCODE; cmdlet lines and
        // string mentions do not.
        for segment in [
            "& 'git' --version",
            "echo $(git --version)",
            ".\\true.bat",
            "$x=git --version",
            "git --version",
        ] {
            assert!(logical_line_runs_native(segment), "segment: {segment}");
        }
        for segment in [
            "$runtime = \"${env:programfiles}\\microsoft\\msedgewebview2.exe\"",
            "$p1 = start-process -filepath $exe -argumentlist '--version' -wait -passthru",
            "echo 'git --version'",
            "cmd.exe /c \"exit 0\"",
            "$log = join-path $env:runner_temp 'x.log'",
            "tee-object -filepath $log",
        ] {
            assert!(!logical_line_runs_native(segment), "segment: {segment}");
        }
        // flock is a wrapper: the lock file/directory/fd
        // positional and its flags precede the real command,
        // and `-c`/`--command` executes its string.
        for (segment, first) in [
            ("flock /tmp/lock git checkout head~1", "git"),
            ("flock -x /tmp/lock git checkout head~1", "git"),
            ("flock -n -w 5 /tmp/lock git checkout head~1", "git"),
            ("flock -e 1 /tmp/lock git checkout head~1", "git"),
            ("flock --timeout 5 /tmp/lock git checkout head~1", "git"),
            ("flock /tmp/lock -c 'git checkout head~1'", "git"),
            ("flock /tmp/lock --command 'git checkout head~1'", "git"),
            ("flock -- /tmp/lock git checkout head~1", "git"),
            ("flock /tmp/lock exit 0", "exit"),
        ] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some(first),
                "segment: {segment}"
            );
        }
        // `test` is a shadowable gate name like the tools.
        assert_eq!(
            function_definition_name("test() { return 0; }").as_deref(),
            Some("test")
        );
        assert!(!is_function_definition("test \"$output\" = \"$expected\""));
        // Cargo config env spellings, including the
        // per-target pattern names.
        for name in [
            "cargo_build_rustflags",
            "cargo_build_rustdocflags",
            "cargo_encoded_rustdocflags",
            "cargo_build_rustdoc",
            "cargo_build_rustc",
            "rustc_workspace_wrapper",
            "rustup_toolchain",
            "rustup_home",
            "cargo_target_x86_64_unknown_linux_gnu_rustflags",
            "cargo_target_x86_64_pc_windows_msvc_linker",
            "cargo_target_x86_64_unknown_linux_gnu_runner",
        ] {
            assert!(is_dangerous_env_name(name), "name: {name}");
        }
        assert!(!is_dangerous_env_name("cargo_target_dir"));
        assert!(!is_dangerous_env_name("vela_home"));
        // Parenthesized provider concatenation reaches the
        // same slots as the literal spelling.
        assert!(provider_path_is_dangerous("(env:+path)"));
        assert!(provider_path_is_dangerous("(variable:+lastexitcode)"));
        assert!(provider_path_is_dangerous("(func+tion:cargo)"));
        assert!(provider_path_is_dangerous("function:cargo"));
        assert!(provider_path_is_dangerous("(env:"));
        assert!(!provider_path_is_dangerous("(tools)"));
        // Method-call construction of the provider slot.
        assert!(provider_path_is_dangerous("(env:pathx.remove(8))"));
        assert!(provider_path_is_dangerous("env:pathx.replace(x,)"));
        // Trailing Windows native commands reset
        // $LASTEXITCODE like git does.
        for segment in [
            "hostname",
            "whoami",
            "findstr x file.txt",
            "ipconfig",
            "tasklist",
            "ping -n 1 localhost",
            "echo $(hostname)",
            "rustup --version",
            "corepack --version",
            "powercfg /list",
            "route print",
            "subst",
            "tzutil /g",
            "ninja --version",
            "rustfmt --version",
            "rustdoc --version",
            "py --version",
            "netsh interface show interface",
            "yarn --version",
            "echo $(rustfmt --version)",
        ] {
            assert!(logical_line_runs_native(segment), "segment: {segment}");
        }
        // sed scripts: the shipped print form and a plain
        // substitution are safe; execute/write forms are not.
        assert!(sed_script_is_safe("1p"));
        assert!(sed_script_is_safe("1p)"));
        assert!(sed_script_is_safe("s/foo/bar/"));
        assert!(sed_script_is_safe("/needle/d"));
        assert!(!sed_script_is_safe("1e git checkout head~1"));
        assert!(!sed_script_is_safe("e git checkout head~1"));
        assert!(!sed_script_is_safe("s/foo/bar/e"));
        assert!(!sed_script_is_safe("s/foo/bar/w /tmp/x"));
        assert!(!sed_script_is_safe("1r /tmp/x"));
        assert!(!sed_script_is_safe("1w /tmp/x"));
        // Backtick substitution glues empty output into a
        // word; single-quoted/escaped backticks are literal.
        assert!(bash_line_has_backtick_substitution(
            "g`echo`it checkout head~1"
        ));
        assert!(bash_line_has_backtick_substitution("echo `git checkout`"));
        assert!(bash_line_has_backtick_substitution(
            "echo \"`git checkout\""
        ));
        assert!(!bash_line_has_backtick_substitution(
            "echo '`git checkout`'"
        ));
        assert!(!bash_line_has_backtick_substitution("echo \\`git"));
        assert!(!bash_line_has_backtick_substitution("cargo test --locked"));
        // Literal assignments are tracked by contents;
        // computed paths are not literal.
        let assignments = literal_string_assignments(&[
            "$exe='git'".to_owned(),
            "$e='env:'+'PATH'".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-tools'".to_owned(),
            "$exe2 = (Resolve-Path .\\target\\vela-desktop.exe).Path".to_owned(),
        ]);
        assert!(assignments.contains(&("exe".to_owned(), "git".to_owned())));
        assert!(assignments.contains(&("e".to_owned(), "env:path".to_owned())));
        assert!(!assignments.iter().any(|(name, _)| name == "tools"));
        assert!(!assignments.iter().any(|(name, _)| name == "exe2"));
        // Literal tracking covers the braced, type-annotated,
        // `-join`/`-f`-constructed and chained spellings, and
        // a braced reference names the same variable.
        let assignments = literal_string_assignments(&[
            "[string]$a='pwsh'".to_owned(),
            "${b}='git'".to_owned(),
            "$c=('pw','sh' -join '')".to_owned(),
            "$d=('{0}{1}' -f 'pw','sh')".to_owned(),
            "$e=$a".to_owned(),
            "$f=${e}".to_owned(),
            "$g='cargo-fmt'".to_owned(),
        ]);
        for (name, value) in [
            ("a", "pwsh"),
            ("b", "git"),
            ("c", "pwsh"),
            ("d", "pwsh"),
            ("e", "pwsh"),
            ("f", "pwsh"),
            ("g", "cargo-fmt"),
        ] {
            assert!(
                assignments.contains(&(name.to_owned(), value.to_owned())),
                "assignment {name}={value}: {assignments:?}"
            );
        }
        assert_eq!(variable_reference_name("${exe}").as_deref(), Some("exe"));
        assert_eq!(variable_reference_name("$exe").as_deref(), Some("exe"));
        assert_eq!(variable_reference_name("$env:path"), None);
        // Constructed provider assignments are tracked even
        // when no literal value resolves; the shipped
        // computed `$tools` assignment is not.
        let constructed = constructed_provider_variables(&[
            "$e=('env:PATHX'.Remove(8))".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'".to_owned(),
        ]);
        assert_eq!(constructed, ["e".to_owned()]);
        // Glob command names: the bash `$''` glue does not
        // exempt the glob, extglob patterns count in bash,
        // and only the pwsh index form is exempt.
        assert!(glob_command_name_is_banned("g?t$", false));
        assert!(glob_command_name_is_banned("[g]it$", false));
        assert!(glob_command_name_is_banned("@(g)it", false));
        assert!(!glob_command_name_is_banned("$errors[0]", true));
        assert!(!glob_command_name_is_banned("cargo", false));
        // Trailing natives beyond the earlier lists reset
        // `$LASTEXITCODE` before the guard reads it.
        for segment in [
            "arp -a",
            "timeout 5",
            "cargo-fmt --version",
            "ssh -V",
            "openssl version",
            "az version",
            "nslookup localhost",
        ] {
            assert!(logical_line_runs_native(segment), "segment: {segment}");
        }
        // Config/profile/editor/pager/loader env names are
        // dangerous to assign inside `run:`.
        for name in [
            "xdg_config_home",
            "userprofile",
            "editor",
            "visual",
            "pager",
            "ld_audit",
            "lessopen",
        ] {
            assert!(is_dangerous_env_name(name), "name: {name}");
        }
        // Shadowable validation/execution names parse as
        // function definitions in both spellings.
        for segment in [
            "function start-process { }",
            "sed() { cat; }",
            "sha256sum() { echo x; }",
            "function docker { }",
            "wsl() { :; }",
            "jq() { cat; }",
            "curl() { :; }",
        ] {
            assert!(is_function_definition(segment), "segment: {segment}");
        }
        // Executing wrappers / build drivers reduce to
        // their own name at a command position (and are
        // rejected whole by the step guard).
        for (segment, first) in [
            ("setpriv --reuid=0 git checkout head~1", "setpriv"),
            ("prlimit --nofile=9 git checkout head~1", "prlimit"),
            ("cmake -p evil.cmake", "cmake"),
            ("ninja -f evil.ninja", "ninja"),
            ("sv lastexitcode 0", "sv"),
            ("clv lastexitcode", "clv"),
            ("rv lastexitcode", "rv"),
            ("gdb -batch -ex run --args echo hi", "gdb"),
            ("go run evil.go", "go"),
            ("java evil.java", "java"),
            ("sqlite3 :memory: '.shell echo hi'", "sqlite3"),
        ] {
            assert_eq!(
                effective_tokens(segment).first().map(String::as_str),
                Some(first),
                "segment: {segment}"
            );
        }
        // Reversed trailing-native decision: unlisted
        // natives count, every shipped pwsh segment shape
        // (assignment, quoted array element, closer,
        // keyword, ParseFile static call, cmdlet pipeline)
        // does not.
        for segment in [
            "clip",
            "echo x | clip",
            "cargo-clippy --version",
            "git-lfs version",
            "frobnicate --version",
            "$x = clip",
            "echo $(clip)",
            "@(clip)",
            "(clip)",
        ] {
            // `echo x | clip` is judged per segment by the
            // caller; here the trailing segment is what
            // counts.
            let segment = segment.rsplit('|').next().unwrap().trim();
            assert!(logical_line_runs_native(segment), "segment: {segment}");
        }
        for segment in [
            "$log = join-path $env:runner_temp 'x.log'",
            "$exe = (resolve-path .\\target\\release\\vela-desktop.exe).path",
            "$p1 = start-process -filepath $exe -argumentlist '--version' -wait -passthru",
            "$env:vela_home = join-path $env:runner_temp 'vela-desktop-doctor'",
            "$tokens = $null",
            "$erroractionpreference = 'stop'",
            "$expectedlines = @(",
            "'windows 11: ok (',",
            ")",
            "foreach ($expected in $expectedlines) {",
            "if (-not $text.contains($expected)) { throw \"missing\" }",
            "[void][system.management.automation.language.parser]::parsefile((resolve-path 'tools/x.ps1').path, [ref]$tokens, [ref]$errors)",
            "tee-object -filepath $log",
            "convertfrom-json",
            "invoke-webrequest 'https://example.invalid/x.exe' -outfile $installer",
            "$signature = get-authenticodesignature $installer",
            "$versionout = (get-content -raw -encoding utf8 $verout).trim()",
            "$runtime = \"${env:programfiles(x86)}\\microsoft\\edgewebview\\application\\*\\msedgewebview2.exe\"",
            "if (!(test-path $runtime)) {",
            "throw \"missing: $($errors[0].message)\"",
            "}",
        ] {
            assert!(!logical_line_runs_native(segment), "segment: {segment}");
        }
        // Runner/linker/interpreter-home/script-shell and
        // PS4 env names are dangerous to assign.
        for name in [
            "cargo_build_runner",
            "cargo_build_linker",
            "pythonhome",
            "npm_config_script_shell",
            "ps4",
        ] {
            assert!(is_dangerous_env_name(name), "name: {name}");
        }
        // Literal tracking covers block-nested, multiple
        // and plain-literal `-replace` assignments; the
        // shipped computed assignments stay untracked.
        let assignments = literal_string_assignments(&[
            "if ($true) { $exe='pwsh' }".to_owned(),
            "$a,$exe2='x','pwsh'".to_owned(),
            "$exe3=('pwshx' -replace 'x')".to_owned(),
            "$e=('envx:PATH' -replace 'x')".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'".to_owned(),
            "$installer = Join-Path $env:RUNNER_TEMP 'WebView2Setup.exe'".to_owned(),
        ]);
        for (name, value) in [
            ("exe", "pwsh"),
            ("a", "x"),
            ("exe2", "pwsh"),
            ("exe3", "pwsh"),
            ("e", "env:path"),
        ] {
            assert!(
                assignments.contains(&(name.to_owned(), value.to_owned())),
                "assignment {name}={value}: {assignments:?}"
            );
        }
        assert!(!assignments.iter().any(|(name, _)| name == "tools"));
        assert!(!assignments.iter().any(|(name, _)| name == "installer"));
        // Constructed quoted expressions are tracked for
        // the use-site guards; shipped cmdlet-computed
        // paths are not.
        let constructed = constructed_expression_variables(&[
            "$exe=('pwshx' -replace 'x+')".to_owned(),
            "$e=('envx:PATH' -replace 'x+')".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'".to_owned(),
            "$exe2 = (Resolve-Path .\\target\\vela-desktop.exe).Path".to_owned(),
        ]);
        assert_eq!(constructed, ["exe".to_owned(), "e".to_owned()]);
        // `command_not_found_handle` parses as a shadow
        // definition like the gate tools.
        assert_eq!(
            function_definition_name("command_not_found_handle() { echo hi; }").as_deref(),
            Some("command_not_found_handle")
        );
        // A native command nested in a block or argument
        // parentheses resets `$LASTEXITCODE` like a bare
        // trailing one; the shipped keyword/cmdlet shapes
        // and a merely assigned scriptblock literal do not.
        for segment in [
            "if ($true) { clip }",
            "write-host (clip)",
            "write-host @(clip)",
            "foreach-object { clip }",
            "1 | foreach-object { clip }",
            "else { clip }",
            "try { clip } catch { }",
            // Parentheses glued to a cast/parameter/
            // comma/hashtable/method-argument prefix
            // still run the inner command.
            "write-host ([string](hostname))",
            "write-host -object:(hostname)",
            "write-host @('x',(hostname))",
            "write-host @{a=(hostname)}",
            "write-host ('x'.replace('x',(hostname)))",
            "[string](hostname)",
        ] {
            assert!(logical_line_runs_native(segment), "segment: {segment}");
        }
        for segment in [
            "foreach ($expected in $expectedlines) {",
            "if (-not $text.contains($expected)) { throw \"missing\" }",
            "if ($lastexitcode) { exit $lastexitcode }",
            "write-host (get-date)",
            "write-host @('a','b')",
            "write-host \"{ clip }\"",
            "$sb = { clip }",
            "$sb={clip}",
            "$x = 'clip'",
            "$runtime = \"${env:programfiles(x86)}\\microsoft\\edgewebview\\application\\*\\msedgewebview2.exe\"",
            "if ($p1.exitcode -ne 0) { throw \"x\" }",
            // Cmdlet inners behind the same prefixes,
            // and the shipped ParseFile shape, do not
            // reset `$LASTEXITCODE`.
            "write-host ([string](get-date))",
            "write-host -object:(get-date)",
            "[void][system.management.automation.language.parser]::parsefile((resolve-path 'tools/x.ps1').path, [ref]$tokens, [ref]$errors)",
        ] {
            assert!(!logical_line_runs_native(segment), "segment: {segment}");
        }
        // Constructed `find` primaries are banned like the
        // literal executing ones; literal read-only
        // primaries stay allowed.
        for token in [
            "-exec", "-execdir", "-ok", "-delete", "-$e", "-e$x", "-e*", "-${e}",
        ] {
            assert!(find_argument_is_banned(token), "token: {token}");
        }
        for token in [
            "-name",
            "-maxdepth",
            "-type",
            "-print",
            "-o",
            "-path",
            "*.toml",
            ".",
        ] {
            assert!(!find_argument_is_banned(token), "token: {token}");
        }
        // `forfiles` reduces to its own name and parses as
        // a shadow definition, like gdb/go/java/sqlite3.
        assert_eq!(
            effective_tokens("forfiles /p . /m *.toml /c \"cmd /c echo hi\"")
                .first()
                .map(String::as_str),
            Some("forfiles")
        );
        assert!(is_function_definition("function forfiles { }"));
        // Loader library-path env is dangerous to assign.
        assert!(is_dangerous_env_name("ld_library_path"));
        // Case-variant replace resolves in the literal
        // tracker; split/method/subscript constructions
        // and condition assignments are tracked for the
        // use-site guards, while shipped computed
        // assignments stay untracked.
        let assignments = literal_string_assignments(&[
            "$e=('envx:PATH' -creplace 'x')".to_owned(),
            "$exe=('pwshx' -ireplace 'x')".to_owned(),
            "if (($exe2='tar')) { }".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'".to_owned(),
        ]);
        for (name, value) in [("e", "env:path"), ("exe", "pwsh"), ("exe2", "tar")] {
            assert!(
                assignments.contains(&(name.to_owned(), value.to_owned())),
                "assignment {name}={value}: {assignments:?}"
            );
        }
        assert!(!assignments.iter().any(|(name, _)| name == "tools"));
        let constructed = constructed_expression_variables(&[
            "$a=('pwsh,x' -csplit ',')[0]".to_owned(),
            "$b=(('tarx').Remove(3))".to_owned(),
            "$c=@('tar','x')[0]".to_owned(),
            "if (($d=('pwshx' -creplace 'x+'))) { }".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'".to_owned(),
            "$installer = Join-Path $env:RUNNER_TEMP 'WebView2Setup.exe'".to_owned(),
            "$exe = (Resolve-Path .\\target\\vela-desktop.exe).Path".to_owned(),
        ]);
        assert_eq!(
            constructed,
            [
                "a".to_owned(),
                "b".to_owned(),
                "c".to_owned(),
                "d".to_owned()
            ]
        );
        // Construction through an intermediate variable
        // (method/index/member/interpolation) is tracked
        // the same way; a plain chain and the shipped
        // cmdlet-computed assignments are not.
        let constructed = constructed_expression_variables(&[
            "$s='tarx'".to_owned(),
            "$exe=$s.Remove(3)".to_owned(),
            "$exe2=$a[0]".to_owned(),
            "$exe3=$h.exe".to_owned(),
            "$exe4=\"$s\"".to_owned(),
            "$e=$s.Remove(8)".to_owned(),
            "$plain=$s".to_owned(),
            "$tools = Join-Path $env:RUNNER_TEMP 'vela-webview'".to_owned(),
            "$exe5 = (Resolve-Path .\\target\\vela-desktop.exe).Path".to_owned(),
        ]);
        assert_eq!(
            constructed,
            [
                "exe".to_owned(),
                "exe2".to_owned(),
                "exe3".to_owned(),
                "exe4".to_owned(),
                "e".to_owned()
            ]
        );
        // `RUSTFMT` selects the fmt gate binary.
        assert!(is_dangerous_env_name("rustfmt"));
    }

    const REAL_RELEASE_YML: &str = include_str!("../../../.github/workflows/release.yml");
    const REAL_CI_YML: &str = include_str!("../../../.github/workflows/ci.yml");
    const REAL_ACCEPTANCE_YML: &str =
        include_str!("../../../.github/workflows/windows-worktree-acceptance.yml");
    const REAL_VELA_YAML: &str = include_str!("../../../.vela.yaml");

    #[test]
    fn shipped_verify_config_covers_frontend_workflows_and_docs() {
        check_verify_config_text(REAL_VELA_YAML).unwrap();
        for mutated in [
            REAL_VELA_YAML.replace("pnpm --dir apps/web typecheck", "echo skip"),
            REAL_VELA_YAML.replace("pnpm --dir apps/web build", "echo skip"),
            REAL_VELA_YAML.replace("\"apps/web/**\"", "\"apps/web/src/**\""),
            REAL_VELA_YAML.replace("\".github/**\"", "\".github/workflows/**\""),
            REAL_VELA_YAML.replace("\"*.md\"", "\"*.txt\""),
            REAL_VELA_YAML.replace("check-workflow-pins", "echo skip"),
        ] {
            assert!(
                check_verify_config_text(&mutated).is_err(),
                "must reject verify config mutation"
            );
        }
        assert!(parse_args("check-verify-config", &owned(&["extra"]), &[], &[], 0).is_err());
    }

    #[test]
    fn pinned_workflow_files_reject_round17_non_script_mutations() {
        check_pinned_workflow_texts(REAL_RELEASE_YML, REAL_CI_YML, REAL_ACCEPTANCE_YML).unwrap();

        // P1: the dispatch-skipped wsl-smoke job impersonates
        // the required `checks` context while the real
        // aggregator is renamed away from it.
        let impersonated = REAL_CI_YML
            .replacen(
                "  wsl-smoke:\n    if:",
                "  wsl-smoke:\n    name: checks\n    if:",
                1,
            )
            .replacen(
                "  checks:\n    if: always()",
                "  checks:\n    name: checks-aggregator\n    if: always()",
                1,
            );
        // P2: a toolchain setup step is deleted, and a second
        // toolchain step with another exact version is added.
        let toolchain_deleted = REAL_CI_YML.replacen(
            "      - uses: dtolnay/rust-toolchain@d915a31d3cb64096b97269d1c7dd6373c82e7d31 # v1\n        with:\n          toolchain: 1.100.1\n",
            "",
            1,
        );
        let toolchain_replaced = REAL_CI_YML.replacen(
            "          toolchain: 1.100.1\n",
            "          toolchain: 1.100.1\n      - uses: dtolnay/rust-toolchain@d915a31d3cb64096b97269d1c7dd6373c82e7d31 # v1\n        with:\n          toolchain: 1.85.0\n",
            1,
        );
        // P3: the workflow is renamed (dispatch-only conditions
        // keyed on the workflow name go permanently false) and
        // an extra trigger is added.
        let renamed = REAL_CI_YML.replacen("name: CI\n", "name: CI2\n", 1);
        let extra_trigger = REAL_CI_YML.replacen(
            "  workflow_dispatch:\n",
            "  workflow_dispatch:\n  schedule:\n    - cron: '0 0 * * *'\n",
            1,
        );
        for mutated_ci in [
            impersonated,
            toolchain_deleted,
            toolchain_replaced,
            renamed,
            extra_trigger,
        ] {
            assert_ne!(mutated_ci, REAL_CI_YML);
            assert!(
                check_pinned_workflow_texts(REAL_RELEASE_YML, &mutated_ci, REAL_ACCEPTANCE_YML)
                    .is_err(),
                "whole-file pin must reject non-script ci.yml mutation"
            );
        }

        // P2: release dispatch defaults are changed so a manual
        // dispatch publishes stable / a fixed version by default.
        for mutated_release in [
            REAL_RELEASE_YML.replacen("        default: beta\n", "        default: stable\n", 1),
            REAL_RELEASE_YML.replacen(
                "        type: string\n",
                "        type: string\n        default: 9.9.9\n",
                1,
            ),
        ] {
            assert_ne!(mutated_release, REAL_RELEASE_YML);
            assert!(
                check_pinned_workflow_texts(&mutated_release, REAL_CI_YML, REAL_ACCEPTANCE_YML)
                    .is_err(),
                "whole-file pin must reject release.yml on: mutation"
            );
        }

        // The workflows directory holds exactly the pinned
        // files: an added workflow could impersonate a
        // required check, a removed one is a deleted gate.
        let dir = tempfile::tempdir().unwrap();
        for (label, _) in PINNED_WORKFLOW_SHA256 {
            fs::write(dir.path().join(label), "").unwrap();
        }
        check_workflow_dir_exact(dir.path()).unwrap();
        fs::write(dir.path().join("evil.yml"), "").unwrap();
        assert!(check_workflow_dir_exact(dir.path()).is_err());
        fs::remove_file(dir.path().join("evil.yml")).unwrap();
        fs::remove_file(dir.path().join("ci.yml")).unwrap();
        assert!(check_workflow_dir_exact(dir.path()).is_err());
    }

    #[test]
    fn shipped_workflows_pass_structural_release_checks() {
        check_release_workflow_docs(REAL_RELEASE_YML, REAL_CI_YML, REAL_ACCEPTANCE_YML).unwrap();
        // Even a benign script edit (here a heredoc added to
        // repo-checks) is rejected until the pin table is
        // updated in the same PR: that is the structural
        // remedy for the denylist spelling race.
        let ci_with_heredoc = REAL_CI_YML.replace(
            "        run: cargo test --locked -p xtask\n",
            "        run: |\n          cat <<PY\n          hello\n          PY\n          cargo test --locked -p xtask\n",
        );
        assert_ne!(ci_with_heredoc, REAL_CI_YML);
        assert!(check_release_workflow_docs(
            REAL_RELEASE_YML,
            &ci_with_heredoc,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
    }

    #[test]
    fn pinned_run_scripts_reject_round15_spellings_and_new_jobs() {
        // PR #439 round 15: each of these script spellings
        // bypassed a denylist guard; the exact script pin
        // rejects all of them without naming the spelling.
        let clippy = "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n";
        for suffix in [
            "; Write-Host 'x',(hostname)",
            "; $LASTEXITCODE,$x=0,1",
            "; 1 | ForEach-Object -Process ($sb)",
            "; $exe=[string]$s.Remove(3); Start-Process -FilePath $exe -Wait",
            "; $env:PSModulePath='x'",
            "; $env:RUNNER_TEMP='x'",
        ] {
            let mutated = REAL_CI_YML.replace(
                clippy,
                &format!("        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings{suffix}\n"),
            );
            assert_ne!(mutated, REAL_CI_YML);
            assert!(
                check_release_workflow_docs(REAL_RELEASE_YML, &mutated, REAL_ACCEPTANCE_YML)
                    .is_err(),
                "pinned scripts must reject suffix {suffix}"
            );
        }
        // A whole new job (unguarded scripts) and a non-string
        // run value are rejected too.
        let new_job = format!(
            "{REAL_CI_YML}  extra-job:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo hi\n"
        );
        assert!(
            check_release_workflow_docs(REAL_RELEASE_YML, &new_job, REAL_ACCEPTANCE_YML).is_err()
        );
        let non_string_run = REAL_CI_YML.replace(
            "        run: cargo test --locked -p xtask\n",
            "        run: [cargo, test]\n",
        );
        assert_ne!(non_string_run, REAL_CI_YML);
        assert!(check_release_workflow_docs(
            REAL_RELEASE_YML,
            &non_string_run,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
    }

    #[test]
    fn if_conditions_and_permissions_are_positional_and_exact() {
        // PR #439 round 16 P1: the dispatch-only condition is
        // false on PR/push and under release workflow_call, so
        // putting it on a gate step (clippy, or the checker step
        // itself) skipped that step while the job stayed green.
        // Only the shipped optional positions may carry it.
        let dispatch = "if: github.event_name == 'workflow_dispatch' && github.workflow == 'CI'";
        for mutated_ci in [
            REAL_CI_YML.replace(
                "      - name: Clippy\n",
                &format!("      - name: Clippy\n        {dispatch}\n"),
            ),
            REAL_CI_YML.replace(
                "      - name: Check release workflow permissions and structure\n",
                &format!(
                    "      - name: Check release workflow permissions and structure\n        {dispatch}\n"
                ),
            ),
            // Renaming a gate step to an optional step's name does
            // not qualify: its run shape does not match.
            REAL_CI_YML.replace(
                "      - name: Clippy\n",
                &format!(
                    "      - name: Smoke test the optional browser MCP server\n        {dispatch}\n"
                ),
            ),
            // always() only on evidence uploads / checks job.
            REAL_CI_YML.replace(
                "      - name: Clippy\n",
                "      - name: Clippy\n        if: always()\n",
            ),
            // Dispatch condition on a whole gate job.
            REAL_CI_YML.replace(
                "  native-linux:\n",
                &format!("  native-linux:\n    {dispatch}\n"),
            ),
        ] {
            assert_ne!(mutated_ci, REAL_CI_YML);
            assert!(
                check_release_workflow_docs(REAL_RELEASE_YML, &mutated_ci, REAL_ACCEPTANCE_YML)
                    .is_err(),
                "non-positional if condition must be rejected"
            );
        }
        // Dispatch condition outside ci.yml (acceptance evidence
        // step) is simply false there and must be rejected too.
        let mutated_acc = REAL_ACCEPTANCE_YML.replace("if: always()", dispatch);
        assert_ne!(mutated_acc, REAL_ACCEPTANCE_YML);
        assert!(check_release_workflow_docs(REAL_RELEASE_YML, REAL_CI_YML, &mutated_acc).is_err());
        // P3: permissions are exact mappings, so extra write
        // scopes cannot hide beside contents: read (top-level,
        // job-level, and beside publish's contents: write), and
        // the read-all string form is not accepted.
        let top_extra = REAL_CI_YML.replacen(
            "permissions:\n  contents: read\n",
            "permissions:\n  contents: read\n  id-token: write\n",
            1,
        );
        assert_ne!(top_extra, REAL_CI_YML);
        assert!(
            check_release_workflow_docs(REAL_RELEASE_YML, &top_extra, REAL_ACCEPTANCE_YML).is_err()
        );
        let job_extra = REAL_CI_YML.replacen(
            "  repo-checks:\n    runs-on: ubuntu-24.04\n",
            "  repo-checks:\n    permissions:\n      contents: read\n      actions: write\n    runs-on: ubuntu-24.04\n",
            1,
        );
        assert_ne!(job_extra, REAL_CI_YML);
        assert!(
            check_release_workflow_docs(REAL_RELEASE_YML, &job_extra, REAL_ACCEPTANCE_YML).is_err()
        );
        let publish_extra = REAL_RELEASE_YML.replacen(
            "      contents: write\n",
            "      contents: write\n      id-token: write\n",
            1,
        );
        assert_ne!(publish_extra, REAL_RELEASE_YML);
        assert!(
            check_release_workflow_docs(&publish_extra, REAL_CI_YML, REAL_ACCEPTANCE_YML).is_err()
        );
        let read_all = REAL_CI_YML.replacen(
            "permissions:\n  contents: read\n",
            "permissions: read-all\n",
            1,
        );
        assert_ne!(read_all, REAL_CI_YML);
        assert!(
            check_release_workflow_docs(REAL_RELEASE_YML, &read_all, REAL_ACCEPTANCE_YML).is_err()
        );
    }

    #[test]
    fn release_workflow_structure_rejects_security_and_release_regressions() {
        let ok = REAL_RELEASE_YML;
        let ci_ok = REAL_CI_YML;
        assert!(check_release_workflow_docs(
            &ok.replace("contents: read", "contents: write"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("persist-credentials: false", "persist-credentials: true"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("--latest=false", "--latest=true"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("--prerelease", "--draft"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("vela-test-model", "vela-desktop"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("verify-zip", "echo skip"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("GH_REPO:", "OTHER_REPO:"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("persist-credentials: false", "persist-credentials: true"),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("--ignore-scripts", ""),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("python3 tools/test-verify-codex-acp-bundle.py", ""),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("tools/test-windows-live-acp.ps1", "tools/removed.ps1"),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("tools/test-webview-accessibility.ps1", "tools/removed.ps1"),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("check-verify-config", "echo skip"),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace(
                "node --test apps/web/tests/windows-webview.test.cjs",
                "echo skip"
            ),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace("python3 tools/test-check-windows-smoke.py", "echo skip"),
            REAL_ACCEPTANCE_YML
        )
        .is_err());
        assert!(check_release_workflow_docs(
            &ok.replace("python tools/check-windows-smoke.py", "echo skip"),
            ci_ok,
            REAL_ACCEPTANCE_YML
        )
        .is_err());
    }
    #[test]
    fn release_gate_rejects_deleted_jobs_and_disabled_execution() {
        let ok = REAL_RELEASE_YML;
        let ci_ok = REAL_CI_YML;
        let acc_ok = REAL_ACCEPTANCE_YML;
        // Deleted / renamed required CI jobs.
        for (mutation_index, mutated_ci) in [
            ci_ok.replace("  ade-headless:", "  ade-headless-removed:"),
            ci_ok.replace("  native-windows:", "  native-windows-removed:"),
            ci_ok.replace("  repo-checks:", "  repo-checks-removed:"),
            ci_ok.replace("  checks:", "  checks-removed:"),
            // Aggregator no longer waits for a required job.
            ci_ok.replace(
                "needs: [repo-checks, native-linux, native-windows, windows-worktrees, ade-headless, wsl-smoke]",
                "needs: [repo-checks, native-linux, windows-worktrees, ade-headless, wsl-smoke]",
            ),
            // continue-on-error / if: false on a gate job and step,
            // in plain and expression spellings.
            ci_ok.replace(
                "  repo-checks:\n",
                "  repo-checks:\n    continue-on-error: true\n",
            ),
            ci_ok.replace(
                "  native-linux:\n",
                "  native-linux:\n    if: false\n",
            ),
            ci_ok.replace(
                "      - name: Check release workflow permissions and structure\n",
                "      - name: Check release workflow permissions and structure\n        if: ${{ false }}\n",
            ),
            ci_ok.replace(
                "        run: cargo run --locked -p xtask -- check-release-workflow\n",
                "        continue-on-error: ${{ true }}\n        run: cargo run --locked -p xtask -- check-release-workflow\n",
            ),
            // Required command echoed instead of executed, and
            // failure swallowed in shell.
            ci_ok.replace(
                "pnpm --dir apps/web typecheck",
                "echo pnpm --dir apps/web typecheck",
            ),
            ci_ok.replace(
                "run: cargo test --locked -p vela-core\n",
                "run: cargo test --locked -p vela-core || true\n",
            ),
            // Reusable-workflow job pointed elsewhere.
            ci_ok.replace(
                "uses: ./.github/workflows/windows-worktree-acceptance.yml",
                "uses: ./.github/workflows/ci.yml",
            ),
            // `always()` on a gate job runs it despite a failed need.
            ci_ok.replace(
                "  native-linux:\n",
                "  native-linux:\n    if: always()\n",
            ),
            // Dead code / mentions impersonating a required command.
            ci_ok.replace(
                "        run: cargo run --locked -p xtask -- check-release-workflow\n",
                "        run: |\n          exit 0\n          cargo run --locked -p xtask -- check-release-workflow\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: true # cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: ': cargo test --locked -p vela-core'\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: false && cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core &\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: Write-Output cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: if false; then cargo test --locked -p vela-core; fi\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cat <<'EOF'\n          cargo test --locked -p vela-core\n          EOF\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f() {\n            cargo test --locked -p vela-core\n          }\n",
            ),
            // Failure-swallowing spelling variants.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || echo ok\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core||true\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core ||  true\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          set +o errexit\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: $ErrorActionPreference='Continue'; cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: $ErrorActionPreference = 'continue'; cargo test --locked -p vela-core\n",
            ),
            // Aggregator env wiring and failure exit.
            ci_ok.replace(
                "REPO_CHECKS: ${{ needs.repo-checks.result }}",
                "REPO_CHECKS: success",
            ),
            ci_ok.replace(
                "              echo \"Required job failed: $result\"\n              exit 1",
                "              echo \"Required job failed: $result\"\n              exit 0",
            ),
            // Checkout of other code, container shim, self-hosted.
            ci_ok.replacen(
                "          persist-credentials: false\n",
                "          persist-credentials: false\n          ref: main\n",
                1,
            ),
            ci_ok.replacen(
                "          persist-credentials: false\n",
                "          persist-credentials: false\n          repository: someone/else\n",
                1,
            ),
            ci_ok.replace(
                "  repo-checks:\n",
                "  repo-checks:\n    container: shim:latest\n",
            ),
            ci_ok.replacen("runs-on: ubuntu-24.04", "runs-on: [self-hosted]", 1),
            // defaults / strategy / shell overrides.
            ci_ok.replace(
                "  repo-checks:\n",
                "  repo-checks:\n    defaults:\n      run:\n        shell: bash\n",
            ),
            ci_ok.replace(
                "  repo-checks:\n",
                "  repo-checks:\n    strategy:\n      matrix:\n        os: [ubuntu-24.04]\n",
            ),
            ci_ok.replace(
                "        run: cargo run --locked -p xtask -- check-release-workflow\n",
                "        shell: python\n        run: cargo run --locked -p xtask -- check-release-workflow\n",
            ),
            // Conditional execution impersonating a required command.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: test -f /nonexistent && cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          if [ 1 -eq 2 ]; then\n          cargo test --locked -p vela-core\n          fi\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          echo \"\n          cargo test --locked -p vela-core\n          \"\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          <#\n          cargo test --locked -p vela-core\n          #>\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          foreach ($i in @()) {\n            cargo test --locked -p vela-core\n          }\n",
            ),
            // Appended arguments that make the command test nothing.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core nonexistent_filter\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core -- --list\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: RUSTFLAGS=--cap-lints=allow cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "  native-windows:\n",
                "  native-windows:\n    env:\n      RUSTFLAGS: --cap-lints=allow\n",
            ),
            // Bare-token mentions instead of running the acceptance.
            ci_ok.replace(
                "cargo test --release --locked -p vela-core --lib tests::approval_controls_gate_builtin_tools_in_windows_desktop -- --ignored --exact --nocapture",
                "grep -r approval_controls_gate_builtin_tools_in_windows_desktop crates",
            ),
            ci_ok.replace(
                "[void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path 'tools/test-windows-live-acp.ps1').Path, [ref]$tokens, [ref]$errors)",
                "ls tools/test-windows-live-acp.ps1",
            ),
            // Aggregator script gutted while keeping every needle.
            ci_ok.replace(
                "              echo \"Required job failed: $result\"\n              exit 1",
                "              echo \"Required job failed: $result\"",
            ),
            ci_ok.replace(
                "        run: |\n          for result in",
                "        run: |\n          REPO_CHECKS=success\n          for result in",
            ),
            ci_ok.replace(
                "      - name: Verify required jobs\n",
                "      - name: Prime env\n        run: echo \"REPO_CHECKS=success\" >> \"$GITHUB_ENV\"\n      - name: Verify required jobs\n",
            ),
            // Swallow variants: case, exit spelling, || whitelist,
            // set tokens, preference scope, LASTEXITCODE setter.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          Exit 0\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core; exit 00\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || command true\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || /bin/true\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          set -o pipefail +e\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: $global:ErrorActionPreference='SilentlyContinue'; cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          Set-Variable LASTEXITCODE 0\n",
            ),
            // exec / trap / tool shadowing.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          exec true\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          trap 'exit 0' EXIT\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo() { true; }\n          cargo test --locked -p vela-core\n",
            ),
            // Code identity: checkout other code in run:, unknown
            // action, PATH shim via GITHUB_PATH.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: echo \"/tmp/shims\" >> \"$GITHUB_PATH\"\n",
            ),
            ci_ok.replacen(
                "uses: dtolnay/rust-toolchain@",
                "uses: someone/shim-action@",
                1,
            ),
            // Trigger filters that stop CI from starting.
            ci_ok.replace(
                "  pull_request:\n    branches: [main]",
                "  pull_request:\n    branches: [nonexistent]",
            ),
            ci_ok.replace(
                "  push:\n    branches: [main]",
                "  push:\n    branches: [main]\n    paths: ['never/**']",
            ),
            // `|| { ... }` guard blocks must contain a failing
            // terminator, and loop control needs a real loop.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { true; }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { echo ok; }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core || {\n            true\n          }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || break\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || continue\n",
            ),
            // exit arguments that can be zero are exit 0.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          exit +0\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          exit -0\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          exit $(true)\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          exit $code\n",
            ),
            // pwsh: a trailing native command resets LASTEXITCODE.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          git --version\n",
            ),
            ci_ok.replace(
                "          pnpm --dir apps/web install --frozen-lockfile\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          pnpm --dir apps/web typecheck\n",
                "          pnpm --dir apps/web install --frozen-lockfile\n          pnpm --dir apps/web typecheck\n",
            ),
            // Conditional opener not at line start.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          echo x; if [ 1 -eq 2 ]; then\n          cargo test --locked -p vela-core\n          fi\n",
            ),
            // Env allowlist: top-level, job and step spellings.
            ci_ok.replace(
                "name: CI\n",
                "name: CI\nenv:\n  RUSTFLAGS: --cap-lints=allow\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      BASH_ENV: /tmp/shim.sh\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      RUSTC_WRAPPER: /bin/true\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      CARGO_BUILD_RUSTC_WRAPPER: /bin/true\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      NODE_OPTIONS: --require /tmp/shim.js\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      PYTHONPATH: /tmp/shims\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      HOME: /tmp/fake\n",
            ),
            ci_ok.replace(
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  native-windows:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      CARGO_HOME: /tmp/fake\n",
            ),
            ci_ok.replace(
                "      - name: Clippy\n        run: cargo clippy",
                "      - name: Clippy\n        env:\n          HOME: /tmp/fake\n        run: cargo clippy",
            ),
            // PATH/tool shadowing inside run:, quote-split names.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export PATH=/tmp/shims:$PATH\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          PATH=/tmp/shims:$PATH\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          hash -p /bin/true cargo\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          eval \"cargo() { true; }\"\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export RUST''FLAGS=--cap-lints=allow\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          x=GITHUB''_ENV\n          echo \"REPO_CHECKS=success\" >> \"${!x}\"\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $env:PATH = \"/tmp/shims;$env:PATH\"\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // First-token prefix bypasses.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          command exec true\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          command exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          \\exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          /usr/bin/git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          command git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Alias -Name cargo -Value true\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          sal cargo true\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // ParseFile failure line gutted.
            ci_ok.replace(
                "if ($errors.Count -gt 0) { throw \"Parse errors in tools/test-windows-live-acp.ps1:",
                "if ($errors.Count -gt 0) { Write-Host \"Parse errors in tools/test-windows-live-acp.ps1:",
            ),
            // Artifact identity swaps via with:.
            ci_ok.replace(
                "          name: wsl-smoke\n          path: ubuntu.tar\n",
                "          name: wsl-smoke\n          path: /usr/bin/true\n",
            ),
            ci_ok.replace(
                "          name: wsl-smoke\n      - name: Smoke test the WSL2 bridge",
                "          name: wsl-smoke\n          repository: someone/else\n      - name: Smoke test the WSL2 bridge",
            ),
            ci_ok.replace(
                "          name: wsl-smoke\n      - name: Smoke test the WSL2 bridge",
                "          name: wsl-smoke\n          run-id: 12345\n      - name: Smoke test the WSL2 bridge",
            ),
            ci_ok.replace(
                "          name: wsl-smoke\n      - name: Smoke test the WSL2 bridge",
                "          name: wsl-smoke\n          github-token: ${{ github.token }}\n      - name: Smoke test the WSL2 bridge",
            ),
            ci_ok.replace(
                "          components: rustfmt, clippy\n",
                "          components: rustfmt\n",
            ),
            // pwsh LASTEXITCODE guard weakened: exact line only.
            ci_ok.replacen(
                "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
                "if ($LASTEXITCODE -eq 999) { exit $LASTEXITCODE }",
                1,
            ),
            ci_ok.replacen(
                "if ($LASTEXITCODE) { exit $LASTEXITCODE }",
                "if ($LASTEXITCODE) { Write-Host ok }",
                1,
            ),
            // `|| {}` terminator must be at the block top level,
            // and exit codes are limited to 1..=255.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { if [ 1 -eq 2 ]; then exit 1; fi; }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core || {\n            if [ 1 -eq 2 ]; then\n              exit 1\n            fi\n          }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { if [ 1 -eq 2 ]; then false; fi; }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core\n          exit 256\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || exit 256\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { exit 256; }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings || { if ($x) { throw \"x\" } }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings || {\n            if ($x) {\n              throw \"x\"\n            }\n          }\n",
            ),
            // Env quote/backslash splitting for every dangerous
            // name, and indirect assignment spellings.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export PA''TH=/tmp/shims:$PATH\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export BASH\"\"_ENV=/tmp/x\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export PA\\TH=/tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export HO''ME=/tmp/fake\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          export LD''_PRELOAD=/tmp/shim.so\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          printf -v PATH /tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          printf -vPATH /tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          for PATH in /tmp/shims; do :; done\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          declare -n ref=PATH; ref=/tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          read -r PATH <<< /tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          while read -r PATH; do :; done < /tmp/x\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          ${env:PATH} = \"/tmp/shims\"\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item env:PATH /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path env:PATH -Value /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // First-token prefix spellings and spaced function
            // definitions.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          FOO=1 exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          'exit' 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          e''xit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          FOO=1 git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          FOO=1 exec true\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          &'exit' 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f () {\n            cargo test --locked -p vela-core\n          }\n",
            ),
            // `&&` lists swallow failures like `|| true` when
            // more script follows.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo test --locked -p vela-core && true\n          echo ok\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core && true; echo ok\n",
            ),
            // Terminators backgrounded/pipelined run in a
            // subshell and let the guard block return 0.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { exit 1 & }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { false & }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || exit 1 &\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { exit 1 | cat; }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core || { exit 1; } & echo ok\n",
            ),
            // Terminator/tool function shadowing in every
            // spelling, including behind then and with
            // whitespace inside the parentheses.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          exit() { :; }\n          cargo test --locked -p vela-core || { exit 1; }\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          false() { return 0; }\n          cargo test --locked -p vela-core || false\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cargo( ) { :; }\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          if true; then cargo() { :; }; fi\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f( ) {\n            cargo test --locked -p vela-core\n          }\n",
            ),
            // First-token spellings: quoted assignment value,
            // $'...' quoting, time prefix.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          FOO=\"a b\" exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          $'exit' 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          e$''xit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          time exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          time -p exit 0\n          cargo test --locked -p vela-core\n",
            ),
            // Indirect env assignment at any command position,
            // constructed names, unset + ${name:=}.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          if read -r PATH <<< /tmp/shims; then :; fi\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          if printf -v PATH /tmp/shims; then :; fi\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          if declare -n ref=PATH; then :; fi\n          ref=/tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          unset PATH; : ${PATH:=/tmp/shims}\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          : ${PATH:=/tmp/shims}\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          n=PA; n+=TH; declare \"$n=/tmp/shims\"\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          n=PATH; read $n <<< /tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          n=PATH; printf -v \"$n\" /tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if ($true) { Set-Item env:PATH /tmp/shims }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $n = 'PATH'; Set-Item env:$n /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // A self-written shim at a path prefix is not the
            // gate tool.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          mkdir -p /tmp/shims\n          printf '#!/bin/sh\\nexit 0\\n' > /tmp/shims/cargo\n          chmod +x /tmp/shims/cargo\n          /tmp/shims/cargo test --locked -p vela-core\n",
            ),
            // select loop body may never execute.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          select x in a; do\n            cargo test --locked -p vela-core\n          done\n",
            ),
            // Case branches and brace blocks hide commands
            // from segment-start guards.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) exit 0;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) cargo() { :; };; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) read PATH <<< /tmp/shims;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) git checkout HEAD~1;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) exec true;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) hash -p /tmp/shims/cargo cargo;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in x) trap 'exit 0' EXIT;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f() { exit 0; }; f\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f() { git checkout HEAD~1; }; f\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          c=exit; $c 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          c=eval; $c 'exit 0'\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          c=export; n=PATH; $c \"$n=/tmp/shims\"\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          c=declare; $c -n ref=PATH; ref=/tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          ex\\\n          it 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          PA\\\n          TH=/tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          car\\\n          go() { :; }\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          ev\\\n          al 'exit 0'\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          $'\\x65xit' 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          $'\\145xit' 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          FOO=(a b) exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          time cargo() { echo shim; }\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f=n; declare -$f ref=PATH; ref=/tmp/shims\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          f=e; set +$f\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          cd /tmp/fake\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          pushd /tmp/fake\n          cargo test --locked -p vela-core\n",
            ),
            // pwsh brace blocks, dynamic invocation,
            // constructed env paths and directory changes.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if ($true) { exit 0 }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if ($true) { function cargo { } }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if ($true) { Set-Alias cargo true }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          try { exit 0 } catch { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb = { Write-Host hi }; & $sb\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          ex`\n          it 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e = 'env:PATH'; Set-Item $e /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Location /tmp/fake\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Out-File env:PATH -InputObject /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Add-Content env:PATH /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Clear-Content env:PATH\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: cargo test --locked -p vela-core\n        working-directory: /tmp/fake\n",
            ),
            // Command-position blind spots: redirection
            // prefixes, subshells, case patterns carrying
            // expansions, backtick substitution.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          >/tmp/x exit 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          2>/dev/null git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          (git checkout HEAD~1)\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          case x in $x)exit 0;; esac\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          echo `git checkout HEAD~1`\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          x=`git checkout HEAD~1`\n          cargo test --locked -p vela-core\n",
            ),
            // Wrapper / nested-shell spellings of the
            // same banned commands.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          env git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          timeout 30 git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          nohup git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          sudo git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          coproc git checkout HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          bash -c 'git checkout HEAD~1'\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          find . -exec git checkout HEAD~1 \\;\n          cargo test --locked -p vela-core\n",
            ),
            // Shadow definition and error-handling
            // residuals, constructed git subcommands and
            // tree-mutating equivalents.
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          $'\\u0065xit' 0\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          shopt -u -o errexit\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          c=checkout; git $c HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          git 'check''out' HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          git check\\out HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          git bisect start HEAD~1 HEAD\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          git read-tree HEAD~1; git checkout-index -f -a\n          cargo test --locked -p vela-core\n",
            ),
            ci_ok.replace(
                "      - run: cargo test --locked -p vela-core\n",
                "      - run: |\n          git -c alias.co=checkout co HEAD~1\n          cargo test --locked -p vela-core\n",
            ),
            // pwsh: glued braces, dynamic invocation,
            // same-line trailing native, provider and
            // directory residuals, shadow definitions.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          try{exit 0}catch{}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if ($true) { } else{exit 0}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={exit 0}; Invoke-Command $sb\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $a=@('exit'); & $a[0] 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={Write-Host hi}; $sb.Invoke()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          & ('ex'+'it') 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          [Environment]::Exit(0)\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item variable:LASTEXITCODE 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Start-Process git -ArgumentList 'checkout','HEAD~1' -Wait\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          icm $sb\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          function cargo($x) { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          function global:cargo { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          filter cargo { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Push-Location /tmp/fake\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Pop-Location\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item env:/PATH /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cli env:PATH\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p='Con'+'tinue'; $ErrorActionPreference=$p\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; git --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            // Command-position blind spots: pwsh array
            // subexpression, fd-allocation redirection,
            // escaped/extglob case patterns.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          @(git checkout HEAD~1)\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          {fd}>/tmp/x exit 0\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          case \")\" in \\))exit 0;; esac\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          case x in @(x|y))exit 0;; esac\n          cargo test --locked -p xtask\n",
            ),
            // Wrapper flags are per command; env -S
            // executes its split string.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          env -i git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sudo -n git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sudo -E git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          setsid -c git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          xargs -i git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          env -S 'git checkout HEAD~1'\n          cargo test --locked -p xtask\n",
            ),
            // Nested shells / inline interpreters /
            // docker volume run, in separated-flag and
            // script-file spellings.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          bash -e -c 'git checkout HEAD~1'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          bash <<<'git checkout HEAD~1'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          bash /tmp/x.sh\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          python3 -c 'import subprocess; subprocess.run([\"git\",\"checkout\",\"HEAD~1\"])'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          node -e 'require(\"child_process\").execSync(\"git checkout HEAD~1\")'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          perl -e 'system(\"git checkout HEAD~1\")'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          docker run -v \"$PWD:/repo\" ubuntu:24.04 git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          pwsh -NoProfile -Command 'exit 0'\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Start-Process constructed arguments.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p='git'; Start-Process $p -ArgumentList @('checkout','HEAD~1') -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p='git'; Start-Process $p -ArgumentList ('check'+'out') -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Glued assignment RHS static/scriptblock
            // invocation.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $null=[System.Diagnostics.Process]::Start('git','checkout HEAD~1').WaitForExit()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $null=([Environment]::CurrentDirectory='/tmp/fake')\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb.InvokeReturnAsIs()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Trailing native resets $LASTEXITCODE:
            // pipeline segment, quoted call operator,
            // echo subexpression, batch file.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings | git --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; & 'git' --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; echo $(git --version)\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; .\\true.bat\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            // Bash function shadow with compound body.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          cargo() if true; then return 0; fi\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          cargo() while true; do return 0; done\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          cargo() case x in *) return 0;; esac\n          cargo test --locked -p xtask\n",
            ),
            // Provider aliases and wildcards.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cp env:FAKEPATH env:PATH\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          mv env:FAKEPATH env:PATH\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          del env:PATH\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item 'env:P?TH' /tmp/shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Git identity injection and archive export.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.co GIT_CONFIG_VALUE_0=checkout git co HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          GIT_DIR=/tmp/fake git status\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          git archive HEAD~1 | tar -x\n          cargo test --locked -p xtask\n",
            ),
            // EAP same-line masking: an earlier =Stop
            // does not cover a later constructed value.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p='Con'+'tinue'; $ErrorActionPreference='Stop'; $ErrorActionPreference=$p\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $ErrorActionPreference='Stop'; $PSNativeCommandUseErrorActionPreference=$false\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // `set -n` / noexec reads the rest of the step
            // without executing it.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          set -n\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          set -o noexec\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          set -en\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          set -onoexec\n          cargo test --locked -p xtask\n",
            ),
            // Shadowing `test` makes the version smoke
            // needle always true.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          test() { return 0; }\n          cargo test --locked -p xtask\n",
            ),
            // Cargo config env spellings silence clippy /
            // swap the compiler or pinned toolchain.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export CARGO_BUILD_RUSTFLAGS=--cap-lints=allow\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS=--cap-lints=allow\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export RUSTC_WORKSPACE_WRAPPER=/bin/true\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          RUSTUP_TOOLCHAIN=nightly\n          cargo test --locked -p xtask\n",
            ),
            // flock wraps the inner command; awk executes
            // system(); sed `e` executes its argument and
            // `-i` rewrites files in place.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          flock /tmp/lock git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          flock /tmp/lock -c 'git checkout HEAD~1'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          awk 'BEGIN{system(\"git checkout HEAD~1\")}'\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sed -n '1e git checkout HEAD~1' Cargo.toml\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sed -i 's/foo/bar/' tools/xtask/src/main.rs\n          cargo test --locked -p xtask\n",
            ),
            // Start-Process nested shell parameters in the
            // argument list, in full and abbreviated form.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='pwsh'; Start-Process -FilePath $exe -ArgumentList '-EncodedCommand,AAAA' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='pwsh'; Start-Process -FilePath $exe -ArgumentList '-enc,AAAA' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='pwsh'; Start-Process -FilePath $exe -ArgumentList '-c,AAAA' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Provider paths built by parenthesized
            // concatenation.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path ('env:'+'PATH') -Value C:\\shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path ('variable:'+'LASTEXITCODE') -Value 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path ('func'+'tion:cargo') -Value { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Trailing Windows native commands reset
            // $LASTEXITCODE before the guard reads it.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; hostname\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; whoami\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            // Constructed process execution in argument
            // position.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $psi=New-Object System.Diagnostics.ProcessStartInfo; Write-Host $p.Start()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Write-Host $p.Start()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Constructed `set -o` option name.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          x=noexec; set -o $x\n          cargo test --locked -p xtask\n",
            ),
            // rustup swaps the pinned toolchain.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          rustup override set stable\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          rustup default stable\n          cargo test --locked -p xtask\n",
            ),
            // Encoded/build rustdoc env spellings.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export CARGO_ENCODED_RUSTDOCFLAGS=--cap-lints=allow\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export CARGO_BUILD_RUSTDOC=/bin/true\n          cargo test --locked -p xtask\n",
            ),
            // Executing wrappers with no shipped use.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          watch -x git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          script -qec 'git checkout HEAD~1' /dev/null\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          strace -f -e trace=none git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          valgrind git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          xvfb-run git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          systemd-run git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          unshare git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          nsenter -t 1 -m git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            // Start-Process slash/colon encoded-command.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='pwsh'; Start-Process -FilePath $exe -ArgumentList '/EncodedCommand,AAAA' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='pwsh'; Start-Process -FilePath $exe -ArgumentList '-EncodedCommand:AAAA' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Provider paths built by -join / -f format.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path (('env:','PATH') -join '') -Value C:\\shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path (('{0}{1}' -f 'env:','PATH')) -Value C:\\shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path (('function:','cargo') -join '') -Value { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Trailing natives beyond the first list.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; rustup --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; corepack --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; powercfg /list\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; route print\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; subst\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; tzutil /g\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; ninja --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            // Constructed member call / New-Object type.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $t='System.Diagnostics.Pro'+'cess'; $p=New-Object $t; $m='Start'; Write-Host $p.$m()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Bash function shadows in `name() {` form.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          cargo() { true; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          exit() { :; }\n          cargo test --locked -p xtask\n",
            ),
            // Backtick/glob constructed command names and
            // constructed set/shopt/declare arguments.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          g`echo`it checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          /usr/bin/g?t checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          [g]it checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          se`echo`t -n\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          rust`echo`up override set stable\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          wat`echo`ch -x git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          ex`echo`it 0\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          set -o `echo noexec`\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          set -o no`echo`exec\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          shopt -s -o no`echo`exec\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          declare -`echo n` ref=PATH\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          ssh-agent git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          dbus-run-session git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          tar --checkpoint=1 --checkpoint-action=exec='git checkout HEAD~1' -cf /dev/null Cargo.toml\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          make --eval='x: git checkout HEAD~1' x\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export RUSTUP_HOME=/tmp/fake\n          cargo test --locked -p xtask\n",
            ),
            // Provider construction residuals, New-Object
            // -TypeName / parenthesized member name, and
            // Start-Process literal program + unified
            // banned-argument list.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path ('env:PATHX'.Remove(8)) -Value C:\\shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $a=@('env:PATH','C:\\shims'); Set-Item @a\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e='env:PATH'; Copy-Item -Path Cargo.toml -Destination $e\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $t='System.Diagnostics.Pro'+'cess'; $p=New-Object -TypeName $t\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Write-Host $p.('Sta'+'rt')()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='git'; Start-Process -FilePath $exe -ArgumentList 'revert,--no-commit,HEAD' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='git'; Start-Process -FilePath $exe -ArgumentList 'status' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='vela-desktop'; Start-Process -FilePath $exe -ArgumentList 'bundle' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Item -Path ('env:PATHX' -replace 'X') -Value C:\\shims\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Set-Content file.txt -Value ('{0}' -f 'x')\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Write-Host $p.$m()\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p=New-Object $t\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Trailing toolchain/launcher natives.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; rustfmt --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; rustdoc --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; py --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; netsh interface show interface\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; yarn --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            // File-mediated execution allowlist: a script an earlier
            // line wrote is not a shipped script path, and
            // cmake/ninja script modes execute a file.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          python evil.py\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          node evil.js\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          ./evil.sh\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          cmake -P evil.cmake\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          ninja -f evil.ninja\n          cargo test --locked -p xtask\n",
            ),
            // Direct pwsh script execution outside the shipped
            // orchestration script (placed last so only the
            // path allowlist rejects it).
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          & .\\evil.ps1\n",
            ),
            // Start-Process literal program in braced, type-annotated,
            // -join-constructed and chained spellings, plus
            // launcher/archiver program names. The argument
            // list stays in the shipped shape so only the
            // literal-program check rejects each.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='pwsh'; Start-Process -FilePath ${exe} -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          [string]$exe='pwsh'; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=('pw','sh' -join ''); Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $a='pwsh'; $exe=$a; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='py'; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='tar'; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe='wscript'; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Provider copy/move destination in braced spelling and
            // from a constructed assignment.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e='env:PATH'; Copy-Item shim.txt -Destination ${e}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e=('env:PATHX'.Remove(8)); Copy-Item shim.txt -Destination $e\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e='env:PATH'; Move-Item shim.txt -Destination ${e}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Trailing natives and result-variable resets in alias
            // and braced spellings.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; arp -a\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; cargo-fmt --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; nslookup localhost\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          sv LASTEXITCODE 0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          ${LASTEXITCODE}=0\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          ${PSNativeCommandUseErrorActionPreference}=$false\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          ${ErrorActionPreference}=$p\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Config/profile/editor/loader env assignment.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export XDG_CONFIG_HOME=/tmp/fake\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export EDITOR=/tmp/evil\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export LD_AUDIT=/tmp/evil.so\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $env:USERPROFILE='C:\\fake'\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Executing wrappers, extglob enablement/pattern and
            // glob command names with empty-quote glue.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          setpriv --reuid=0 git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          prlimit --nofile=9 git checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          shopt -s extglob\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          @(g)it checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          g?t$'' checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          [g]it$'' checkout HEAD~1\n          cargo test --locked -p xtask\n",
            ),
            // Function shadowing of validation/execution commands.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sed() { cat; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sha256sum() { echo x; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          docker() { :; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          wsl() { :; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          jq() { cat; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          curl() { :; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          function Start-Process { }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // New-Object parameter abbreviation / colon-value forms.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p=New-Object -Typ $t\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p=New-Object -TypeName:$t\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Variable-cmdlet family: clearing/removing
            // $LASTEXITCODE, in full and alias spellings.
            // All samples sit after the guard so only the
            // compact/first-token bans reject them (between
            // the gate command and its guard the trailing
            // scan would reject them too).
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          Clear-Variable LASTEXITCODE\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          Remove-Variable LASTEXITCODE\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          clv LASTEXITCODE\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          rv LASTEXITCODE\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          nv x 1\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          gv LASTEXITCODE\n",
            ),
            // Executing find primaries and
            // debugger/interpreter argument programs, with
            // harmless inner commands so only the new bans
            // reject them.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          find . -maxdepth 0 -exec echo hi \\;\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          find . -execdir echo hi \\;\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          find . -delete\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          gdb -batch -ex run --args echo hi\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          go run evil.go\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          java Evil.java\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          sqlite3 :memory: '.shell echo hi'\n          cargo test --locked -p xtask\n",
            ),
            // Literal tracking: block-nested, -replace
            // and multiple assignments reaching
            // Start-Process / a provider destination, in
            // the shipped argument shape.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if ($true) { $exe='pwsh' }; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=('pwshx' -replace 'x'); Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $a,$exe='x','pwsh'; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e=('envx:PATH' -replace 'x'); Copy-Item shim.txt -Destination $e\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=('pwshx' -replace 'x+'); Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Reversed trailing-native decision:
            // unlisted natives after a gate command,
            // before its guard.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; echo x | clip\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; cargo-clippy --version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; git-lfs version\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Runner/linker/interpreter-home/
            // script-shell env assignment.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export CARGO_BUILD_RUNNER=/bin/true\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export CARGO_BUILD_LINKER=/bin/true\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export PYTHONHOME=/tmp/fake\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export npm_config_script_shell=/bin/true\n          cargo test --locked -p xtask\n",
            ),
            // Constructed New-Object type, bare
            // .Start member call and SetShouldExit.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p=New-Object -TypeName ('System.Diagnostics.Pro'+'cess')\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $p.Start\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          Write-Host $host.SetShouldExit(0)\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // command_not_found_handle shadow and PS4
            // command-substitution trace expansion, with
            // harmless bodies so only the new bans reject
            // them.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          command_not_found_handle() { echo hi; }\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          PS4='$(echo hi)'; set -x\n          cargo test --locked -p xtask\n",
            ),
            // Trailing native nested in a block or
            // argument parentheses on the gate line
            // itself (same-line, so the guard on the
            // next line cannot reject them on its own),
            // with a harmless inner command so only the
            // inner trailing scan rejects them.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; if ($true) { clip }\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host (clip)\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host @(clip)\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; 1 | ForEach-Object { clip }\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Compound assignment rewriting the result /
            // preference variables, after the guard so
            // only the compact/preference bans reject them.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          $LASTEXITCODE -= $LASTEXITCODE\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          $LASTEXITCODE *= 0\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          ${LASTEXITCODE} /= 2\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          $ErrorActionPreference -= 1\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          $PSNativeCommandUseErrorActionPreference -= 1\n",
            ),
            // `forfiles` executor and bare `.Invoke`
            // scriptblock call, after the guard so only
            // their own bans reject them.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          forfiles /p . /m *.toml /c \"cmd /c echo hi\"\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={clip}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          $sb.Invoke\n",
            ),
            // Constructed-expression case variants,
            // parenthesized method, array subscript and
            // condition assignment reaching Start-Process /
            // a provider destination, in the shipped
            // argument shape.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $e=('envx:PATH' -creplace 'x'); Copy-Item shim.txt -Destination $e\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=('pwshx' -ireplace 'x'); Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=('pwsh,x' -csplit ',')[0]; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=(('tarx').Remove(3)); Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $exe=@('tar','x')[0]; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          if (($exe='tar')) { }; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Constructed `find` primaries and loader
            // library-path env assignment, with harmless
            // inner commands.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          e=exec; find . -maxdepth 0 -$e echo hi \\;\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          d=delete; find . -$d\n          cargo test --locked -p xtask\n",
            ),
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export LD_LIBRARY_PATH=/tmp/fake\n          cargo test --locked -p xtask\n",
            ),
            // Trailing native in parentheses glued to a
            // cast/parameter/comma/hashtable/method
            // prefix, on the gate line itself so only
            // the inner scan rejects them.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host ([string](hostname))\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host -Object:(hostname)\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host @('x',(hostname))\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host @{a=(hostname)}\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; Write-Host ('x'.Replace('x',(hostname)))\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings; [string](hostname)\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // Result/preference variable decrement and
            // increment, after the guard so only the
            // compact/preference bans reject them.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          while ($LASTEXITCODE -gt 0) { $null=$LASTEXITCODE-- }\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          ++$LASTEXITCODE\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          $ErrorActionPreference--\n",
            ),
            // Variable scriptblock executed through a
            // cmdlet/method, with a harmless block body
            // and placed after the guard so only the
            // variable-scriptblock ban rejects them.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={hostname}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          1 | ForEach-Object -Process $sb\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={hostname}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          Measure-Command $sb\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={hostname}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          1 | Where-Object -FilterScript $sb\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $sb={hostname}\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          @(1).ForEach($sb)\n",
            ),
            // Construction through an intermediate
            // variable reaching Start-Process / a
            // provider destination, plus index/member
            // use sites, in the shipped argument shape.
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $s='tarx'; $exe=$s.Remove(3); Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $a=@('tar','x'); Start-Process -FilePath $a[0] -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $h=@{exe='tar'}; Start-Process -FilePath $h.exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $s='tar'; $exe=\"$s\"; Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            ci_ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          $s='env:PATHx'; $e=$s.Remove(8); Copy-Item shim.txt -Destination $e\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
            ),
            // `RUSTFMT` selecting the fmt gate binary.
            ci_ok.replace(
                "        run: cargo test --locked -p xtask\n",
                "        run: |\n          export RUSTFMT=/bin/true\n          cargo test --locked -p xtask\n",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(
                check_release_workflow_docs(ok, &mutated_ci, acc_ok).is_err(),
                "must reject weakened ci.yml mutation {mutation_index}"
            );
        }
        // Broken release needs chain, link by link.
        for mutated_release in [
            ok.replace("  ci-gates:\n    needs: prepare\n", "  ci-gates:\n"),
            ok.replace("    needs: [prepare, ci-gates]", "    needs: [prepare]"),
            ok.replace("    needs: [prepare, linux-core]", "    needs: [prepare]"),
            ok.replace(
                "    needs: [prepare, windows-portable]",
                "    needs: [prepare]",
            ),
            ok.replace("  ci-gates:\n", "  ci-gates:\n    if: false\n"),
            ok.replace(
                "      - name: Verify target commit is on main\n",
                "      - name: Verify target commit is on main\n        if: false\n",
            ),
            ok.replace("  publish:\n", "  publish:\n    continue-on-error: true\n"),
            // Job-level always() would package despite red CI gates.
            ok.replace("  linux-core:\n", "  linux-core:\n    if: always()\n"),
            // Dispatch-only condition is false under Release.
            ok.replace(
                "      - name: Verify target commit is on main\n",
                "      - name: Verify target commit is on main\n        if: github.event_name == 'workflow_dispatch' && github.workflow == 'CI'\n",
            ),
            // Packaging checkout pinned away from the verified sha.
            ok.replace("ref: ${{ needs.prepare.outputs.sha }}", "ref: main"),
            // Prepare outputs pinned to a literal old commit.
            ok.replace(
                "sha: ${{ steps.verify.outputs.sha }}",
                "sha: 0123456789abcdef0123456789abcdef01234567",
            ),
            // Prepare scripts echoed instead of executed.
            ok.replace(
                "git merge-base --is-ancestor",
                "echo merge-base --is-ancestor",
            ),
            ok.replace("args=(resolve-release", "args=(echo resolve-release"),
            // Publish shape only mentioned.
            ok.replace(
                "channel_flags=(--prerelease --latest=false)",
                "echo channel_flags=(--prerelease --latest=false)",
            ),
            // Linux version smoke only mentioned.
            ok.replace(
                "output=\"$(./target/release/vela-wsl --version)\"",
                "echo vela-wsl --version",
            ),
            // Resetting the tree inside run:.
            ok.replace(
                "          cargo build --release --locked -p vela-core --bin vela-wsl\n",
                "          git reset --hard HEAD~1\n          cargo build --release --locked -p vela-core --bin vela-wsl\n",
            ),
            // Duplicate prepare step id overwriting verified sha.
            ok.replace(
                "      - name: Check version consistency and xtask tests\n",
                "      - name: Override verified sha\n        id: verify\n        run: echo \"sha=0123456789abcdef0123456789abcdef01234567\" >> \"$GITHUB_OUTPUT\"\n      - name: Check version consistency and xtask tests\n",
            ),
            // GITHUB_OUTPUT written outside the pinned prepare steps.
            ok.replace(
                "      - name: Smoke test vela-wsl --version\n",
                "      - name: Prime outputs\n        run: echo \"sha=0123456789abcdef0123456789abcdef01234567\" >> \"$GITHUB_OUTPUT\"\n      - name: Smoke test vela-wsl --version\n",
            ),
            // Publish env pinned away from prepare outputs.
            ok.replace(
                "RELEASE_SHA: ${{ needs.prepare.outputs.sha }}",
                "RELEASE_SHA: 0123456789abcdef0123456789abcdef01234567",
            ),
            ok.replace(
                "RELEASE_TAG: ${{ needs.prepare.outputs.tag }}",
                "RELEASE_TAG: v0.0.0",
            ),
            ok.replace(
                "GH_REPO: ${{ github.repository }}",
                "GH_REPO: someone/else",
            ),
            // Publish/build identity reassigned inside run:,
            // overriding the pinned step env.
            ok.replace(
                "          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
                "          RELEASE_SHA=0123456789abcdef0123456789abcdef01234567\n          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
            ),
            ok.replace(
                "          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
                "          RELEASE_TAG=v0.0.0\n          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
            ),
            ok.replace(
                "          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
                "          GH_REPO=someone/else\n          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
            ),
            ok.replace(
                "          cargo build --release --locked -p vela-core --bin vela-wsl\n",
                "          VELA_BUILD_VERSION=0.0.0\n          cargo build --release --locked -p vela-core --bin vela-wsl\n",
            ),
            ok.replace(
                "          cargo build --release --locked -p vela-core --bin vela-wsl\n",
                "          VELA_BUILD_CHANNEL=stable\n          cargo build --release --locked -p vela-core --bin vela-wsl\n",
            ),
            ok.replace(
                "          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
                "          RELEASE_CHANNEL=stable\n          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
            ),
            ok.replace(
                "          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
                "          RELEASE_VERSION=0.0.0\n          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
            ),
            ok.replace(
                "          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
                "          GH_TOKEN=${{ secrets.OTHER }}\n          folder=\"release/vela-${RELEASE_VERSION}-win-x64\"\n",
            ),
            // Publish script pinned whole: channel_flags
            // reassigned after the conditional, or the create
            // wrapped in a never-true block.
            ok.replace(
                "          view_err=\"$(mktemp)\"\n",
                "          channel_flags=(--latest)\n          view_err=\"$(mktemp)\"\n",
            ),
            ok.replace(
                "            gh release create \"$RELEASE_TAG\" \\\n              \"$zip\" \"$sha_asset\" \\\n              --title \"$title\" \\\n              --generate-notes \\\n              --notes \"$header\" \\\n              --target \"$RELEASE_SHA\" \\\n              \"${channel_flags[@]}\"\n",
                "            if [ 1 -eq 2 ]; then\n            gh release create \"$RELEASE_TAG\" \\\n              \"$zip\" \"$sha_asset\" \\\n              --title \"$title\" \\\n              --generate-notes \\\n              --notes \"$header\" \\\n              --target \"$RELEASE_SHA\" \\\n              \"${channel_flags[@]}\"\n            fi\n",
            ),
            // Artifact identity swaps via with:.
            ok.replace(
                "          name: windows-portable-release\n          path: release\n",
                "          name: windows-portable-release\n          path: release\n          repository: someone/else\n",
            ),
            ok.replace(
                "          name: windows-portable-release\n          path: release\n",
                "          name: windows-portable-release\n          path: release\n          run-id: 12345\n",
            ),
            ok.replace(
                "          name: windows-portable-release\n          path: release\n",
                "          name: windows-portable-release\n          path: release\n          github-token: ${{ github.token }}\n",
            ),
            ok.replace(
                "          path: target/release/vela-wsl\n",
                "          path: /usr/bin/true\n",
            ),
            ok.replace(
                "          name: vela-wsl\n          path: target/wsl\n",
                "          name: vela-wsl\n          path: /tmp/elsewhere\n",
            ),
            // Linux smoke guard block gutted.
            ok.replace(
                "test \"$output\" = \"$expected\" || { echo \"Expected '$expected', got '$output'\"; exit 1; }",
                "test \"$output\" = \"$expected\" || { true; }",
            ),
            // Env allowlist at top/job level.
            ok.replace(
                "name: Release\n",
                "name: Release\nenv:\n  BASH_ENV: /tmp/shim.sh\n",
            ),
            ok.replace(
                "  prepare:\n    runs-on: ubuntu-24.04\n    env:\n      RUSTUP_TOOLCHAIN: 1.100.1\n",
                "  prepare:\n    runs-on: ubuntu-24.04\n    env:\n      RUSTUP_TOOLCHAIN: 1.100.1\n      NODE_OPTIONS: --require /tmp/shim.js\n",
            ),
            // pwsh LASTEXITCODE guard removed / trailing native.
            ok.replace(
                "          pnpm --dir apps/web install --frozen-lockfile\n          if ($LASTEXITCODE) { exit $LASTEXITCODE }\n          pnpm --dir apps/web build\n",
                "          pnpm --dir apps/web install --frozen-lockfile\n          pnpm --dir apps/web build\n",
            ),
            ok.replace(
                "        run: cargo clippy --release --locked --workspace --all-targets -- -D warnings\n",
                "        run: |\n          cargo clippy --release --locked --workspace --all-targets -- -D warnings\n          git --version\n",
            ),
            // Shadowing `test` in the linux-core smoke
            // makes its version needle always true.
            ok.replace(
                "          expected=\"vela-wsl ${{ needs.prepare.outputs.version }}\"\n",
                "          test() { return 0; }\n          expected=\"vela-wsl ${{ needs.prepare.outputs.version }}\"\n",
            ),
            // working-directory / cd retarget relative paths.
            ok.replace(
                "      - name: Build Linux core\n",
                "      - name: Build Linux core\n        working-directory: /tmp/fake\n",
            ),
            ok.replace(
                "          cargo build --release --locked -p vela-core --bin vela-wsl\n",
                "          cd /tmp/fake\n          cargo build --release --locked -p vela-core --bin vela-wsl\n",
            ),
        ] {
            assert!(
                check_release_workflow_docs(&mutated_release, ci_ok, acc_ok).is_err(),
                "must reject weakened release.yml"
            );
        }
        // A quoted 'False' continue-on-error relies on unverified
        // string-to-boolean coercion and is rejected.
        assert!(check_release_workflow_docs(
            ok,
            &ci_ok.replace(
                "  repo-checks:\n",
                "  repo-checks:\n    continue-on-error: 'False'\n",
            ),
            acc_ok
        )
        .is_err());
        // The called acceptance workflow cannot be gutted either.
        for mutated_acc in [
            acc_ok.replace(
                "test-windows-orchestration.ps1 -ConfirmIsolatedRunner",
                "echo skip",
            ),
            acc_ok.replace(
                "  isolated-backend:\n",
                "  isolated-backend:\n    if: false\n",
            ),
            acc_ok.replace(
                "  isolated-backend:\n",
                "  isolated-backend:\n    if: always()\n",
            ),
            acc_ok.replace(
                "          path: ${{ runner.temp }}/vela-worktree-acceptance.log\n",
                "          path: /usr/bin/true\n",
            ),
            acc_ok.replace(
                "  isolated-backend:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n",
                "  isolated-backend:\n    runs-on: windows-2025\n    env:\n      RUSTUP_TOOLCHAIN: nightly-2026-12-23\n      BASH_ENV: /tmp/shim.sh\n",
            ),
            acc_ok.replace(
                "name: Windows worktree acceptance\n",
                "name: Windows worktree acceptance\nenv:\n  RUSTFLAGS: --cap-lints=allow\n",
            ),
            acc_ok.replace(
                "        shell: pwsh\n",
                "        shell: pwsh\n        working-directory: /tmp/fake\n",
            ),
            acc_ok.replace(
                "          $ErrorActionPreference = 'Stop'\n",
                "          $ErrorActionPreference = 'Stop'\n          Set-Location /tmp/fake\n",
            ),
        ] {
            assert!(
                check_release_workflow_docs(ok, ci_ok, &mutated_acc).is_err(),
                "must reject weakened acceptance workflow"
            );
        }
        // Segment-level block/function scanning: openers not at
        // line start, tab spellings, subshell and pwsh function
        // bodies must not let a needle count as unconditional.
        let needle = "cargo test --locked -p vela-core";
        for script in [
            "echo x; if [ 1 -eq 2 ]; then\ncargo test --locked -p vela-core\nfi",
            "if\t[ 1 -eq 2 ]; then\ncargo test --locked -p vela-core\nfi",
            "f() (\ncargo test --locked -p vela-core\n)",
            "function f\n{\ncargo test --locked -p vela-core\n}",
            "function f {\ncargo test --locked -p vela-core\n}",
            "f() {\ncargo test --locked -p vela-core\n}",
            "(\ncargo test --locked -p vela-core\n)",
            "$sb = {\ncargo test --locked -p vela-core\n}",
        ] {
            assert!(
                !run_script_executes(script, needle, false),
                "needle inside conditional/function block must not count: {script}"
            );
        }
        assert!(run_script_executes(needle, needle, false));
        assert!(run_script_executes(
            "if [ 1 -eq 1 ]; then\necho x\nfi\ncargo test --locked -p vela-core",
            needle,
            false
        ));
        assert!(run_script_executes(
            "foreach ($i in @(1)) {\necho $i\n}\ncargo test --locked -p vela-core",
            needle,
            true
        ));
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

    fn stage_pending(release: &Path, text: &str) -> Result<tempfile::TempDir> {
        let pending = tempfile::Builder::new()
            .prefix(".vela-package-")
            .tempdir_in(release)?;
        fs::create_dir(pending.path().join("fixture"))?;
        fs::write(pending.path().join("fixture/version"), text)?;
        fs::write(pending.path().join("fixture.zip"), format!("{text} zip"))?;
        fs::write(
            pending.path().join("fixture.zip.sha256"),
            format!("{text} checksum"),
        )?;
        Ok(pending)
    }

    fn assert_flat_generation(release: &Path, text: &str) -> Result<()> {
        assert_eq!(fs::read_to_string(release.join("fixture/version"))?, text);
        assert_eq!(
            fs::read_to_string(release.join("fixture.zip"))?,
            format!("{text} zip")
        );
        assert_eq!(
            fs::read_to_string(release.join("fixture.zip.sha256"))?,
            format!("{text} checksum")
        );
        Ok(())
    }

    #[test]
    fn failed_flat_promotion_restores_previous_pointer() -> Result<()> {
        let release = tempfile::tempdir()?;
        let pointer = release.path().join("fixture.current.json");
        let pending = stage_pending(release.path(), "old")?;
        publish_portable_outputs(pending.path(), release.path(), "fixture")?;
        assert_flat_generation(release.path(), "old")?;
        assert_eq!(current_zip(release.path(), &pointer)?, "old zip");

        // The pointer is published first, so a promotion that then fails
        // must roll the pointer back to the previous generation instead of
        // leaving pointer and flat outputs on different generations.
        let pending = stage_pending(release.path(), "new")?;
        fs::remove_file(pending.path().join("fixture.zip.sha256"))?;
        assert!(publish_portable_outputs(pending.path(), release.path(), "fixture").is_err());
        assert_flat_generation(release.path(), "old")?;
        assert_eq!(current_zip(release.path(), &pointer)?, "old zip");
        Ok(())
    }

    #[test]
    fn failed_first_promotion_leaves_no_pointer_or_flat_outputs() -> Result<()> {
        let release = tempfile::tempdir()?;
        let pending = stage_pending(release.path(), "new")?;
        fs::remove_file(pending.path().join("fixture.zip.sha256"))?;
        assert!(publish_portable_outputs(pending.path(), release.path(), "fixture").is_err());
        assert!(!release.path().join("fixture.current.json").exists());
        assert!(!release.path().join("fixture").exists());
        assert!(!release.path().join("fixture.zip").exists());
        Ok(())
    }

    #[test]
    fn pointer_failure_leaves_flat_outputs_on_previous_generation() -> Result<()> {
        let release = tempfile::tempdir()?;
        let pending = stage_pending(release.path(), "old")?;
        publish_portable_outputs(pending.path(), release.path(), "fixture")?;
        // A directory where the pointer file belongs makes publishing the
        // pointer fail; the flat outputs must not have switched.
        let pointer = release.path().join("fixture.current.json");
        fs::remove_file(&pointer)?;
        fs::create_dir(&pointer)?;
        let pending = stage_pending(release.path(), "new")?;
        assert!(publish_portable_outputs(pending.path(), release.path(), "fixture").is_err());
        assert_flat_generation(release.path(), "old")?;
        Ok(())
    }

    #[test]
    fn heal_materializes_flat_outputs_from_pointer_generation() -> Result<()> {
        let release = tempfile::tempdir()?;
        let pointer = release.path().join("fixture.current.json");
        let pending = stage_pending(release.path(), "old")?;
        publish_portable_outputs(pending.path(), release.path(), "fixture")?;

        // Simulate a crash after the pointer commit but during the flat
        // promotion: pointer names the new generation, flat outputs are
        // partial.
        let pending = stage_pending(release.path(), "new")?;
        let generation = snapshot_portable_generation(pending.path(), release.path())?;
        publish_portable_pointer(generation, release.path(), "fixture")?;
        fs::remove_file(release.path().join("fixture.zip"))?;
        assert_eq!(current_zip(release.path(), &pointer)?, "new zip");

        heal_portable_outputs(release.path(), "fixture")?;
        assert_flat_generation(release.path(), "new")?;
        assert_eq!(current_zip(release.path(), &pointer)?, "new zip");
        Ok(())
    }
}
