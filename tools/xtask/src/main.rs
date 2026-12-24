use anyhow::{bail, Context, Result};
use regex::{Captures, Regex, RegexBuilder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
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
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\p{M} _-]").unwrap());
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {0,3}#{1,6}[ \t]+(.+?)[ \t]*#*[ \t]*$").unwrap());
static CODE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:docs|crates|apps|tools|openspec|\.github)/[A-Za-z0-9_.\-/]+").unwrap()
});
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
        "check-openspec" => check_openspec()?,
        "check-workflow-pins" => check_workflow_pins()?,
        "check-ipc-contract" => check_ipc_contract()?,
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
    println!("  check-openspec");
    println!("  check-workflow-pins");
    println!("  check-ipc-contract");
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
///   and unknown keys are rejected;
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

fn check_ipc_contract() -> Result<()> {
    let root = workspace_root()?;
    let read = |relative: &str| -> Result<String> {
        let path = root.join(relative);
        fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    };
    let mut frontend = Vec::new();
    collect_frontend_sources(&root, &root.join("apps/web/src"), &mut frontend)?;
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
        // Test files may quote command names in fixtures and error
        // strings; only shipped sources issue real invokes.
        if (name.ends_with(".ts") || name.ends_with(".tsx")) && !name.contains(".test.") {
            let label = relative_slash(root, &path);
            let text =
                fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
            out.push((label, text));
        }
    }
    Ok(())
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
        for (name, keys) in parse_frontend_invokes(source, text)? {
            invoked.insert(name.clone());
            let Some(params) = handler.get(&name) else {
                errors.push(format!(
                    "{source}: invoke('{name}') has no matching desktop command"
                ));
                continue;
            };
            let sent: BTreeSet<&str> = keys.iter().map(String::as_str).collect();
            if sent.len() != keys.len() {
                errors.push(format!(
                    "{source}: invoke('{name}') sends a duplicate argument"
                ));
            }
            for key in &keys {
                if !params.iter().any(|(param, _)| param == key) {
                    errors.push(format!(
                        "{source}: invoke('{name}') sends unknown argument '{key}'"
                    ));
                }
            }
            for (param, optional) in params {
                if !optional && !sent.contains(param.as_str()) {
                    errors.push(format!(
                        "{source}: invoke('{name}') omits required argument '{param}'"
                    ));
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
                    parts.push(text[start..index].to_string());
                    start = index + 1;
                }
                _ => {}
            },
        }
        index += 1;
    }
    parts.push(text[start..].to_string());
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

fn parse_frontend_invokes(source: &str, text: &str) -> Result<Vec<(String, Vec<String>)>> {
    let bytes = text.as_bytes();
    let mut invokes = Vec::new();
    let mut index = 0usize;
    while let Some(found) = text[index..].find("invoke") {
        let at = index + found;
        index = at + "invoke".len();
        let before_ok = at == 0
            || !(bytes[at - 1].is_ascii_alphanumeric()
                || bytes[at - 1] == b'_'
                || bytes[at - 1] == b'.');
        if !before_ok {
            continue;
        }
        let mut cursor = index;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'<') {
            let Some((_, after)) = balanced_inner(text, cursor, b'<', b'>') else {
                bail!("{source}: cannot parse invoke type arguments");
            };
            cursor = after;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
        }
        if bytes.get(cursor) != Some(&b'(') {
            continue;
        }
        let Some((args, after)) = balanced_inner(text, cursor, b'(', b')') else {
            bail!("{source}: cannot parse invoke arguments");
        };
        index = after;
        let args = args.trim_start();
        let quote = args.as_bytes().first().copied();
        if quote != Some(b'\'') && quote != Some(b'"') {
            bail!(
                "{source}: invoke with a non-literal command name cannot be \
                 contract-checked; use a string literal"
            );
        }
        let quote = quote.unwrap() as char;
        let Some(name_end) = args[1..].find(quote) else {
            bail!("{source}: unterminated invoke command name");
        };
        let name = &args[1..1 + name_end];
        let rest = args[1 + name_end + 1..].trim_start();
        let keys = if rest.is_empty() {
            Vec::new()
        } else if let Some(object) = rest.strip_prefix(',') {
            let object = object.trim_start();
            if object.is_empty() {
                Vec::new()
            } else if object.starts_with('{') {
                let Some((inner, _)) = balanced_inner(object, 0, b'{', b'}') else {
                    bail!("{source}: cannot parse invoke('{name}') arguments");
                };
                parse_object_keys(source, name, inner)?
            } else {
                bail!(
                    "{source}: invoke('{name}') passes a non-literal argument \
                     object that cannot be contract-checked"
                );
            }
        } else {
            bail!("{source}: cannot parse invoke('{name}') call");
        };
        invokes.push((name.to_string(), keys));
    }
    Ok(invokes)
}

fn parse_object_keys(source: &str, command: &str, inner: &str) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    for segment in split_top_level(inner) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        if let Some(spread) = segment.strip_prefix("...") {
            keys.extend(parse_spread_keys(source, command, spread)?);
            continue;
        }
        let first = segment.as_bytes()[0];
        if first == b'\'' || first == b'"' {
            let quote = first as char;
            let Some(end) = segment[1..].find(quote) else {
                bail!("{source}: unterminated key in invoke('{command}')");
            };
            keys.push(segment[1..1 + end].to_string());
            continue;
        }
        let ident_len = segment
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
            .unwrap_or(segment.len());
        let rest = segment[ident_len..].trim_start();
        if ident_len == 0 || !(rest.is_empty() || rest.starts_with(':')) {
            bail!("{source}: cannot parse argument '{segment}' in invoke('{command}')");
        }
        keys.push(segment[..ident_len].to_string());
    }
    Ok(keys)
}

/// Keys a spread can contribute. Conditional spreads such as
/// `...(baseRef === undefined ? {} : { baseRef })` carry their keys
/// in the branch object literals, and every branch must be checked:
/// reading only the first literal lets a misspelled key in a later
/// branch pass. A branch that is not an object literal (or a nested
/// conditional of literals) cannot be checked and is rejected, as
/// is `cond || { ... }`, where the truthy side would be spread.
fn parse_spread_keys(source: &str, command: &str, expr: &str) -> Result<Vec<String>> {
    let mut expr = expr.trim();
    while expr.starts_with('(') {
        let Some((inner, after)) = balanced_inner(expr, 0, b'(', b')') else {
            bail!("{source}: cannot parse invoke('{command}') spread");
        };
        if after != expr.len() {
            break;
        }
        expr = inner.trim();
    }
    if let Some((then_branch, else_branch)) = split_top_level_ternary(expr) {
        let mut keys = parse_spread_keys(source, command, then_branch)?;
        for key in parse_spread_keys(source, command, else_branch)? {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        return Ok(keys);
    }
    for operator in ["||", "??"] {
        if let Some(at) = find_top_level_operator(expr, operator) {
            let mut keys = parse_spread_keys(source, command, &expr[..at])?;
            for key in parse_spread_keys(source, command, &expr[at + 2..])? {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            return Ok(keys);
        }
    }
    if let Some(at) = find_top_level_operator(expr, "&&") {
        // `cond && { ... }` spreads the literal or a falsy value,
        // which contributes no keys.
        return parse_spread_keys(source, command, &expr[at + 2..]);
    }
    if expr.starts_with('{') {
        let Some((inner, after)) = balanced_inner(expr, 0, b'{', b'}') else {
            bail!("{source}: cannot parse invoke('{command}') spread");
        };
        if after == expr.len() {
            return parse_object_keys(source, command, inner);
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

/// OpenSpec is declared the single source of truth for requirements
/// (AGENTS.md), but no workflow validated it, so TBD purposes, changes
/// missing artifacts, and proposals without an uncovered/unverified
/// section accumulated unchecked (issue #134). This is the equivalent
/// of `openspec validate --strict` for the rules this repository
/// actually declares (AGENTS.md + openspec/config.yaml), without
/// adding a Node CLI dependency to CI:
///
/// - every `openspec/specs/<capability>/spec.md` has a real Purpose
///   (not empty, not the archive placeholder TBD);
/// - every Requirement in a spec or change delta has at least one
///   `#### Scenario:` containing WHEN and THEN;
/// - every change (including archived ones) has the four artifacts
///   proposal/design/tasks/specs, its proposal carries the
///   uncovered/unverified section, and its design records the reuse
///   search.
///
/// Violations that already existed when the gate landed are ledgered
/// in `openspec/known-violations.txt`. The ledger is a ratchet: a
/// violation outside it fails CI, and a ledger entry whose violation
/// has been fixed also fails CI until the entry is removed, so the
/// ledger can only shrink.
fn check_openspec() -> Result<()> {
    let known = check_openspec_root(&workspace_root()?)?;
    println!("openspec check passed ({known} known violations ledgered)");
    Ok(())
}

fn check_openspec_root(root: &Path) -> Result<usize> {
    let violations = openspec_violations(root)?;
    let baseline_path = root.join("openspec/known-violations.txt");
    let baseline_text = match fs::read_to_string(&baseline_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(error).with_context(|| format!("read {}", baseline_path.display()));
        }
    };
    let mut baseline: BTreeSet<String> = BTreeSet::new();
    for line in baseline_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !baseline.insert(line.to_owned()) {
            bail!("openspec/known-violations.txt has a duplicate entry: {line}");
        }
    }
    let new: Vec<&String> = violations.difference(&baseline).collect();
    let stale: Vec<&String> = baseline.difference(&violations).collect();
    if !new.is_empty() || !stale.is_empty() {
        let mut message = String::from("openspec check failed:");
        for violation in &new {
            message.push_str(&format!(
                "\n  new violation: {violation} \
                 (fix it; do not add it to openspec/known-violations.txt)"
            ));
        }
        for entry in &stale {
            message.push_str(&format!(
                "\n  stale ledger entry: {entry} \
                 (violation fixed; remove this line from \
                 openspec/known-violations.txt)"
            ));
        }
        bail!("{message}");
    }
    Ok(baseline.len())
}

fn sorted_subdirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    if !dir.is_dir() {
        return Ok(dirs);
    }
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn relative_slash(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Requirement/Scenario structure shared by capability specs and
/// change deltas. `label` is the repository-relative spec path used
/// in violation ids.
fn openspec_requirement_violations(label: &str, text: &str, violations: &mut BTreeSet<String>) {
    let mut requirements = 0;
    let mut current: Option<(String, bool)> = None;
    let mut scenario: Option<(String, bool, bool)> = None;
    let finish_scenario = |scenario: &mut Option<(String, bool, bool)>,
                           violations: &mut BTreeSet<String>| {
        if let Some((name, when, then)) = scenario.take() {
            if !when || !then {
                violations.insert(format!("spec-scenario-missing-when-then: {label}#{name}"));
            }
        }
    };
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("### Requirement:") {
            finish_scenario(&mut scenario, violations);
            if let Some((name, has_scenario)) = current.take() {
                if !has_scenario {
                    violations.insert(format!("spec-requirement-no-scenario: {label}#{name}"));
                }
            }
            requirements += 1;
            current = Some((name.trim().to_owned(), false));
        } else if let Some(name) = line.strip_prefix("#### Scenario:") {
            finish_scenario(&mut scenario, violations);
            if let Some((_, has_scenario)) = current.as_mut() {
                *has_scenario = true;
            }
            scenario = Some((name.trim().to_owned(), false, false));
        } else if line.starts_with("## ") {
            finish_scenario(&mut scenario, violations);
            if let Some((name, has_scenario)) = current.take() {
                if !has_scenario {
                    violations.insert(format!("spec-requirement-no-scenario: {label}#{name}"));
                }
            }
        } else if let Some((_, when, then)) = scenario.as_mut() {
            if line.contains("WHEN") {
                *when = true;
            }
            if line.contains("THEN") {
                *then = true;
            }
        }
    }
    finish_scenario(&mut scenario, violations);
    if let Some((name, has_scenario)) = current.take() {
        if !has_scenario {
            violations.insert(format!("spec-requirement-no-scenario: {label}#{name}"));
        }
    }
    if requirements == 0 {
        violations.insert(format!("spec-no-requirements: {label}"));
    }
}

fn openspec_violations(root: &Path) -> Result<BTreeSet<String>> {
    let mut violations = BTreeSet::new();
    let openspec = root.join("openspec");

    for capability in sorted_subdirs(&openspec.join("specs"))? {
        let spec = capability.join("spec.md");
        let label = relative_slash(root, &spec);
        if !spec.is_file() {
            violations.insert(format!("spec-missing-file: {label}"));
            continue;
        }
        let text = fs::read_to_string(&spec).with_context(|| format!("read {}", spec.display()))?;
        let mut purpose = String::new();
        let mut in_purpose = false;
        for line in text.lines() {
            if line.trim() == "## Purpose" {
                in_purpose = true;
            } else if in_purpose && line.starts_with("## ") {
                break;
            } else if in_purpose {
                purpose.push_str(line.trim());
                purpose.push(' ');
            }
        }
        let purpose = purpose.trim();
        if purpose.is_empty() || purpose.starts_with("TBD") {
            violations.insert(format!("spec-purpose-tbd: {label}"));
        }
        openspec_requirement_violations(&label, &text, &mut violations);
    }

    let mut changes = Vec::new();
    for entry in sorted_subdirs(&openspec.join("changes"))? {
        if entry
            .file_name()
            .is_some_and(|name| name.to_str() == Some("archive"))
        {
            changes.extend(sorted_subdirs(&entry)?);
        } else {
            changes.push(entry);
        }
    }
    changes.sort();
    for change in changes {
        let label = relative_slash(root, &change);
        for artifact in ["proposal", "design", "tasks"] {
            if !change.join(format!("{artifact}.md")).is_file() {
                violations.insert(format!("change-missing-{artifact}: {label}"));
            }
        }
        let proposal = change.join("proposal.md");
        if proposal.is_file() {
            let text = fs::read_to_string(&proposal)
                .with_context(|| format!("read {}", proposal.display()))?;
            if !text.contains("未覆盖") || !text.contains("未核验") {
                violations.insert(format!(
                    "proposal-missing-uncovered-section: {label}/proposal.md"
                ));
            }
        }
        let design = change.join("design.md");
        if design.is_file() {
            let text = fs::read_to_string(&design)
                .with_context(|| format!("read {}", design.display()))?;
            if !text.contains("复用检索") {
                violations.insert(format!("design-missing-reuse-search: {label}/design.md"));
            }
        }
        let mut deltas = Vec::new();
        for capability in sorted_subdirs(&change.join("specs"))? {
            let delta = capability.join("spec.md");
            if delta.is_file() {
                deltas.push(delta);
            }
        }
        if deltas.is_empty() {
            violations.insert(format!("change-missing-specs: {label}"));
        }
        for delta in deltas {
            let delta_label = relative_slash(root, &delta);
            let text =
                fs::read_to_string(&delta).with_context(|| format!("read {}", delta.display()))?;
            openspec_requirement_violations(&delta_label, &text, &mut violations);
        }
    }
    Ok(violations)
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

/// GitHub keeps literal underscores in heading anchors (`foo_bar` stays
/// `foo_bar`); only paired underscore emphasis delimiters disappear from
/// the rendered text. Strip those pairs, following CommonMark flanking
/// rules so intraword underscores (`prompt_send`) are never delimiters.
fn strip_underscore_emphasis(text: &str) -> String {
    struct Run {
        start: usize,
        len: usize,
        can_open: bool,
        can_close: bool,
        removed: usize,
    }
    let chars: Vec<char> = text.chars().collect();
    let punct =
        |ch: Option<char>| ch.is_some_and(|ch| !ch.is_alphanumeric() && !ch.is_whitespace());
    let mut runs: Vec<Run> = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '_' {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len() && chars[index] == '_' {
            index += 1;
        }
        let prev = start.checked_sub(1).map(|at| chars[at]);
        let next = chars.get(index).copied();
        let left_flanking = next.is_some_and(|ch| !ch.is_whitespace())
            && (!punct(next)
                || prev.is_none()
                || prev.is_some_and(|ch| ch.is_whitespace())
                || punct(prev));
        let right_flanking = prev.is_some_and(|ch| !ch.is_whitespace())
            && (!punct(prev)
                || next.is_none()
                || next.is_some_and(|ch| ch.is_whitespace())
                || punct(next));
        runs.push(Run {
            start,
            len: index - start,
            can_open: left_flanking && (!right_flanking || punct(prev)),
            can_close: right_flanking && (!left_flanking || punct(next)),
            removed: 0,
        });
    }
    let mut openers: Vec<usize> = Vec::new();
    for at in 0..runs.len() {
        if runs[at].can_close {
            while runs[at].removed < runs[at].len {
                let Some(&opener) = openers.last() else {
                    break;
                };
                let take =
                    (runs[opener].len - runs[opener].removed).min(runs[at].len - runs[at].removed);
                runs[opener].removed += take;
                runs[at].removed += take;
                if runs[opener].removed == runs[opener].len {
                    openers.pop();
                }
            }
        }
        if runs[at].can_open && runs[at].removed < runs[at].len {
            openers.push(at);
        }
    }
    let mut out = String::new();
    let mut pos = 0;
    for run in &runs {
        out.extend(&chars[pos..run.start]);
        out.push_str(&"_".repeat(run.len - run.removed));
        pos = run.start + run.len;
    }
    out.extend(&chars[pos..]);
    out
}

fn slugify(text: &str) -> String {
    let text = HTML_TAG.replace_all(text, "");
    let text = MARKDOWN_LABEL.replace_all(&text, "$1");
    let text = text.replace(['*', '~'], "");
    let text = strip_underscore_emphasis(&text);
    let text = INLINE_CODE_TEXT.replace_all(&text, "$1");
    let lower = text.trim().to_lowercase();
    let filtered = INVALID_SLUG.replace_all(&lower, "");
    filtered.replace(' ', "-")
}

/// github-slugger duplicate handling: `foo`, `foo-1`, `foo-2`, skipping
/// suffixes already taken by a literal heading (a literal `foo-1` before
/// two `foo` headings makes the second `foo` become `foo-2`).
fn unique_slug(base: &str, occurrences: &mut HashMap<String, usize>) -> String {
    let mut result = base.to_owned();
    while occurrences.contains_key(&result) {
        let count = occurrences.get_mut(base).expect("base slug recorded");
        *count += 1;
        result = format!("{base}-{count}");
    }
    occurrences.insert(result.clone(), 0);
    result
}

fn is_paragraph_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || line.len() - line.trim_start().len() >= 4 {
        return false;
    }
    if trimmed.starts_with(['#', '>', '|', '<']) || trimmed.contains('|') {
        return false;
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        return false;
    }
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && (trimmed[digits..].starts_with(". ") || trimmed[digits..].starts_with(") ")) {
        return false;
    }
    // Thematic breaks and link definitions are not heading text.
    if trimmed
        .chars()
        .all(|ch| matches!(ch, '*' | '_' | '-' | ' '))
    {
        return false;
    }
    !LINK_DEFINITION.is_match(line)
}

fn anchors_from_text(text: &str) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut occurrences: HashMap<String, usize> = HashMap::new();
    let mut fence: Option<char> = None;
    let mut paragraph: Vec<&str> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    // YAML front matter is metadata, not a Setext heading.
    let mut start = 0;
    if lines.first().is_some_and(|line| line.trim() == "---") {
        if let Some(end) = lines[1..]
            .iter()
            .position(|line| matches!(line.trim(), "---" | "..."))
        {
            start = end + 2;
        }
    }
    for line in &lines[start..] {
        let trimmed_start = line.trim_start();
        let marker = trimmed_start
            .chars()
            .next()
            .filter(|ch| *ch == '`' || *ch == '~');
        if let Some(ch) = marker {
            if trimmed_start.chars().take_while(|item| *item == ch).count() >= 3 {
                if fence.is_none() {
                    fence = Some(ch);
                } else if fence == Some(ch) {
                    fence = None;
                }
                paragraph.clear();
                continue;
            }
        }
        if fence.is_some() {
            continue;
        }
        let trimmed = line.trim();
        let indent = line.len() - trimmed_start.len();
        let setext = indent <= 3
            && !trimmed.is_empty()
            && (trimmed.chars().all(|ch| ch == '=') || trimmed.chars().all(|ch| ch == '-'));
        if setext && !paragraph.is_empty() {
            let base = slugify(&paragraph.join(" "));
            found.insert(unique_slug(&base, &mut occurrences));
            paragraph.clear();
            continue;
        }
        if let Some(captures) = HEADING.captures(line) {
            let base = slugify(&captures[1]);
            found.insert(unique_slug(&base, &mut occurrences));
            paragraph.clear();
        } else if is_paragraph_line(line) {
            paragraph.push(trimmed);
        } else {
            paragraph.clear();
        }
        for captures in HTML_ANCHOR.captures_iter(line) {
            found.insert(captures[1].to_owned());
        }
    }
    found
}

fn anchors(file: &Path) -> Result<HashSet<String>> {
    Ok(anchors_from_text(&fs::read_to_string(file)?))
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
    let root = workspace_root()?;
    let path = root.join(".github/workflows/release.yml");
    let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let ci_path = root.join(".github/workflows/ci.yml");
    let ci_text =
        fs::read_to_string(&ci_path).with_context(|| format!("read {}", ci_path.display()))?;
    check_release_workflow_text(&text, &ci_text)
}

fn check_release_workflow_text(text: &str, ci_text: &str) -> Result<()> {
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

    // The tool layer must be exercised, not just compiled: xtask unit
    // tests and the Codex ACP bundle verifier tests guard release
    // checks and a security identity check, so preflight runs both
    // before any packaging starts.
    if !lines
        .iter()
        .any(|line| line.contains("cargo test") && line.contains("-p xtask"))
    {
        bail!("release.yml preflight must run the xtask unit tests (cargo test -p xtask)");
    }
    if !lines
        .iter()
        .any(|line| line.contains("test-verify-codex-acp-bundle.py"))
    {
        bail!(
            "release.yml preflight must run tools/test-verify-codex-acp-bundle.py \
             so the bundle identity verifier cannot regress silently"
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

    // Two runs of the same tag must not race to create/upload the same
    // release; serialize per ref without cancelling the run in flight.
    if !top.iter().any(|line| line.trim() == "concurrency:")
        || !top
            .iter()
            .any(|line| line.contains("group: release-${{ github.ref }}"))
        || !top
            .iter()
            .any(|line| line.trim() == "cancel-in-progress: false")
    {
        bail!(
            "release.yml must serialize runs per ref with a top-level \
             concurrency group release-${{{{ github.ref }}}} and \
             cancel-in-progress: false"
        );
    }

    // workflow_dispatch carries no version input, so the ref is the
    // version label: dispatching from a branch can never match and
    // must fail in preflight before checkout/toolchain, not after a
    // full build. The notes file the publish step reads must likewise
    // be checked in preflight, after checkout but before building.
    // Preflight holds no token, so it cannot check for an existing
    // release; the idempotent publish step below is that fallback.
    let Some((_, preflight)) = jobs.iter().find(|(name, _)| *name == "preflight") else {
        bail!("release.yml has no preflight job");
    };
    if !preflight
        .iter()
        .any(|line| line.contains("GITHUB_REF_TYPE") && line.contains("\"tag\""))
        || !preflight
            .iter()
            .any(|line| line.contains("GITHUB_REF_NAME"))
        || !preflight
            .iter()
            .any(|line| line.trim_start().starts_with("v*)") || line.contains("in v*)"))
    {
        bail!(
            "release.yml preflight must require a v* tag ref \
             (GITHUB_REF_TYPE/GITHUB_REF_NAME) so workflow_dispatch \
             from a branch fails immediately"
        );
    }
    if !preflight
        .iter()
        .any(|line| line.contains("test -s") && line.contains("docs/release/"))
    {
        bail!(
            "release.yml preflight must verify the release notes exist \
             and are non-empty (test -s docs/release/<tag>.md) before building"
        );
    }

    // The release gates must not be weaker than the merge gates: the
    // tagged commit has to be on main (branch protection does not
    // constrain tags), and packaging only starts after the full CI
    // workflow is green on that exact commit. Reusing ci.yml keeps
    // docs-links/ade-headless/frontend tests in the release path
    // without duplicating their definitions.
    if !preflight.iter().any(|line| line.trim() == "fetch-depth: 0")
        || !preflight
            .iter()
            .any(|line| line.contains("merge-base --is-ancestor") && line.contains("origin/main"))
    {
        bail!(
            "release.yml preflight must check out full history              (fetch-depth: 0) and verify the tag commit is on main              (git merge-base --is-ancestor ... origin/main)"
        );
    }
    let Some((_, ci_gates)) = jobs.iter().find(|(name, _)| *name == "ci-gates") else {
        bail!("release.yml has no ci-gates job reusing the CI workflow");
    };
    if !ci_gates
        .iter()
        .any(|line| line.trim() == "uses: ./.github/workflows/ci.yml")
        || !ci_gates
            .iter()
            .any(|line| line.trim_start().starts_with("needs:") && line.contains("preflight"))
        || !ci_gates.iter().any(|line| line.trim() == "contents: read")
    {
        bail!(
            "release.yml ci-gates job must need preflight, reuse              ./.github/workflows/ci.yml and hold only contents: read"
        );
    }
    let Some((_, linux_core)) = jobs.iter().find(|(name, _)| *name == "linux-core") else {
        bail!("release.yml has no linux-core job");
    };
    if !linux_core
        .iter()
        .any(|line| line.trim_start().starts_with("needs:") && line.contains("ci-gates"))
    {
        bail!(
            "release.yml linux-core must need ci-gates so packaging              starts only after the full CI gates pass on the tag"
        );
    }
    // The reused CI workflow must stay callable, and its concurrency
    // group must not key on github.workflow: when called from Release
    // that is the caller's name, so the group would collide with the
    // release caller group and cancel the run itself.
    if !ci_text.lines().any(|line| line.trim() == "workflow_call:") {
        bail!("ci.yml must declare workflow_call so Release can reuse it as ci-gates");
    }
    if ci_text
        .lines()
        .any(|line| line.contains("group:") && line.contains("github.workflow"))
    {
        bail!(
            "ci.yml concurrency group must not use github.workflow;              called from Release it would collide with the caller group"
        );
    }
    // OpenSpec is the declared source of truth for requirements; the
    // reused CI workflow must keep validating it so neither a merge
    // nor a release tag can ship specs that drifted from the rules
    // (issue #134).
    if !ci_text.lines().any(|line| line.contains("check-openspec")) {
        bail!(
            "ci.yml must run xtask check-openspec so OpenSpec structure              cannot drift unchecked"
        );
    }
    // CI jobs run dependency and build code too, so the same credential
    // boundary applies there: no checkout may persist the token into
    // `.git/config`, and npm installs must not run package lifecycle
    // scripts (issue #151). The browser MCP smoke installs from the
    // pinned tools/browser-mcp lockfile via `npm ci`, so transitive
    // dependencies cannot float either.
    let ci_lines: Vec<&str> = ci_text.lines().collect();
    for (index, line) in ci_lines.iter().enumerate() {
        if line.contains("actions/checkout@") {
            let persisted_off = ci_lines[index + 1..]
                .iter()
                .take(3)
                .any(|next| next.trim() == "persist-credentials: false");
            if !persisted_off {
                bail!(
                    "ci.yml checkout at line {} must set persist-credentials: false",
                    index + 1
                );
            }
        }
        if (line.contains("npm install") || line.contains("npm ci"))
            && !line.contains("--ignore-scripts")
        {
            bail!(
                "ci.yml line {} must pass --ignore-scripts to npm install/ci \
                 so package lifecycle scripts cannot run in CI",
                index + 1
            );
        }
    }
    if !ci_text
        .lines()
        .any(|line| line.contains("check-workflow-pins"))
    {
        bail!(
            "ci.yml must run xtask check-workflow-pins so actions and              toolchains cannot drift back to floating refs"
        );
    }
    // IPC command names are strings on the frontend; without this
    // gate a rename on one side passes every other check and only
    // fails at runtime (issue #148).
    if !ci_text
        .lines()
        .any(|line| line.contains("check-ipc-contract"))
    {
        bail!(
            "ci.yml must run xtask check-ipc-contract so IPC command \
             names and arguments cannot drift unchecked"
        );
    }

    // Publishing must be rerunnable: if the release already exists
    // (e.g. an earlier upload died midway), only the missing assets
    // are uploaded. --clobber would delete already-published assets
    // before re-uploading, so it is banned here.
    let Some((_, publish)) = jobs.iter().find(|(name, _)| *name == "publish") else {
        bail!("release.yml has no publish job");
    };
    if publish
        .iter()
        .any(|line| line.contains("gh release upload") && line.contains("--clobber"))
    {
        bail!(
            "release.yml publish must not use --clobber; existing \
             release assets must never be overwritten"
        );
    }
    if !publish.iter().any(|line| line.contains("gh release view"))
        || !publish
            .iter()
            .any(|line| line.contains("gh release upload"))
        || !publish
            .iter()
            .any(|line| line.contains("gh release create"))
    {
        bail!(
            "release.yml publish must be idempotent: gh release view \
             the existing release, gh release upload only missing \
             assets, and gh release create only when none exists"
        );
    }
    // An upload that died midway can leave a same-name asset whose
    // state is not "uploaded"; counting it as present would report a
    // successful publish over an incomplete asset.
    if !publish
        .iter()
        .any(|line| line.contains("state") && line.contains("\"uploaded\""))
    {
        bail!(
            "release.yml publish must only count existing assets whose \
             state is \"uploaded\" as published, so an incomplete \
             leftover asset is re-uploaded instead of skipped"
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

/// Returns the pnpm versions the workflow pins, for cross-checking
/// against `packageManager`.
fn check_workflow_pins_text(name: &str, text: &str) -> Result<Vec<String>> {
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

/// `docs/adr/` is created lazily on the first ADR, so references into it
/// are allowed before the directory exists.
const CODE_PATH_ALLOWLIST_PREFIXES: &[&str] = &["docs/adr/"];
/// Paths quoted from other projects' source trees in
/// `docs/agent-harness-evaluation.md`; they are not Vela paths.
const CODE_PATH_ALLOWLIST: &[&str] = &["tools/approval.ts", "tools/approvals.rs"];

/// Repository-relative paths worth existence-checking inside code spans
/// and fenced blocks. Deliberately conservative to avoid false positives:
/// a known top-level directory, a file extension, and no placeholder,
/// glob, or build-output segments. Bare directory names (`apps/web`),
/// MCP method names (`tools/list`), and version labels
/// (`docs/roadmap/v0.1.1014`) are not checked.
fn code_path_candidates(text: &str) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    for found in CODE_PATH.find_iter(text) {
        // Embedded in a longer path or URL (`example.com/docs/x.md`,
        // `./docs/x.md`, `my-docs/x.md`) is not a repository reference.
        let prev = text[..found.start()].chars().next_back();
        if prev.is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '/' | '.' | '-' | '\\'))
        {
            continue;
        }
        // Truncated by a placeholder or glob (`docs/<name>.md`,
        // `docs/*.md`) is an example shape, not a concrete path.
        let next = text[found.end()..].chars().next();
        if next.is_some_and(|ch| matches!(ch, '<' | '*' | '?' | '\\')) {
            continue;
        }
        let path = found.as_str().trim_end_matches(['.', '/']);
        let segments: Vec<&str> = path.split('/').collect();
        if segments
            .iter()
            .any(|segment| matches!(*segment, "" | "." | ".."))
        {
            continue;
        }
        if segments
            .iter()
            .any(|segment| matches!(*segment, "dist" | "build" | "target" | "node_modules"))
        {
            continue;
        }
        if path.to_lowercase().contains("xxxx") {
            continue;
        }
        let Some((stem, extension)) = segments.last().and_then(|last| last.rsplit_once('.')) else {
            continue;
        };
        if stem.is_empty()
            || extension.is_empty()
            || extension.len() > 8
            || !extension.chars().next().is_some_and(char::is_alphabetic)
            || !extension.chars().all(char::is_alphanumeric)
        {
            continue;
        }
        if CODE_PATH_ALLOWLIST.contains(&path)
            || CODE_PATH_ALLOWLIST_PREFIXES
                .iter()
                .any(|prefix| path.starts_with(prefix))
        {
            continue;
        }
        if !candidates.iter().any(|known| known == path) {
            candidates.push(path.to_owned());
        }
    }
    candidates
}

fn inline_code_spans(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'`' {
            index += 1;
            continue;
        }
        let open_start = index;
        while index < bytes.len() && bytes[index] == b'`' {
            index += 1;
        }
        let ticks = index - open_start;
        let content_start = index;
        let mut scan = index;
        let mut closing = None;
        while scan < bytes.len() {
            if bytes[scan] == b'`' {
                let run_start = scan;
                while scan < bytes.len() && bytes[scan] == b'`' {
                    scan += 1;
                }
                if scan - run_start == ticks {
                    closing = Some((run_start, scan));
                    break;
                }
            } else {
                scan += 1;
            }
        }
        let Some((content_end, after)) = closing else {
            break;
        };
        spans.push(&line[content_start..content_end]);
        index = after;
    }
    spans
}

fn check_code_paths(
    root: &Path,
    file: &str,
    line_number: usize,
    text: &str,
    count: &mut usize,
    errors: &mut Vec<String>,
) {
    for path in code_path_candidates(text) {
        *count += 1;
        // Authors write both repository-root paths and paths relative to
        // the document; either resolution existing is enough.
        let from_root = root.join(&path).exists();
        let from_file = root
            .join(file)
            .parent()
            .is_some_and(|dir| dir.join(&path).exists());
        if !from_root && !from_file {
            errors.push(format!("{file}:{line_number}: missing code path -> {path}"));
        }
    }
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
    let mut code_path_count = 0usize;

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
                // Fenced blocks are not links, but repository paths quoted
                // in them rot the same way; check those (issue #130).
                check_code_paths(
                    &root,
                    file,
                    index + 1,
                    raw_line,
                    &mut code_path_count,
                    &mut errors,
                );
                continue;
            }
            for span in inline_code_spans(raw_line) {
                check_code_paths(
                    &root,
                    file,
                    index + 1,
                    span,
                    &mut code_path_count,
                    &mut errors,
                );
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
            "{} broken reference(s) in {} Markdown files",
            errors.len(),
            files.len()
        );
    }
    println!(
        "OK: {} relative links and {} code paths checked in {} Markdown files",
        link_count,
        code_path_count,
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

// The isolated smoke must never accept the host's real WSL or login
// state as its own result: those lines have to report SKIPPED, so a
// regression that probes the host again fails here instead of passing
// or failing with whatever the machine happens to have installed.
fn validate_smoke_doctor_output(stdout: &str) -> Result<()> {
    let checks = [
        r"^Windows 11: OK \(\d+\)$",
        r"^Credential Manager: OK \(read/write/delete\)$",
        r"^Job Object: OK \(kill-on-close\)$",
        r"^WSL2: SKIPPED \(isolated smoke\)$",
        r"^ACP profiles: FAILED \(unconfigured \[\]\)$",
        r"^MCP profiles: FAILED \(unconfigured \[\]\)$",
        r"^MCP runtimes: (OK \(uvx=true npx=true\)|FAILED \(PATH uvx=(false npx=(true|false)|true npx=false)\))$",
        r"^Claude login: SKIPPED \(isolated smoke\)$",
        r"^Codex login: SKIPPED \(isolated smoke\)$",
    ];
    let lines: Vec<&str> = stdout.lines().collect();
    if lines.len() != checks.len() {
        bail!("unexpected doctor output:\n{stdout}");
    }
    for (index, (line, pattern)) in lines.iter().zip(checks).enumerate() {
        let regex = Regex::new(pattern)?;
        if !regex.is_match(line) {
            bail!("unexpected doctor line {}: {line}", index + 1);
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
    // --isolated skips the host's real WSL distributions and Claude/Codex
    // logins; drop the env overrides that could point those probes (or
    // the profile checks) back at host state as defence in depth.
    command
        .args(["doctor", "--isolated"])
        .env("VELA_HOME", &home)
        .env_remove("VELA_WSL_CORE")
        .env_remove("VELA_WSL_HOME")
        .env_remove("VELA_CLAUDE_ACP_DIR")
        .env_remove("VELA_CODEX_ACP_DIR")
        .env_remove("CLAUDE_CONFIG_DIR");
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

    validate_smoke_doctor_output(&String::from_utf8_lossy(&output.stdout))?;
    println!(
        "Packaged smoke: Windows, credential store, Job Object and read-only empty profile checks passed (WSL and login checks skipped as isolated)."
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
    // A bare `+nightly` argument would override the exact toolchain CI
    // pins through RUSTUP_TOOLCHAIN and silently build the release with
    // whatever nightly is current. Respect the pin when present; local
    // runs without one keep the historical nightly channel.
    let mut command = Command::new("cargo");
    command.args(args).current_dir(root);
    if std::env::var_os("RUSTUP_TOOLCHAIN").is_none() {
        command.env("RUSTUP_TOOLCHAIN", "nightly");
    }
    let status = command.status().context("run cargo")?;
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

    #[test]
    fn slugify_keeps_literal_underscores_like_github() {
        // GitHub anchors keep intraword underscores; only paired emphasis
        // delimiters vanish from the rendered heading text.
        assert_eq!(
            slugify("foo_bar 与 session_grants"),
            "foo_bar-与-session_grants"
        );
        assert_eq!(slugify("`prompt_send` 派发"), "prompt_send-派发");
        assert_eq!(slugify("_foo_ 与 __bar__"), "foo-与-bar");
        assert_eq!(slugify("_foo_bar_"), "foo_bar");
        assert_eq!(slugify("_未配对"), "_未配对");
        assert_eq!(slugify("未配对_"), "未配对_");
    }

    #[test]
    fn anchors_deduplicate_like_github_slugger() {
        let anchors = anchors_from_text("# Foo\n\n## Foo\n\n## Foo\n");
        assert!(anchors.contains("foo"));
        assert!(anchors.contains("foo-1"));
        assert!(anchors.contains("foo-2"));
        // A literal foo-1 heading occupies the suffix, so the second Foo
        // skips to foo-2 instead of colliding.
        let anchors = anchors_from_text("# Foo-1\n\n## Foo\n\n## Foo\n");
        assert!(anchors.contains("foo-1"));
        assert!(anchors.contains("foo"));
        assert!(anchors.contains("foo-2"));
        assert_eq!(anchors.len(), 3);
    }

    #[test]
    fn anchors_recognize_setext_headings() {
        let anchors = anchors_from_text(
            "---\ntitle: 示例\n---\n\nSetext 标题\n===\n\n二级 setext\n---\n\n---\n\n# ATX\n\n```\n# 围栏内不是标题\n```\n",
        );
        assert!(anchors.contains("setext-标题"), "{anchors:?}");
        assert!(anchors.contains("二级-setext"), "{anchors:?}");
        assert!(anchors.contains("atx"), "{anchors:?}");
        assert!(!anchors.contains("title-示例"), "{anchors:?}");
        assert!(!anchors.contains("围栏内不是标题"), "{anchors:?}");
    }

    #[test]
    fn code_path_candidates_are_conservative() {
        assert_eq!(
            code_path_candidates(
                "见 `docs/roadmap/v0.1.1007.md` 与 crates/vela-core/src/lib.rs:12"
            ),
            ["docs/roadmap/v0.1.1007.md", "crates/vela-core/src/lib.rs"]
        );
        // MCP method names, bare directories, version labels, placeholders,
        // build output, URLs, and allowlisted paths are not checked.
        for text in [
            "tools/list 与 tools/call",
            "apps/web 与 crates/vela-core",
            "docs/roadmap/v0.1.1014",
            "docs/roadmap/v0.1.xxxx.md",
            "openspec/specs/<capability>/spec.md",
            "docs/*.md",
            "apps/web/dist/index.html",
            "https://example.com/docs/guide.md",
            "./docs/guide.md",
            "docs/adr/0001-first-decision.md",
            "tools/approval.ts",
        ] {
            assert!(code_path_candidates(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn check_code_paths_reports_missing_and_accepts_either_root() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir_all(root.path().join("docs/docs"))?;
        fs::write(root.path().join("docs/guide.md"), "# Guide\n")?;
        // Only resolvable relative to the referencing file's directory.
        fs::write(root.path().join("docs/docs/local.md"), "# Local\n")?;
        let mut count = 0;
        let mut errors = Vec::new();
        check_code_paths(
            root.path(),
            "docs/page.md",
            3,
            "docs/guide.md、docs/local.md 与 docs/missing.md",
            &mut count,
            &mut errors,
        );
        assert_eq!(count, 3);
        assert_eq!(
            errors,
            ["docs/page.md:3: missing code path -> docs/missing.md"]
        );
        Ok(())
    }

    fn write_openspec_tree(root: &Path) -> Result<()> {
        let spec_dir = root.join("openspec/specs/demo");
        fs::create_dir_all(&spec_dir)?;
        fs::write(
            spec_dir.join("spec.md"),
            "# demo Specification\n\n## Purpose\n演示能力。\n\n## Requirements\n\
             ### Requirement: 做事\n\n系统 SHALL 做事。\n\n\
             #### Scenario: 正常\n\n- **WHEN** 触发\n- **THEN** 完成\n",
        )?;
        let change = root.join("openspec/changes/demo-change");
        fs::create_dir_all(change.join("specs/demo"))?;
        fs::write(
            change.join("proposal.md"),
            "# 提案\n\n## 未覆盖 / 未核验\n\n- 无\n",
        )?;
        fs::write(
            change.join("design.md"),
            "# 设计\n\n## 复用检索\n\n- 无现成方案\n",
        )?;
        fs::write(change.join("tasks.md"), "- [ ] 做\n")?;
        fs::write(
            change.join("specs/demo/spec.md"),
            "## ADDED Requirements\n\n### Requirement: 做事\n\n系统 SHALL 做事。\n\n\
             #### Scenario: 正常\n\n- **WHEN** 触发\n- **THEN** 完成\n",
        )?;
        Ok(())
    }

    #[test]
    fn openspec_check_accepts_complete_tree() -> Result<()> {
        let root = tempfile::tempdir()?;
        write_openspec_tree(root.path())?;
        assert!(openspec_violations(root.path())?.is_empty());
        assert_eq!(check_openspec_root(root.path())?, 0);
        Ok(())
    }

    #[test]
    fn openspec_check_reports_tbd_missing_artifacts_and_sections() -> Result<()> {
        let root = tempfile::tempdir()?;
        write_openspec_tree(root.path())?;
        fs::write(
            root.path().join("openspec/specs/demo/spec.md"),
            "# demo Specification\n\n## Purpose\nTBD - created by archiving change x.\n\n\
             ## Requirements\n### Requirement: 无场景\n\n系统 SHALL 做事。\n",
        )?;
        fs::remove_file(root.path().join("openspec/changes/demo-change/tasks.md"))?;
        fs::write(
            root.path().join("openspec/changes/demo-change/proposal.md"),
            "# 提案\n",
        )?;
        fs::write(
            root.path().join("openspec/changes/demo-change/design.md"),
            "# 设计\n",
        )?;
        let violations = openspec_violations(root.path())?;
        for expected in [
            "spec-purpose-tbd: openspec/specs/demo/spec.md",
            "spec-requirement-no-scenario: openspec/specs/demo/spec.md#无场景",
            "change-missing-tasks: openspec/changes/demo-change",
            "proposal-missing-uncovered-section: openspec/changes/demo-change/proposal.md",
            "design-missing-reuse-search: openspec/changes/demo-change/design.md",
        ] {
            assert!(
                violations.contains(expected),
                "missing {expected}: {violations:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn openspec_ledger_ratchets_both_ways() -> Result<()> {
        let root = tempfile::tempdir()?;
        write_openspec_tree(root.path())?;
        fs::remove_file(root.path().join("openspec/changes/demo-change/tasks.md"))?;
        // Unledgered violation fails.
        assert!(check_openspec_root(root.path()).is_err());
        // Ledgered violation passes and reports the ledger size.
        fs::write(
            root.path().join("openspec/known-violations.txt"),
            "# 存量\nchange-missing-tasks: openspec/changes/demo-change\n",
        )?;
        assert_eq!(check_openspec_root(root.path())?, 1);
        // Fixing the violation without removing the ledger entry fails.
        fs::write(
            root.path().join("openspec/changes/demo-change/tasks.md"),
            "- [ ] 做\n",
        )?;
        assert!(check_openspec_root(root.path()).is_err());
        Ok(())
    }

    #[test]
    fn release_workflow_check_rejects_ci_without_openspec_gate() {
        let bad_ci = CI_WORKFLOW_OK.replace("check-openspec", "check-versions");
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, &bad_ci).is_err());
    }

    #[test]
    fn release_workflow_check_accepts_hardened_ci() {
        // Issue #151: every CI checkout drops persisted credentials and
        // every npm install/ci disables lifecycle scripts.
        let ci = format!(
            "{CI_WORKFLOW_OK}      - uses: actions/checkout@v4\n        with:\n          persist-credentials: false\n      - run: npm ci --ignore-scripts\n      - run: npm install --ignore-scripts playwright@1.59.1\n"
        );
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, &ci).is_ok());
    }

    #[test]
    fn release_workflow_check_rejects_ci_persisted_checkout_credentials() {
        let bad_ci = format!("{CI_WORKFLOW_OK}      - uses: actions/checkout@v4\n");
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, &bad_ci).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_ci_npm_without_ignore_scripts() {
        for command in [
            "npm install --prefix $tools @playwright/mcp@0.0.82",
            "npm ci --prefix $tools",
        ] {
            let bad_ci = format!("{CI_WORKFLOW_OK}      - run: {command}\n");
            assert!(
                check_release_workflow_text(RELEASE_WORKFLOW_OK, &bad_ci).is_err(),
                "{command}"
            );
        }
    }

    #[test]
    fn release_workflow_check_rejects_ci_without_ipc_contract_gate() {
        let bad_ci = CI_WORKFLOW_OK.replace("check-ipc-contract", "check-versions");
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, &bad_ci).is_err());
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

    const RELEASE_WORKFLOW_OK: &str = "permissions:\n  contents: read\n\nconcurrency:\n  group: release-${{ github.ref }}\n  cancel-in-progress: false\n\njobs:\n  preflight:\n    steps:\n      - run: |\n          if [ \"$GITHUB_REF_TYPE\" != \"tag\" ]; then exit 1; fi\n          case \"$GITHUB_REF_NAME\" in v*) ;; *) exit 1 ;; esac\n          test -s \"docs/release/${GITHUB_REF_NAME}.md\"\n      - uses: actions/checkout@v4\n        with:\n          persist-credentials: false\n          fetch-depth: 0\n      - run: git merge-base --is-ancestor \"$GITHUB_SHA\" origin/main\n      - run: cargo build\n      - run: cargo run -p xtask -- check-versions\n      - run: cargo test -p xtask\n      - run: python3 tools/test-verify-codex-acp-bundle.py\n      - run: ./target/release/vela-wsl --version\n      - run: cargo run -p xtask -- smoke-native-preview release/folder\n  ci-gates:\n    needs: preflight\n    uses: ./.github/workflows/ci.yml\n    permissions:\n      contents: read\n  linux-core:\n    needs: [preflight, ci-gates]\n    steps:\n      - run: cargo build\n  publish:\n    permissions:\n      contents: write\n    steps:\n      - uses: actions/checkout@v4\n        with:\n          persist-credentials: false\n      - run: |\n          case \"$label\" in\n            *-*) prerelease=\"--prerelease\" ;;\n          esac\n          gh release view \"$GITHUB_REF_NAME\" --json assets,isPrerelease\n          test \"$state\" = \"uploaded\"\n          gh release upload \"$GITHUB_REF_NAME\" missing.zip\n          gh release create $prerelease\n        env:\n          GH_TOKEN: token\n";

    const CI_WORKFLOW_OK: &str = "name: CI\n\non:\n  workflow_call:\n\nconcurrency:\n  group: ci-${{ github.ref }}\n  cancel-in-progress: true\n\njobs:\n  docs-links:\n    steps:\n      - run: cargo run --locked -p xtask -- check-openspec\n      - run: cargo run --locked -p xtask -- check-workflow-pins\n      - run: cargo run --locked -p xtask -- check-ipc-contract\n";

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

    #[test]
    fn release_workflow_check_accepts_publish_only_write() {
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, CI_WORKFLOW_OK).is_ok());
    }

    #[test]
    fn release_workflow_check_rejects_top_level_write() {
        let bad = RELEASE_WORKFLOW_OK.replacen("contents: read", "contents: write", 1);
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_persisted_checkout_credentials() {
        let bad = RELEASE_WORKFLOW_OK.replacen("persist-credentials: false\n", "", 1);
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_packaged_smoke() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: cargo run -p xtask -- smoke-native-preview release/folder\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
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
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_preview_keyed_prerelease() {
        // The pre-#111 shape: only lowercase "preview" labels were
        // prereleases, so rc/uppercase-PREVIEW tags published as Latest.
        let bad = RELEASE_WORKFLOW_OK.replacen("*-*)", "*preview*)", 1);
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_prerelease_marking() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "            *-*) prerelease=\"--prerelease\" ;;\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_token_in_build_job() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "- run: cargo build",
            "- run: cargo build\n        env:\n          GH_TOKEN: token",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_version_consistency_check() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: cargo run -p xtask -- check-versions\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_xtask_tests() {
        let bad = RELEASE_WORKFLOW_OK.replacen("      - run: cargo test -p xtask\n", "", 1);
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_bundle_verifier_tests() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: python3 tools/test-verify-codex-acp-bundle.py\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_concurrency() {
        // The pre-#132 shape: same-tag runs could race to publish.
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "concurrency:\n  group: release-${{ github.ref }}\n  cancel-in-progress: false\n\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_tag_ref_check() {
        // The pre-#132 shape: workflow_dispatch from a branch only
        // failed after toolchain setup on the version mismatch.
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "          if [ \"$GITHUB_REF_TYPE\" != \"tag\" ]; then exit 1; fi\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_notes_check() {
        // The pre-#132 shape: missing release notes only failed in
        // the publish step, after the full Windows build.
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "          test -s \"docs/release/${GITHUB_REF_NAME}.md\"\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_non_idempotent_publish() {
        // The pre-#132 shape: gh release create alone, so a rerun
        // after a partial upload failed and left the release broken.
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "          gh release upload \"$GITHUB_REF_NAME\" missing.zip\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_clobber_upload() {
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "gh release upload \"$GITHUB_REF_NAME\" missing.zip",
            "gh release upload \"$GITHUB_REF_NAME\" missing.zip --clobber",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_counting_incomplete_assets() {
        // Counting a same-name asset as published without checking its
        // state would skip re-uploading an incomplete leftover.
        let bad = RELEASE_WORKFLOW_OK.replacen("          test \"$state\" = \"uploaded\"\n", "", 1);
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_tag_not_checked_against_main() {
        // The pre-#133 shape: any commit could be tagged and released.
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "      - run: git merge-base --is-ancestor \"$GITHUB_SHA\" origin/main\n",
            "",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_missing_ci_gates() {
        // The pre-#133 shape: release skipped docs-links/ade-headless
        // and the frontend tests that CI requires.
        let bad = RELEASE_WORKFLOW_OK.replacen("    uses: ./.github/workflows/ci.yml\n", "", 1);
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
        let bad = RELEASE_WORKFLOW_OK.replacen(
            "    needs: [preflight, ci-gates]\n",
            "    needs: preflight\n",
            1,
        );
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
    }

    #[test]
    fn release_workflow_check_rejects_uncallable_ci() {
        let bad_ci = CI_WORKFLOW_OK.replacen("  workflow_call:\n", "", 1);
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, &bad_ci).is_err());
        // Keying the CI group on github.workflow self-cancels when
        // Release calls it (the caller name is "Release").
        let bad_ci = CI_WORKFLOW_OK.replacen(
            "group: ci-${{ github.ref }}",
            "group: ${{ github.workflow }}-${{ github.ref }}",
            1,
        );
        assert!(check_release_workflow_text(RELEASE_WORKFLOW_OK, &bad_ci).is_err());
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
        assert!(validate_wsl_elf(
            b"not an elf at all, padded to pass length.......",
            "0.1.1010"
        )
        .is_err());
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
        let error = validate_wsl_elf(&stale, "0.1.1010")
            .unwrap_err()
            .to_string();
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
        assert!(check_release_workflow_text(&bad, CI_WORKFLOW_OK).is_err());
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

    #[test]
    fn smoke_doctor_output_requires_isolated_skips() {
        let isolated = "Windows 11: OK (26100)
Credential Manager: OK (read/write/delete)
Job Object: OK (kill-on-close)
WSL2: SKIPPED (isolated smoke)
ACP profiles: FAILED (unconfigured [])
MCP profiles: FAILED (unconfigured [])
MCP runtimes: FAILED (PATH uvx=false npx=true)
Claude login: SKIPPED (isolated smoke)
Codex login: SKIPPED (isolated smoke)
";
        assert!(validate_smoke_doctor_output(isolated).is_ok());
        // Host state must not pass as an isolated result.
        for host_line in [
            (
                "WSL2: SKIPPED (isolated smoke)",
                "WSL2: OK (Ubuntu: {\"wsl2\":true})",
            ),
            (
                "WSL2: SKIPPED (isolated smoke)",
                "WSL2: FAILED (未发现用户发行版)",
            ),
            (
                "Claude login: SKIPPED (isolated smoke)",
                "Claude login: OK (logged_in)",
            ),
            (
                "Codex login: SKIPPED (isolated smoke)",
                "Codex login: FAILED (ACP CLI 未配置)",
            ),
        ] {
            let leaked = isolated.replace(host_line.0, host_line.1);
            assert!(
                validate_smoke_doctor_output(&leaked).is_err(),
                "accepted host line: {}",
                host_line.1
            );
        }
    }

    #[test]
    fn cargo_metadata_probe_is_locked() {
        // The metadata probe runs before the --locked release builds;
        // without --locked it would silently re-resolve and rewrite
        // Cargo.lock, defeating those builds' lock check.
        assert_eq!(CARGO_METADATA_ARGS[0], "metadata");
        assert!(
            CARGO_METADATA_ARGS.contains(&"--locked"),
            "cargo metadata must pass --locked: {CARGO_METADATA_ARGS:?}"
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
