//! Local Git awareness and source collection.
//!
//! The upload is built from the working tree (tracked files as they exist on disk
//! plus untracked, non-ignored files), never from a commit or the Git history.

use anyhow::Result;
use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::utils::glob_match;

#[derive(Debug, Clone, Default)]
pub struct GitInfo {
    pub is_repo: bool,
    pub root: PathBuf,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub modified: Vec<String>,
    pub untracked: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ProjectFile {
    pub rel: String,
    pub abs: PathBuf,
    pub size: u64,
    pub mode: &'static str,
}

#[derive(Debug, Default)]
pub struct Collected {
    pub files: Vec<ProjectFile>,
    pub skipped: Vec<String>,
}

fn run_git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    if !out.status.success() { return None; }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn inspect(path: &Path) -> Result<GitInfo> {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let top = run_git(&abs, &["rev-parse", "--show-toplevel"]).map(|s| PathBuf::from(s.trim()));
    let Some(root) = top else {
        return Ok(GitInfo { is_repo: false, root: abs, ..Default::default() });
    };
    let branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).map(|s| s.trim().to_string());
    let head = run_git(&root, &["rev-parse", "--short", "HEAD"]).map(|s| s.trim().to_string());
    let mut modified = Vec::new();
    let mut untracked = Vec::new();
    if let Some(status) = run_git(&root, &["status", "--porcelain=v1", "-z"]) {
        for entry in status.split('\0') {
            if entry.len() < 4 { continue; }
            let (code, file) = entry.split_at(2);
            let file = file.trim_start_matches(' ').to_string();
            if code.starts_with("??") { untracked.push(file); } else { modified.push(file); }
        }
    }
    Ok(GitInfo { is_repo: true, root, branch, head, modified, untracked })
}

const EXCLUDED_DIRS: &[&str] = &[
    ".git", "target", "node_modules", "dist", "build", "out", ".venv", "venv", "__pycache__",
    ".idea", ".vscode", ".dart_tool", ".gradle", ".next", ".nuxt", ".parcel-cache", ".turbo",
    "zig-cache", ".zig-cache", "zig-out", "compiler-output", ".cache", "obj", "DerivedData",
    ".build", ".swiftpm", "coverage", ".pytest_cache", ".mypy_cache", ".tox", ".terraform",
    ".svelte-kit", ".angular", ".expo", ".serverless", ".parcel", ".docusaurus", "tmp", "temp",
];

const SENSITIVE_NAMES: &[&str] = &[
    ".env", ".npmrc", ".pypirc", ".netrc", ".git-credentials", ".htpasswd", "id_rsa", "id_dsa",
    "id_ecdsa", "id_ed25519", "credentials.json", "secrets.json", "secrets.yaml", "secrets.yml",
    ".envrc",
];
const SENSITIVE_EXTS: &[&str] = &["pem", "key", "p12", "pfx", "jks", "keystore", "kdbx", "ppk", "asc", "gpg"];
const SENSITIVE_PATTERNS: &[&str] = &[
    ".env.*", "*.env", "*.pem", "*.key", "*.p12", "*.pfx", "*.jks", "*.keystore", "id_rsa*", "id_ed25519*",
    "id_dsa*", "id_ecdsa*", "*credentials*", "*secret*.json", "*secret*.yaml", "*secret*.yml", "*secret*.toml",
    "*.token", ".ssh/**", "**/.ssh/**", ".aws/**", "**/.aws/**", ".gnupg/**", "**/.gnupg/**",
    ".netrc", ".npmrc", "*.kdbx", "*.ppk", ".env", ".env.*",
];

pub fn is_sensitive(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if SENSITIVE_NAMES.contains(&name) { return true; }
    if let Some((_, ext)) = name.rsplit_once('.') {
        if SENSITIVE_EXTS.contains(&ext.to_ascii_lowercase().as_str()) && !name.starts_with(".git") { return true; }
    }
    SENSITIVE_PATTERNS.iter().any(|p| glob_match(p, rel) || (!p.contains('/') && glob_match(p, name)))
}

fn is_excluded_dir(name: &str) -> bool { EXCLUDED_DIRS.contains(&name) }

/// Collect the files that make up the project package.
pub fn collect_files(root: &Path, is_git: bool, extra_excludes: &[String], max_file_bytes: u64) -> Result<Collected> {
    let mut rels: Vec<String> = Vec::new();
    let mut tracked: HashSet<String> = HashSet::new();
    if is_git {
        if let Some(out) = run_git(root, &["ls-files", "-z"]) {
            for p in out.split('\0').filter(|s| !s.is_empty()) { tracked.insert(p.to_string()); }
        }
        if let Some(out) = run_git(root, &["ls-files", "-z", "-c", "-o", "--exclude-standard"]) {
            for p in out.split('\0').filter(|s| !s.is_empty()) { rels.push(p.to_string()); }
        }
    } else {
        let mut stack = vec![PathBuf::new()];
        while let Some(rel_dir) = stack.pop() {
            let dir = root.join(&rel_dir);
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let rel = if rel_dir.as_os_str().is_empty() { name.clone() } else { format!("{}/{}", rel_dir.to_string_lossy(), name) };
                let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
                if meta.file_type().is_symlink() { continue; }
                if meta.is_dir() {
                    if is_excluded_dir(&name) || SENSITIVE_NAMES.contains(&name.as_str()) { continue; }
                    stack.push(PathBuf::from(rel));
                } else if meta.is_file() {
                    rels.push(rel);
                }
            }
        }
    }
    rels.sort();
    rels.dedup();

    let mut out = Collected::default();
    let mut seen = HashSet::new();
    for rel in rels {
        if !seen.insert(rel.clone()) { continue; }
        let abs = root.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&abs) else { continue }; // deleted in working tree
        if !meta.is_file() { continue; } // skip symlinks, submodules, dirs
        if rel.split('/').any(|c| c == ".git") { continue; }
        let excluded_glob = extra_excludes.iter().any(|p| glob_match(p, &rel) || rel == *p || rel.starts_with(&format!("{p}/")));
        if excluded_glob { continue; }
        // Tracked files are always included (so source in e.g. `src/bin/` or `build/` survives);
        // dependency/build directories are only pruned for untracked or non-Git files.
        let is_dependency_dir = !tracked.contains(&rel);
        if is_dependency_dir {
            let lower = rel.to_ascii_lowercase();
            let excluded_dir = rel.split('/').rev().skip(1).any(|c| is_excluded_dir(c));
            if excluded_dir || lower.starts_with("compiler-output/") { continue; }
        }
        if is_sensitive(&rel) { out.skipped.push(format!("{rel} (sensitive)")); continue; }
        if meta.len() > max_file_bytes { out.skipped.push(format!("{rel} (too large: {} bytes)", meta.len())); continue; }
        let mode = if meta.permissions().mode() & 0o111 != 0 { "100755" } else { "100644" };
        out.files.push(ProjectFile { rel, abs, size: meta.len(), mode });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_files_are_blocked() {
        for f in [".env", "config/.env", ".env.local", "keys/server.pem", "id_rsa", ".ssh/id_ed25519", "certs/client.p12", ".npmrc", "secrets.json", "db.keystore"] {
            assert!(is_sensitive(f), "{f} should be blocked");
        }
        for f in ["src/main.rs", "Cargo.toml", "README.md", "environment.ts", "keyboard.go", ".gitignore", "package.json"] {
            assert!(!is_sensitive(f), "{f} should be allowed");
        }
    }

    #[test]
    fn non_git_collection_respects_exclusions() {
        let dir = std::env::temp_dir().join(format!("compiler-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("src/main.c"), "int main(){return 0;}").unwrap();
        std::fs::write(dir.join("target/junk"), "x").unwrap();
        std::fs::write(dir.join("node_modules/x/a.js"), "x").unwrap();
        std::fs::write(dir.join(".env"), "SECRET=1").unwrap();
        std::fs::write(dir.join("keep.log"), "x").unwrap();
        let c = collect_files(&dir, false, &["*.log".into()], 1024).unwrap();
        let names: Vec<_> = c.files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(names, vec!["src/main.c"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
