//! GitHub integration built on the existing GitHub CLI session.
//!
//! Every call shells out to `gh`; the CLI never reads, stores or prints the token.
//! `gh` keeps the session persistent between invocations.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::fmt;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Returned when `gh` is missing or not authenticated.
#[derive(Debug)]
pub struct AuthRequired(pub String);
impl fmt::Display for AuthRequired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{}", self.0) }
}
impl std::error::Error for AuthRequired {}

pub struct GitHub {
    pub login: String,
    pub repo: String,
    pub default_branch: String,
}

impl GitHub {
    pub fn connect(repo_template: &str) -> Result<Self> {
        // 1. gh must be installed.
        if Command::new("gh").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
            return Err(AuthRequired("GitHub CLI (`gh`) is not installed or not in PATH. Install it from https://cli.github.com/".into()).into());
        }
        // 2. Session must be valid (persisted by gh itself between executions).
        if !auth_status_ok() {
            return Err(AuthRequired("not logged in".into()).into());
        }
        // 3. Identify the authenticated user.
        let login = gh_text(&["api", "user", "--jq", ".login"]).unwrap_or_default();
        if login.trim().is_empty() {
            return Err(AuthRequired("could not identify gh user".into()).into());
        }
        let login = login.trim().to_string();
        let repo = repo_template.replace("{user}", &login);
        let info = api("GET", &format!("repos/{repo}"), None);
        let v = match info {
            Ok(v) => v,
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("404") || msg.contains("Not Found") {
                    bail!("Infrastructure repository `{repo}` was not found or is not accessible with the current gh account ({login}).\nCreate it with: gh repo create {repo} --public\nOr select another one with: compiler config set repository OWNER/REPO");
                }
                return Err(e);
            }
        };
        if v.pointer("/permissions/push").and_then(|p| p.as_bool()) == Some(false) {
            bail!("GitHub reports no push permission on {repo}. The `repo` scope is required (run `gh auth refresh -s repo`).");
        }
        let default_branch = v.get("default_branch").and_then(|b| b.as_str()).unwrap_or("main").to_string();
        Ok(Self { login, repo, default_branch })
    }

    pub fn get(&self, path: &str) -> Result<Value> { api("GET", path, None) }
    pub fn post(&self, path: &str, body: &Value) -> Result<Value> { api("POST", path, Some(body)) }

    pub fn branch_head(&self, branch: &str) -> Result<String> {
        let v = self.get(&format!("repos/{}/git/ref/heads/{branch}", self.repo))
            .with_context(|| format!("resolving branch `{branch}` of {}", self.repo))?;
        v.pointer("/object/sha").and_then(|s| s.as_str()).map(str::to_string).ok_or_else(|| anyhow!("no sha for {branch}"))
    }

    pub fn create_blob(&self, content_b64: &str) -> Result<String> {
        let v = self.post(&format!("repos/{}/git/blobs", self.repo), &json!({"content": content_b64, "encoding": "base64"}))?;
        v.get("sha").and_then(|s| s.as_str()).map(str::to_string).ok_or_else(|| anyhow!("blob without sha"))
    }

    pub fn create_tree(&self, entries: &[Value]) -> Result<String> {
        let v = self.post(&format!("repos/{}/git/trees", self.repo), &json!({"tree": entries}))?;
        v.get("sha").and_then(|s| s.as_str()).map(str::to_string).ok_or_else(|| anyhow!("tree without sha"))
    }

    pub fn create_commit(&self, message: &str, tree: &str) -> Result<String> {
        let v = self.post(&format!("repos/{}/git/commits", self.repo), &json!({"message": message, "tree": tree, "parents": []}))?;
        v.get("sha").and_then(|s| s.as_str()).map(str::to_string).ok_or_else(|| anyhow!("commit without sha"))
    }

    pub fn create_branch(&self, branch: &str, sha: &str) -> Result<()> {
        self.post(&format!("repos/{}/git/refs", self.repo), &json!({"ref": format!("refs/heads/{branch}"), "sha": sha}))?;
        Ok(())
    }

    pub fn delete_branch(&self, branch: &str) -> Result<()> {
        api("DELETE", &format!("repos/{}/git/refs/heads/{branch}", self.repo), None).map(|_| ())
    }

    pub fn dispatch(&self, workflow: &str, git_ref: &str, inputs: &Value) -> Result<()> {
        self.post(&format!("repos/{}/actions/workflows/{workflow}/dispatches", self.repo), &json!({"ref": git_ref, "inputs": inputs}))?;
        Ok(())
    }

    pub fn run(&self, run_id: u64) -> Result<Value> {
        self.get(&format!("repos/{}/actions/runs/{run_id}", self.repo))
    }

    /// Find the workflow_dispatch run created for `branch` / `build_id`.
    pub fn find_run(&self, branch: &str, build_id: &str) -> Result<Option<Value>> {
        let v = self.get(&format!("repos/{}/actions/runs?event=workflow_dispatch&branch={branch}&per_page=30", self.repo))?;
        let runs = v.get("workflow_runs").and_then(|r| r.as_array()).cloned().unwrap_or_default();
        Ok(runs.into_iter().find(|r| {
            // Queued runs may not have their display title populated yet, so match the
            // temporary branch first and fall back to the title/name.
            let head = r.get("head_branch").and_then(|t| t.as_str()).unwrap_or("");
            let title = r.get("display_title").and_then(|t| t.as_str()).unwrap_or("");
            let name = r.get("name").and_then(|t| t.as_str()).unwrap_or("");
            head == branch || title.contains(build_id) || name.contains(build_id)
        }))
    }

    /// Fetch a branch tree, recursively.
    pub fn tree_recursive(&self, sha: &str) -> Result<Vec<Value>> {
        let v = self.get(&format!("repos/{}/git/trees/{sha}?recursive=1", self.repo))?;
        if v.get("truncated").and_then(|t| t.as_bool()) == Some(true) {
            bail!("remote tree is truncated; cannot reuse infrastructure files");
        }
        Ok(v.get("tree").and_then(|t| t.as_array()).cloned().unwrap_or_default())
    }

    /// Best effort: enable Actions and keep default workflow permissions read-only.
    pub fn ensure_actions_settings(&self) {
        let _ = api("PUT", &format!("repos/{}/actions/permissions", self.repo), Some(&json!({"enabled": true, "allowed_actions": "all"})));
        let _ = api("PUT", &format!("repos/{}/actions/permissions/workflow", self.repo), Some(&json!({"default_workflow_permissions": "read", "can_approve_pull_request_reviews": false})));
    }
}

/// Run `gh auth status` with a bounded wait so a locked keyring or hung credential
/// helper cannot make the CLI hang forever.
fn auth_status_ok() -> bool {
    let mut child = match Command::new("gh")
        .args(["auth", "status"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if started.elapsed() > Duration::from_secs(20) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn gh_text(args: &[&str]) -> Option<String> {
    let out = Command::new("gh").args(args).output().ok()?;
    if !out.status.success() { return None; }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Perform a GitHub REST call through `gh api`. `path` is relative to api.github.com.
pub fn api(method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    let mut cmd = Command::new("gh");
    cmd.arg("api").args(["--method", method, &format!("/{path}")]);
    if method != "GET" {
        cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    match body {
        Some(b) => {
            cmd.args(["--input", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut child = cmd.spawn().context("running gh api")?;
            {
                let stdin = child.stdin.as_mut().ok_or_else(|| anyhow!("gh stdin unavailable"))?;
                stdin.write_all(serde_json::to_string(b)?.as_bytes())?;
            }
            let out = child.wait_with_output().context("waiting for gh api")?;
            finish_api(method, path, out)
        }
        None => {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            let out = cmd.output().context("running gh api")?;
            finish_api(method, path, out)
        }
    }
}

fn finish_api(method: &str, path: &str, out: std::process::Output) -> Result<Value> {
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        if stderr.to_ascii_lowercase().contains("unauthorized") || stderr.contains("HTTP 401") {
            return Err(AuthRequired("token rejected by GitHub; run `gh auth login`".into()).into());
        }
        let msg = serde_json::from_str::<Value>(&stdout).ok().and_then(|v| v.pointer("/message").and_then(|m| m.as_str()).map(str::to_string))
            .unwrap_or_else(|| stderr.trim().chars().take(400).collect());
        bail!("GitHub API {method} {path} failed: {msg}");
    }
    if stdout.trim().is_empty() { return Ok(Value::Null); }
    serde_json::from_str(&stdout).with_context(|| format!("decoding response of {method} {path}"))
}
