use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("COMPILER_CONFIG_DIR") { return PathBuf::from(d); }
    home_dir().join(".config/compiler")
}

pub fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("COMPILER_STATE_DIR") { return PathBuf::from(d); }
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".local/state")).join("compiler")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Remote infrastructure repository. `{user}` is replaced by the `gh` login.
    /// `None` means `<gh-user>/compiler`.
    pub repository: Option<String>,
    /// Local directory where downloaded artifacts are extracted.
    pub output_dir: String,
    /// Workflow file (relative to .github/workflows) dispatched on the remote repo.
    pub workflow: String,
    /// Extra glob patterns (relative to the project root) excluded from uploads.
    pub extra_excludes: Vec<String>,
    /// Keep remote build branches after the build finishes (for debugging).
    pub keep_remote_branch: bool,
    /// Timeout for a remote build, in seconds.
    pub timeout_secs: u64,
    /// Maximum individual source file size uploaded (bytes).
    pub max_file_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repository: None,
            output_dir: "./compiler-output".into(),
            workflow: "compiler.yml".into(),
            extra_excludes: Vec::new(),
            keep_remote_branch: false,
            timeout_secs: 1800,
            max_file_bytes: 25 * 1024 * 1024,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf { config_dir().join("config.json") }

    pub fn load() -> Result<Self> {
        let p = Self::path();
        if !p.exists() { return Ok(Self::default()); }
        let raw = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", p.display()))
    }

    pub fn save(&self) -> Result<()> {
        let p = Self::path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Resolve the infrastructure repository for the authenticated login.
    pub fn repository_for(&self, login: &str) -> String {
        match &self.repository {
            Some(r) if !r.trim().is_empty() => r.replace("{user}", login),
            _ => format!("{login}/compiler"),
        }
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<()> {
        match key {
            "repository" => {
                let v = value.trim();
                if v.is_empty() || v == "default" { self.repository = None; }
                else if !v.contains('/') { bail!("repository must look like OWNER/REPO (or `default`)") }
                else { self.repository = Some(v.trim_end_matches(".git").to_string()); }
            }
            "output_dir" => {
                if value.trim().is_empty() { bail!("output_dir cannot be empty") }
                self.output_dir = value.to_string();
            }
            "workflow" => {
                if value.trim().is_empty() || value.contains('/') || value.contains("..") { bail!("workflow must be a file name inside .github/workflows") }
                self.workflow = value.to_string();
            }
            "extra_excludes" => {
                self.extra_excludes = value.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
            "keep_remote_branch" => self.keep_remote_branch = parse_bool(value)?,
            "timeout_secs" => self.timeout_secs = parse_u64(value, 30, 6 * 3600)?,
            "max_file_bytes" => self.max_file_bytes = parse_u64(value, 1024, 100 * 1024 * 1024)?,
            other => bail!("unknown config key `{other}`. Keys: repository, output_dir, workflow, extra_excludes, keep_remote_branch, timeout_secs, max_file_bytes"),
        }
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<String> {
        Ok(match key {
            "repository" => self.repository.clone().unwrap_or_else(|| "(default) <gh-user>/compiler".into()),
            "output_dir" => self.output_dir.clone(),
            "workflow" => self.workflow.clone(),
            "extra_excludes" => self.extra_excludes.join(", "),
            "keep_remote_branch" => self.keep_remote_branch.to_string(),
            "timeout_secs" => self.timeout_secs.to_string(),
            "max_file_bytes" => self.max_file_bytes.to_string(),
            other => bail!("unknown config key `{other}`"),
        })
    }
}

fn parse_bool(v: &str) -> Result<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => bail!("expected true or false, got `{v}`"),
    }
}

fn parse_u64(v: &str, min: u64, max: u64) -> Result<u64> {
    let n: u64 = v.parse().with_context(|| format!("expected an integer, got `{v}`"))?;
    if n < min || n > max { bail!("value must be between {min} and {max}") }
    Ok(n)
}
