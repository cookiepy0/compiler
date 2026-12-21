use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

use crate::adapters;
use crate::core::builder::{self, BuildOptions};
use crate::core::config::{state_dir, Config};
use crate::core::downloader;
use crate::core::github::GitHub;
use crate::core::state::State;

#[derive(Debug, Default)]
pub struct Cli {
    pub command: Option<Command>,
}

#[derive(Debug)]
pub enum Command {
    Build(BuildArgs),
    Status,
    Logs(LogsArgs),
    Download(DownloadArgs),
    Clean,
    Languages,
    Version,
    Config(ConfigAction),
    Proxy(ProxyAction),
}

#[derive(Debug, Default)]
pub struct BuildArgs {
    pub path: String,
    pub language: Option<String>,
    pub release: bool,
    pub profile: Option<String>,
    pub target: Option<String>,
    pub runner: Option<String>,
    pub output: Option<String>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Default)]
pub struct LogsArgs {
    pub failed: bool,
    pub tail: Option<usize>,
}

#[derive(Debug, Default)]
pub struct DownloadArgs {
    pub output: Option<String>,
}

#[derive(Debug)]
pub enum ConfigAction {
    Show,
    Get(String),
    Set(String, String),
    Path,
    Reset,
}

#[derive(Debug)]
pub enum ProxyAction {
    Enable,
    Disable,
    Status,
    Exec(String, Vec<String>),
}

const HELP: &str = r#"Compiler Lite - compile projects remotely on GitHub Actions

Usage:
  compiler build [PATH] [OPTIONS] [-- EXTRA_ARGS...]
  compiler status
  compiler logs [--failed] [--tail N]
  compiler download [--output DIR]
  compiler clean
  compiler languages
  compiler version
  compiler config [get KEY | set KEY VALUE | path | reset]
  compiler proxy <enable|disable|status>

Build options:
  -l, --language <ID>   Force a language adapter (see `compiler languages`)
  -r, --release         Build with the release profile
      --profile <NAME>  Build profile (release, debug or a custom Cargo profile)
      --target <TRIPLE> Remote target (Rust triple, or GOOS/GOARCH for Go)
      --runner <LABEL>  GitHub Actions runner label (default ubuntu-latest;
                        e.g. ubuntu-24.04-arm for a native ARM build)
  -o, --output <DIR>    Output directory (default ./compiler-output)
  --                    Extra arguments forwarded to the remote build tool

Authentication uses your existing GitHub CLI session (`gh auth login` once).
Artifacts are verified with SHA-256 and saved to ./compiler-output/.
"#;

fn next_value(args: &[String], i: &mut usize, flag: &str) -> Result<String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| anyhow!("{flag} requires a value"))
}

pub fn parse(argv: Vec<String>) -> Result<Cli> {
    let mut args = argv.into_iter().skip(1).peekable();
    let Some(first) = args.next() else { return Ok(Cli { command: None }); };
    let rest: Vec<String> = args.collect();
    let command = match first.as_str() {
        "-h" | "--help" | "help" => return Ok(Cli { command: None }),
        "-V" | "--version" => Command::Version,
        "version" => Command::Version,
        "languages" => Command::Languages,
        "status" => Command::Status,
        "clean" => Command::Clean,
        "build" => {
            let mut b = BuildArgs { path: ".".into(), ..Default::default() };
            let mut i = 0;
            let mut positional = Vec::new();
            while i < rest.len() {
                let a = rest[i].as_str();
                match a {
                    "--" => { b.extra_args = rest[i + 1..].to_vec(); i = rest.len(); break; }
                    "-l" | "--language" => b.language = Some(next_value(&rest, &mut i, a)?),
                    "-r" | "--release" => b.release = true,
                    "--profile" => b.profile = Some(next_value(&rest, &mut i, a)?),
                    "--target" => b.target = Some(next_value(&rest, &mut i, a)?),
                    "--runner" => b.runner = Some(next_value(&rest, &mut i, a)?),
                    "-o" | "--output" => b.output = Some(next_value(&rest, &mut i, a)?),
                    "-h" | "--help" => return Ok(Cli { command: None }),
                    x if x.starts_with('-') => bail!("unknown build option `{x}` (see `compiler --help`)"),
                    x => positional.push(x.to_string()),
                }
                i += 1;
            }
            if positional.len() > 1 { bail!("unexpected arguments: {}", positional[1..].join(" ")); }
            if let Some(p) = positional.into_iter().next() { b.path = p; }
            Command::Build(b)
        }
        "logs" => {
            let mut l = LogsArgs::default();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--failed" => l.failed = true,
                    "--tail" => { let v = next_value(&rest, &mut i, "--tail")?; l.tail = Some(v.parse().context("--tail expects a number")?); }
                    "-h" | "--help" => return Ok(Cli { command: None }),
                    x => bail!("unknown logs option `{x}`"),
                }
                i += 1;
            }
            Command::Logs(l)
        }
        "download" => {
            let mut d = DownloadArgs::default();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "-o" | "--output" => d.output = Some(next_value(&rest, &mut i, "--output")?),
                    "-h" | "--help" => return Ok(Cli { command: None }),
                    x => bail!("unknown download option `{x}`"),
                }
                i += 1;
            }
            Command::Download(d)
        }
        "config" => {
            let action = match rest.first().map(|s| s.as_str()) {
                None => ConfigAction::Show,
                Some("get") => ConfigAction::Get(rest.get(1).cloned().ok_or_else(|| anyhow!("usage: compiler config get KEY"))?),
                Some("set") => {
                    let key = rest.get(1).cloned().ok_or_else(|| anyhow!("usage: compiler config set KEY VALUE"))?;
                    let value = rest.get(2).cloned().ok_or_else(|| anyhow!("usage: compiler config set KEY VALUE"))?;
                    ConfigAction::Set(key, value)
                }
                Some("path") => ConfigAction::Path,
                Some("reset") => ConfigAction::Reset,
                Some("-h") | Some("--help") => return Ok(Cli { command: None }),
                Some(other) => bail!("unknown config action `{other}` (get, set, path, reset)"),
            };
            Command::Config(action)
        }
        "proxy" => {
            let action = match rest.first().map(|s| s.as_str()) {
                Some("enable") => ProxyAction::Enable,
                Some("disable") => ProxyAction::Disable,
                Some("status") => ProxyAction::Status,
                Some("exec") => {
                    let tool = rest.get(1).cloned().ok_or_else(|| anyhow!("usage: compiler proxy exec <tool> [args...]"))?;
                    ProxyAction::Exec(tool, rest[2..].to_vec())
                }
                Some("-h") | Some("--help") | None => return Ok(Cli { command: None }),
                Some(other) => bail!("unknown proxy action `{other}` (enable, disable, status)"),
            };
            Command::Proxy(action)
        }
        x => bail!("unknown command `{x}` (see `compiler --help`)"),
    };
    Ok(Cli { command: Some(command) })
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.command {
        None => { print!("{HELP}"); Ok(()) }
        Some(Command::Build(a)) => build_cmd(a),
        Some(Command::Status) => status_cmd(),
        Some(Command::Logs(a)) => logs_cmd(a),
        Some(Command::Download(a)) => download_cmd(a),
        Some(Command::Clean) => clean_cmd(),
        Some(Command::Languages) => languages_cmd(),
        Some(Command::Version) => version_cmd(),
        Some(Command::Config(a)) => config_cmd(a),
        Some(Command::Proxy(a)) => proxy_cmd(a),
    }
}

fn build_cmd(a: BuildArgs) -> Result<()> {
    let profile = match (&a.profile, a.release) {
        (Some(p), _) => Some(p.clone()),
        (None, true) => Some("release".into()),
        (None, false) if a.extra_args.iter().any(|x| x == "--release") => Some("release".into()),
        _ => None,
    };
    let opts = BuildOptions {
        path: PathBuf::from(&a.path),
        language: a.language,
        profile,
        target: a.target,
        runner: a.runner,
        output: a.output,
        extra_args: a.extra_args,
    };
    builder::build(opts)
}

fn status_cmd() -> Result<()> {
    let state = State::load();
    let Some(b) = state.last_build else {
        println!("No builds recorded yet. Run: compiler build .");
        return Ok(());
    };
    println!("Compiler Lite v{}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Build ID:     {}", b.build_id);
    println!("Project:      {}", b.project_name);
    println!("Language:     {} ({})", b.language, b.build_system);
    println!("Profile:      {}", b.profile);
    if let Some(t) = &b.target { println!("Target:       {t}"); }
    if let Some(r) = &b.runner { if r != "ubuntu-latest" { println!("Runner:       {r}"); } }
    println!("Repository:   {}", b.repository);
    if let Some(u) = &b.run_url { println!("Run:          {u}"); }
    println!("Recorded at:  {}", b.created_at);
    if let Some(run_id) = b.run_id {
        let cfg = Config::load()?;
        match GitHub::connect(&repo_template(&cfg)) {
            Ok(gh) => match gh.run(run_id) {
                Ok(v) => {
                    let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("unknown");
                    let conclusion = v.get("conclusion").and_then(|s| s.as_str()).unwrap_or("-");
                    println!("GitHub:       status={status}, conclusion={conclusion}");
                }
                Err(e) => println!("GitHub:       could not query run ({e})"),
            },
            Err(e) => println!("GitHub:       could not authenticate ({e})"),
        }
    }
    println!("Local status: {}{}", b.status, if b.downloaded { " (artifacts downloaded and verified)" } else { "" });
    println!("Output:       {}", b.output_dir);
    if !b.files.is_empty() {
        println!("Files:");
        for f in &b.files { println!("  - {f}"); }
    }
    Ok(())
}

fn repo_template(cfg: &Config) -> String {
    cfg.repository.clone().unwrap_or_else(|| "{user}/compiler".into())
}

fn logs_cmd(a: LogsArgs) -> Result<()> {
    let state = State::load();
    let Some(b) = state.last_build else { bail!("no builds recorded yet. Run: compiler build ."); };
    let Some(run_id) = b.run_id else { bail!("the last build has no workflow run (did the upload fail?)"); };
    let failed = a.failed || b.conclusion.as_deref().map(|c| c != "success").unwrap_or(false);
    match builder::fetch_logs(&b.repository, run_id, failed) {
        Ok(text) => {
            let lines: Vec<&str> = text.lines().collect();
            let start = a.tail.map(|n| lines.len().saturating_sub(n)).unwrap_or(0);
            for l in &lines[start..] { println!("{l}"); }
            Ok(())
        }
        Err(e) => {
            let path = state_dir().join("logs").join(format!("{}.log", b.build_id));
            if path.is_file() {
                eprintln!("Could not fetch live logs ({e}); showing saved local log {}", path.display());
                print!("{}", std::fs::read_to_string(path)?);
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

fn download_cmd(a: DownloadArgs) -> Result<()> {
    let state = State::load();
    let Some(b) = state.last_build else { bail!("no builds recorded yet. Run: compiler build ."); };
    let Some(run_id) = b.run_id else { bail!("the last build has no workflow run"); };
    if b.conclusion.as_deref() != Some("success") {
        bail!("the last build did not succeed (conclusion: {}). There may be no artifact to download.", b.conclusion.as_deref().unwrap_or("unknown"));
    }
    let output = builder::resolve_output(a.output.as_deref().unwrap_or(&b.output_dir));
    let tmp = state_dir().join("downloads").join(&b.build_id);
    println!("Downloading {} from run {run_id}...", b.artifact_name);
    downloader::download_artifact(&b.repository, run_id, &b.artifact_name, &tmp)?;
    let files = downloader::verify_manifest(&tmp)?;
    let res = downloader::import_verified(&tmp, &files, &output)?;
    let _ = std::fs::remove_dir_all(&tmp);
    println!("SHA-256 verified {} file(s).", res.files.len());
    println!("Output: {}", res.output_dir.display());
    for f in &res.files { println!("  - {}", res.output_dir.join(f).display()); }
    Ok(())
}

fn clean_cmd() -> Result<()> {
    let cfg = Config::load()?;
    let state = State::load();
    let mut removed = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(b) = &state.last_build { dirs.push(PathBuf::from(&b.output_dir)); }
    dirs.push(builder::resolve_output(&cfg.output_dir));
    dirs.sort();
    dirs.dedup();
    for d in dirs {
        if d.exists() && d.is_dir() {
            let looks_like_outputs = d.file_name().map(|n| n.to_string_lossy().contains("compiler-output")).unwrap_or(false)
                || d.join("MANIFEST.sha256").exists()
                || d.read_dir().map(|mut r| r.next().is_none()).unwrap_or(false);
            if !looks_like_outputs {
                eprintln!("Skipping {} (not recognised as a compiler-output directory)", d.display());
                continue;
            }
            std::fs::remove_dir_all(&d).with_context(|| format!("removing {}", d.display()))?;
            removed.push(d);
        }
    }
    if let Some(b) = &state.last_build {
        if !b.branch.is_empty() {
            if let Ok(gh) = GitHub::connect(&repo_template(&cfg)) {
                if gh.delete_branch(&b.branch).is_ok() {
                    println!("Removed remote build branch {}", b.branch);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(state_dir().join("logs"));
    let state_path = State::path();
    if state_path.exists() { std::fs::remove_file(&state_path)?; }
    for d in removed { println!("Removed {}", d.display()); }
    println!("Clean complete.");
    Ok(())
}

fn languages_cmd() -> Result<()> {
    println!("Compiler Lite v{} - supported languages", env!("CARGO_PKG_VERSION"));
    println!();
    println!("{:<12} {:<12} {:<28} {}", "ID", "LANGUAGE", "TOOLS", "DETECTED BY");
    println!("{}", "-".repeat(96));
    for a in adapters::registry() {
        println!("{:<12} {:<12} {:<28} {}", a.id(), a.display_name(), a.tools().join(", "), a.markers().join(", "));
    }
    println!();
    println!("Force one with: compiler build . --language <id>");
    Ok(())
}

fn version_cmd() -> Result<()> {
    println!("Compiler Lite v{}", env!("CARGO_PKG_VERSION"));
    println!("OS/Arch:    {}/{}", std::env::consts::OS, std::env::consts::ARCH);
    println!("Execution:  GitHub Actions (GitHub API + Artifacts)");
    println!("Auth:       GitHub CLI (`gh`) session");
    println!("Platforms:  x86_64 Linux (primary); any platform with Rust and `gh`");
    Ok(())
}

fn config_cmd(a: ConfigAction) -> Result<()> {
    let mut cfg = Config::load()?;
    match a {
        ConfigAction::Show => {
            println!("Config file: {}", Config::path().display());
            println!("{}", serde_json::to_string_pretty(&cfg)?);
            println!("\nChange values with: compiler config set <key> <value>");
            Ok(())
        }
        ConfigAction::Path => { println!("{}", Config::path().display()); Ok(()) }
        ConfigAction::Get(key) => { println!("{}", cfg.get(&key)?); Ok(()) }
        ConfigAction::Set(key, value) => {
            cfg.set(&key, &value)?;
            cfg.save()?;
            println!("{key} = {}", cfg.get(&key)?);
            Ok(())
        }
        ConfigAction::Reset => {
            let p = Config::path();
            if p.exists() { std::fs::remove_file(&p)?; }
            println!("Configuration reset to defaults.");
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Proxy mode: optional integration so `cargo build ...` can run remotely.
// ---------------------------------------------------------------------------

const PROXY_MARKER: &str = "# compiler-lite-proxy";

fn proxy_bin_dir() -> PathBuf {
    crate::core::config::home_dir().join(".local/share/compiler/proxy/bin")
}

fn shell_rc_files() -> Vec<PathBuf> {
    let home = crate::core::config::home_dir();
    [".bashrc", ".zshrc"].iter().map(|n| home.join(n)).filter(|p| p.is_file()).collect()
}

fn proxy_cmd(a: ProxyAction) -> Result<()> {
    match a {
        ProxyAction::Enable => proxy_enable(),
        ProxyAction::Disable => proxy_disable(),
        ProxyAction::Status => proxy_status(),
        ProxyAction::Exec(tool, args) => proxy_exec(&tool, &args),
    }
}

fn find_real_cargo() -> Result<PathBuf> {
    let proxy_dir = proxy_bin_dir();
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        if dir == proxy_dir { continue; }
        let cand = dir.join("cargo");
        if cand.is_file() { return Ok(cand); }
    }
    bail!("could not find a real `cargo` binary in PATH");
}

fn proxy_enable() -> Result<()> {
    let real = find_real_cargo()?;
    let compiler = std::env::current_exe().context("resolving compiler binary path")?;
    let dir = proxy_bin_dir();
    std::fs::create_dir_all(&dir)?;
    let shim = format!(
        r#"#!/bin/sh
{marker}
# Generated by `compiler proxy enable`. Remove with `compiler proxy disable`.
# Only `cargo build` / `cargo b` are forwarded; every other invocation goes to real cargo.
REAL_CARGO='{real}'
COMPILER_BIN='{compiler}'
if [ "${{COMPILER_PROXY_DISABLE:-0}}" = "1" ] || [ ! -x "$COMPILER_BIN" ]; then
  exec "$REAL_CARGO" "$@"
fi
case "$1" in
  build|b)
    shift
    exec "$COMPILER_BIN" proxy exec cargo "$@"
    ;;
  *)
    exec "$REAL_CARGO" "$@"
    ;;
esac
"#,
        marker = PROXY_MARKER,
        real = real.display(),
        compiler = compiler.display()
    );
    let shim_path = dir.join("cargo");
    std::fs::write(&shim_path, shim)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
    }
    let export_line = format!("export PATH=\"{}$PATH\" {PROXY_MARKER}", dir.display());
    let mut updated = Vec::new();
    for rc in shell_rc_files() {
        let content = std::fs::read_to_string(&rc).unwrap_or_default();
        if !content.contains(PROXY_MARKER) {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&rc)?;
            writeln!(f, "\n{export_line}")?;
            updated.push(rc);
        }
    }
    println!("Proxy enabled for cargo.");
    println!("  Shim:     {}", shim_path.display());
    println!("  Compiler: {}", compiler.display());
    println!("  Real:     {}", real.display());
    for rc in updated { println!("  Added PATH entry to {}", rc.display()); }
    println!();
    println!("Open a new shell (or `source ~/.bashrc`) and run:");
    println!("  cargo build --release");
    println!("Artifacts are placed in ./compiler-output/ and copied to ./target/<profile>/ when possible.");
    println!("Disable at any time with `compiler proxy disable` or COMPILER_PROXY_DISABLE=1.");
    Ok(())
}

fn proxy_disable() -> Result<()> {
    let dir = proxy_bin_dir();
    let shim = dir.join("cargo");
    if shim.exists() { std::fs::remove_file(&shim)?; }
    let mut touched = Vec::new();
    for rc in shell_rc_files() {
        let Ok(content) = std::fs::read_to_string(&rc) else { continue };
        if content.contains(PROXY_MARKER) {
            let mut out = content.lines().filter(|l| !l.contains(PROXY_MARKER)).collect::<Vec<_>>().join("\n");
            out.push('\n');
            std::fs::write(&rc, out)?;
            touched.push(rc);
        }
    }
    println!("Proxy disabled.");
    for rc in touched { println!("  Removed PATH entry from {}", rc.display()); }
    println!("Open a new shell or `source ~/.bashrc` to restore your original cargo.");
    Ok(())
}

fn proxy_status() -> Result<()> {
    let dir = proxy_bin_dir();
    let shim = dir.join("cargo");
    let installed = shim.is_file();
    let in_path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d == dir)).unwrap_or(false);
    let mut in_rc = false;
    for rc in shell_rc_files() { if std::fs::read_to_string(&rc).unwrap_or_default().contains(PROXY_MARKER) { in_rc = true; } }
    println!("Proxy for cargo: {}", if installed && in_rc { "enabled" } else if installed { "installed (shell not configured)" } else { "disabled" });
    println!("  Shim:      {} ({})", shim.display(), if installed { "present" } else { "missing" });
    println!("  PATH now:  {}", if in_path { "includes proxy dir" } else { "does not include proxy dir (open a new shell)" });
    println!("  Shell rc:  {}", if in_rc { "configured" } else { "not configured" });
    if in_path && installed {
        match ProcessCommand::new("cargo").arg("--version").output() {
            Ok(o) => println!("  cargo:     {} (shim active)", String::from_utf8_lossy(&o.stdout).trim()),
            Err(e) => println!("  cargo:     unavailable ({e})"),
        }
    }
    println!("Scope: only `cargo build`/`cargo b` are forwarded. GCC/Clang/CMake/Make/etc. do not have a universal remote-compiler protocol;");
    println!("       use `compiler build . --language <c|cpp|...>` for those (see docs/INTEGRATIONS.md).");
    Ok(())
}

fn proxy_exec(tool: &str, args: &[String]) -> Result<()> {
    match tool {
        "cargo" => proxy_exec_cargo(args),
        other => bail!("proxy exec supports `cargo` only; for {other} use `compiler build . --language <id> -- <args>` (see docs/INTEGRATIONS.md)"),
    }
}

fn fallback_cargo(args: &[String], reason: &str) -> Result<()> {
    eprintln!("compiler proxy: {reason}; delegating to local cargo.");
    let real = find_real_cargo()?;
    let status = ProcessCommand::new(real).arg("build").args(args).status().context("running local cargo")?;
    if !status.success() { std::process::exit(status.code().unwrap_or(1)); }
    Ok(())
}

fn proxy_exec_cargo(args: &[String]) -> Result<()> {
    if std::env::var("COMPILER_PROXY_DISABLE").map(|v| v == "1").unwrap_or(false) {
        return fallback_cargo(args, "COMPILER_PROXY_DISABLE=1");
    }
    let mut profile: Option<String> = None;
    let mut target: Option<String> = None;
    let mut manifest: Option<PathBuf> = None;
    let mut extra: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut take_value = |name: &str, i: &mut usize| -> Result<String> {
            *i += 1;
            args.get(*i).cloned().ok_or_else(|| anyhow!("{name} requires a value"))
        };
        match a {
            "--release" | "-r" => profile = Some("release".into()),
            "--profile" => profile = Some(take_value("--profile", &mut i)?),
            "--target" => target = Some(take_value("--target", &mut i)?),
            "--manifest-path" => manifest = Some(PathBuf::from(take_value("--manifest-path", &mut i)?)),
            "--features" | "-F" => { let v = take_value("--features", &mut i)?; extra.push("--features".into()); extra.push(v); }
            "--package" | "-p" => { let v = take_value("--package", &mut i)?; extra.push("--package".into()); extra.push(v); }
            "--bin" | "--example" => { let v = take_value(a, &mut i)?; extra.push(a.into()); extra.push(v); }
            "--all-features" | "--no-default-features" | "--locked" | "--offline" | "--frozen" | "--lib" | "--bins" | "--workspace" | "--all" | "--all-targets" | "--examples" | "--tests" | "--benches" | "--quiet" | "-q" | "--verbose" | "-v" => extra.push(a.into()),
            "--color" | "-j" | "--jobs" => { let v = take_value(a, &mut i)?; extra.push(a.into()); extra.push(v); }
            "--target-dir" => { let _ = take_value("--target-dir", &mut i)?; /* local-only, ignored remotely */ }
            _ if a.starts_with('-') => return fallback_cargo(args, &format!("unsupported flag `{a}`")),
            _ => return fallback_cargo(args, &format!("unsupported positional argument `{a}` (workspace/package selection is not yet supported)")),
        }
        i += 1;
    }
    let path = match manifest {
        Some(m) => m.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from(".")),
        None => PathBuf::from("."),
    };
    let opts = BuildOptions { path, language: Some("rust".into()), profile: profile.clone(), target, runner: None, output: None, extra_args: extra };
    builder::build(opts)?;

    // Make the produced binaries available where Cargo users expect them.
    let state = State::load();
    if let Some(b) = state.last_build {
        if b.downloaded {
            let out = PathBuf::from(&b.output_dir);
            let profile_dir = match profile.as_deref() {
                Some("debug") | None => "debug".to_string(),
                Some(p) => p.to_string(),
            };
            let target_dir = Path::new(".").join("target").join(&profile_dir);
            if std::fs::create_dir_all(&target_dir).is_ok() {
                let mut copied = Vec::new();
                for f in &b.files {
                    let src = out.join(f);
                    if !src.is_file() { continue; }
                    let name = Path::new(f).file_name().unwrap_or_default();
                    if name.is_empty() { continue; }
                    let dst = target_dir.join(name);
                    if std::fs::copy(&src, &dst).is_ok() {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let _ = std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755));
                        }
                        copied.push(dst);
                    }
                }
                if !copied.is_empty() {
                    println!("\nInstalled into {}:", target_dir.display());
                    for c in copied { println!("  - {}", c.display()); }
                }
            }
        }
    }
    Ok(())
}
