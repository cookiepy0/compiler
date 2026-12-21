//! Build orchestration: analyze -> prepare -> upload -> remote compile -> download -> verify.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::config::{state_dir, Config};
use super::git::{self, GitInfo};
use super::github::{AuthRequired, GitHub};
use super::state::{now_rfc3339, BuildState, State};
use super::{downloader, uploader};
use crate::adapters::{self, Adapter};
use crate::utils::{human_size, sha256_hex};

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    pub path: PathBuf,
    pub language: Option<String>,
    pub profile: Option<String>,
    pub target: Option<String>,
    pub runner: Option<String>,
    pub output: Option<String>,
    pub extra_args: Vec<String>,
}

pub fn new_build_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let pid = std::process::id();
    let mix = sha256_hex(format!("{nanos}-{pid}").as_bytes());
    format!("b{}-{}", (nanos / 1_000_000_000) as u64, &mix[..8])
}

fn project_name(root: &Path) -> String {
    root.file_name().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "project".into())
}

fn repo_template(cfg: &Config) -> String {
    match &cfg.repository {
        Some(r) if !r.trim().is_empty() => r.clone(),
        _ => "{user}/compiler".into(),
    }
}

pub fn resolve_output(dir: &str) -> PathBuf {
    let p = PathBuf::from(dir);
    if p.is_absolute() { p } else { std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p) }
}

pub fn build(opts: BuildOptions) -> Result<()> {
    let cfg = Config::load()?;
    let path = if opts.path.as_os_str().is_empty() { PathBuf::from(".") } else { opts.path.clone() };
    if !path.exists() { bail!("path does not exist: {}", path.display()); }
    if !path.is_dir() { bail!("path is not a directory: {}", path.display()); }

    println!("Compiler Lite v{}", env!("CARGO_PKG_VERSION"));
    println!();

    // Authenticate early through the existing gh session.
    let gh = match GitHub::connect(&repo_template(&cfg)) {
        Ok(gh) => gh,
        Err(e) if e.downcast_ref::<AuthRequired>().is_some() => {
            return Err(AuthPrint("GitHub authentication required.\n\nRun:\n  gh auth login\n\nThen try again:\n  compiler build .".into()).into());
        }
        Err(e) => return Err(e),
    };

    // [1/5] Analyze
    println!("[1/5] Analyzing project...");
    let info = git::inspect(&path)?;
    let root = info.root.clone();
    let name = project_name(&root);
    let collected = git::collect_files(&root, info.is_repo, &cfg.extra_excludes, cfg.max_file_bytes)?;
    if collected.files.is_empty() { bail!("no files found to compile in {}", root.display()); }
    let file_list: Vec<String> = collected.files.iter().map(|f| f.rel.clone()).collect();
    let detections = adapters::detect_all(&file_list);

    let adapter: Box<dyn Adapter> = match &opts.language {
        Some(lang) => adapters::find(lang).ok_or_else(|| anyhow!("unknown language `{lang}`. Run `compiler languages` to list supported adapters."))?,
        None => {
            let Some(best) = detections.first() else {
                bail!("could not detect a supported language. Use --language <id>. Run `compiler languages` to see the list.");
            };
            if detections.len() > 1 && detections[1].confidence >= best.confidence.saturating_sub(10) {
                let others: Vec<String> = detections.iter().skip(1).filter(|d| d.confidence >= best.confidence.saturating_sub(10)).map(|d| format!("{} ({})", d.display, d.build_system)).collect();
                eprintln!("  Note: ambiguous project, also matched: {}. Selected {}; override with --language.", others.join(", "), best.display);
            }
            adapters::find(best.language).expect("detected adapter exists")
        }
    };
    let detection = {
        let ctx = adapters::DetectCtx { files: &file_list };
        adapter.detect(&ctx)
    };
    let build_system = detection.as_ref().map(|d| d.build_system.to_string()).unwrap_or_else(|| adapter.tools().first().unwrap_or(&"default").to_string());
    let profile = opts.profile.clone().unwrap_or_else(|| "debug".to_string());
    let runner = opts.runner.clone().unwrap_or_else(|| "ubuntu-latest".to_string());
    if !runner.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) || runner.len() > 64 {
        bail!("invalid runner label `{runner}` (letters, digits, '.', '_' and '-' only)");
    }

    let git_desc = if info.is_repo {
        format!(
            "branch {} ({}), {} modified, {} untracked — uncommitted changes included",
            info.branch.as_deref().unwrap_or("detached"), info.head.as_deref().unwrap_or("no commits yet"), info.modified.len(), info.untracked.len()
        )
    } else {
        "not a git repository — packaging the working directory".to_string()
    };
    println!("  Project:      {name}");
    println!("  Path:         {}", root.display());
    println!("  Git:          {git_desc}");
    println!("  Language:     {} ({})", adapter.display_name(), adapter.id());
    println!("  Build system: {build_system}");
    println!("  Profile:      {profile}");
    if let Some(t) = &opts.target { println!("  Target:       {t}"); }
    println!("  Runner:       {runner}");
    println!("  Files:        {} ({})", collected.files.len(), human_size(collected.files.iter().map(|f| f.size).sum()));
    for s in collected.skipped.iter().take(8) { println!("  Skipped:      {s}"); }
    if collected.skipped.len() > 8 { println!("  Skipped:      ... and {} more", collected.skipped.len() - 8); }
    if let Some(d) = &detection {
        if opts.language.is_some() { println!("  Detection:    {}", d.reason); }
    }
    println!();

    // [2/5] Prepare
    println!("[2/5] Preparing source...");
    let build_id = new_build_id();
    let branch = format!("compiler-builds/{build_id}");
    let artifact_name = format!("compiler-build-{build_id}");
    let mut source_manifest = String::new();
    for f in &collected.files {
        let bytes = std::fs::read(&f.abs).with_context(|| format!("reading {}", f.rel))?;
        source_manifest.push_str(&format!("{}  {}\n", sha256_hex(&bytes), f.rel));
    }
    let source_digest = sha256_hex(source_manifest.as_bytes());
    println!("  Build ID:     {build_id}");
    println!("  Source hash:  {} ({} files, SHA-256 per file)", &source_digest[..16], collected.files.len());
    println!();

    let output_dir = resolve_output(opts.output.as_deref().unwrap_or(&cfg.output_dir));
    let mut state = State::load();
    let new_state = |status: &str| BuildState {
        build_id: build_id.clone(),
        repository: gh.repo.clone(),
        branch: branch.clone(),
        language: adapter.id().to_string(),
        build_system: build_system.clone(),
        profile: profile.clone(),
        target: opts.target.clone(),
        runner: Some(runner.clone()),
        artifact_name: artifact_name.clone(),
        project_name: name.clone(),
        status: status.into(),
        output_dir: output_dir.display().to_string(),
        created_at: now_rfc3339(),
        ..Default::default()
    };
    state.last_build = Some(new_state("uploading"));
    state.save()?;

    // [3/5] Upload + dispatch
    println!("[3/5] Uploading project...");
    let up = uploader::upload(&gh, &collected.files, &branch, &build_id)?;
    println!("  Repository:   {} (orphan tree, no history uploaded)", gh.repo);
    println!("  Files sent:   {} blobs + {} infra files", up.blob_count, up.reused_infra);
    let inputs = json!({
        "build_id": build_id,
        "language": adapter.id(),
        "profile": profile,
        "target": opts.target.clone().unwrap_or_default(),
        "runner": runner.clone(),
        "extra_args": opts.extra_args.join("\n"),
        "project_name": name,
    });
    if let Err(e) = uploader::dispatch(&gh, &cfg, &branch, &inputs) {
        if !cfg.keep_remote_branch { let _ = gh.delete_branch(&branch); }
        return Err(e);
    }
    println!();

    // [4/5] Compile remotely
    println!("[4/5] Compiling remotely...");
    let started = Instant::now();
    println!("  Waiting for the workflow run to be queued...");
    let mut run_id: Option<u64> = None;
    while started.elapsed() < Duration::from_secs(240) {
        match gh.find_run(&branch, &build_id) {
            Ok(Some(run)) => { run_id = run.get("id").and_then(|i| i.as_u64()); if run_id.is_some() { break; } }
            Ok(None) => {}
            Err(e) => eprintln!("  warning: {e}"),
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    let Some(run_id) = run_id else {
        if !cfg.keep_remote_branch { let _ = gh.delete_branch(&branch); }
        bail!("the workflow run did not appear within 240s. Check that Actions is enabled on https://github.com/{}/actions and that {} defines workflow_dispatch.", gh.repo, cfg.workflow);
    };
    let run_url = format!("https://github.com/{}/actions/runs/{run_id}", gh.repo);
    let mut bstate = new_state("in_progress");
    bstate.run_id = Some(run_id);
    bstate.run_url = Some(run_url.clone());
    state.last_build = Some(bstate.clone());
    state.save()?;
    println!("  Run:          {run_url}");

    let deadline = started + Duration::from_secs(cfg.timeout_secs);
    let mut conclusion = String::new();
    let mut last_status = String::new();
    let mut transient_errors = 0u32;
    loop {
        if Instant::now() > deadline {
            if !cfg.keep_remote_branch { let _ = gh.delete_branch(&branch); }
            bail!("timed out after {}s waiting for {run_url}", cfg.timeout_secs);
        }
        match gh.run(run_id) {
            Ok(v) => {
                transient_errors = 0;
                let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("unknown").to_string();
                let conc = v.get("conclusion").and_then(|s| s.as_str()).unwrap_or("").to_string();
                if status != last_status {
                    println!("  Status:       {status} [{}s]", started.elapsed().as_secs());
                    last_status = status.clone();
                }
                if status == "completed" { conclusion = conc; break; }
            }
            Err(e) => {
                transient_errors += 1;
                if transient_errors >= 10 {
                    if !cfg.keep_remote_branch { let _ = gh.delete_branch(&branch); }
                    bail!("lost contact with GitHub: {e}");
                }
            }
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    println!("  Conclusion:   {conclusion} ({}s)", started.elapsed().as_secs());

    // Logs are always saved locally; shown in full on failure.
    let logs = fetch_logs(&gh.repo, run_id, conclusion != "success");
    let log_dir = state_dir().join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let log_path = log_dir.join(format!("{build_id}.log"));
    if let Ok(text) = &logs { let _ = std::fs::write(&log_path, text); }

    if conclusion != "success" {
        bstate.status = "completed".into();
        bstate.conclusion = Some(conclusion.clone());
        state.last_build = Some(bstate.clone());
        state.save()?;
        if let Ok(text) = &logs { print_log_tail(text, 250); }
        if !cfg.keep_remote_branch { let _ = gh.delete_branch(&branch); }
        eprintln!("\nBUILD FAILED");
        eprintln!("Run:    {run_url}");
        eprintln!("Logs:   {}", log_path.display());
        bail!("remote build finished with conclusion `{conclusion}`");
    }
    println!();

    // [5/5] Download + verify
    println!("[5/5] Downloading artifacts...");
    let tmp = state_dir().join("downloads").join(&build_id);
    let downloaded = downloader::download_artifact(&gh.repo, run_id, &artifact_name, &tmp);
    let imported = match downloaded {
        Err(e) => Err(e),
        Ok(()) => match downloader::verify_manifest(&tmp) {
            Err(e) => Err(e),
            Ok(files) => {
                println!("  Artifact:     {artifact_name}");
                println!("  SHA-256:      verified {} file(s) against MANIFEST.sha256", files.len());
                downloader::import_verified(&tmp, &files, &output_dir)
            }
        },
    };
    let _ = std::fs::remove_dir_all(&tmp);
    if !cfg.keep_remote_branch { let _ = gh.delete_branch(&branch); }

    match imported {
        Ok(res) => {
            bstate.status = "completed".into();
            bstate.conclusion = Some("success".into());
            bstate.downloaded = true;
            bstate.files = res.files.clone();
            state.last_build = Some(bstate);
            state.save()?;
            println!();
            println!("BUILD SUCCESSFUL");
            println!();
            println!("Artifact: {}", artifact_name);
            println!("Size:     {}", human_size(res.total_bytes));
            println!("Platform: {}{}", opts.target.as_deref().unwrap_or("host"), if runner != "ubuntu-latest" { format!(" ({runner})") } else { String::new() });
            println!("Execution: GitHub Actions");
            println!("Output: {}", res.output_dir.display());
            if !res.files.is_empty() {
                println!("Files:");
                for f in &res.files { println!("  - {}", res.output_dir.join(f).display()); }
            }
            Ok(())
        }
        Err(e) => {
            bstate.status = "completed".into();
            bstate.conclusion = Some("success".into());
            bstate.downloaded = false;
            state.last_build = Some(bstate);
            state.save()?;
            bail!("the build succeeded on GitHub Actions but the artifact could not be verified/imported: {e:#}");
        }
    }
}

pub fn fetch_logs(repo: &str, run_id: u64, failed_only: bool) -> Result<String> {
    let mut cmd = Command::new("gh");
    cmd.args(["run", "view", &run_id.to_string(), "--repo", repo]);
    if failed_only { cmd.arg("--log-failed"); } else { cmd.arg("--log"); }
    let out = cmd.output().context("running gh run view (logs)")?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() && stdout.trim().is_empty() {
        bail!("could not fetch logs: {}", stderr.trim());
    }
    Ok(stdout)
}

fn print_log_tail(text: &str, max_lines: usize) {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    if start > 0 {
        eprintln!("... ({} earlier lines omitted; see saved log file) ...", start);
    }
    for l in &lines[start..] { eprintln!("{l}"); }
}

/// Error wrapper whose Display is printed verbatim by the CLI.
#[derive(Debug)]
pub struct AuthPrint(pub String);
impl std::fmt::Display for AuthPrint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{}", self.0) }
}
impl std::error::Error for AuthPrint {}

#[allow(dead_code)]
fn _unused(_: &GitInfo) {}
