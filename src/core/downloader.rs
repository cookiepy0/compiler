//! Downloads the build artifact and verifies its integrity (SHA-256 manifest).

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::utils::{is_safe_relative_path, sha256_hex};

pub struct DownloadResult {
    pub output_dir: PathBuf,
    pub files: Vec<String>,
    pub total_bytes: u64,
}

/// Download + extract an artifact using the existing `gh` session.
pub fn download_artifact(repo: &str, run_id: u64, artifact: &str, dest: &Path) -> Result<()> {
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest)?;
    let out = Command::new("gh")
        .args(["run", "download", &run_id.to_string(), "--repo", repo, "-n", artifact, "-D"])
        .arg(dest)
        .output()
        .context("running gh run download")?;
    if !out.status.success() {
        bail!("gh run download failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Verify every file listed in MANIFEST.sha256 and make sure nothing outside it exists.
/// Returns the list of verified relative paths.
pub fn verify_manifest(dir: &Path) -> Result<Vec<String>> {
    let manifest = dir.join("MANIFEST.sha256");
    if !manifest.is_file() {
        bail!("artifact is missing MANIFEST.sha256; refusing to import unverified files");
    }
    let content = std::fs::read_to_string(&manifest)?;
    let mut verified = Vec::new();
    for (lineno, line) in content.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() { continue; }
        let Some((hash, path)) = line.split_once("  ").or_else(|| line.split_once(" *")) else {
            bail!("malformed MANIFEST.sha256 at line {}: {}", lineno + 1, line);
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("invalid SHA-256 at line {} of manifest", lineno + 1);
        }
        if !is_safe_relative_path(path) {
            bail!("unsafe path in artifact manifest: `{path}`");
        }
        let full = dir.join(path);
        let meta = std::fs::symlink_metadata(&full).with_context(|| format!("manifest lists missing file `{path}`"))?;
        if !meta.is_file() { bail!("artifact entry `{path}` is not a regular file"); }
        let bytes = std::fs::read(&full)?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(hash) {
            bail!("SHA-256 mismatch for `{path}`: expected {hash}, got {actual}");
        }
        verified.push(path.to_string());
    }

    // Reject any extra file not covered by the manifest (except the manifest itself).
    let mut stack = vec![PathBuf::new()];
    while let Some(rel_dir) = stack.pop() {
        let dirp = dir.join(&rel_dir);
        for entry in std::fs::read_dir(&dirp).with_context(|| format!("reading {}", dirp.display()))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = if rel_dir.as_os_str().is_empty() { name.clone() } else { format!("{}/{name}", rel_dir.to_string_lossy()) };
            let meta = std::fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() { bail!("artifact contains a symlink: `{rel}`"); }
            if meta.is_dir() { stack.push(PathBuf::from(&rel)); continue; }
            if rel == "MANIFEST.sha256" { continue; }
            if !verified.iter().any(|v| v == &rel) { bail!("artifact contains a file not listed in the manifest: `{rel}`"); }
        }
    }
    if verified.is_empty() {
        return Err(anyhow!("artifact contains no build outputs (manifest is empty)"));
    }
    Ok(verified)
}

/// Import a verified artifact into the user output directory.
pub fn import_verified(src: &Path, files: &[String], output_dir: &Path) -> Result<DownloadResult> {
    std::fs::create_dir_all(output_dir).with_context(|| format!("creating {}", output_dir.display()))?;
    let mut total = 0u64;
    for rel in files {
        if !is_safe_relative_path(rel) { bail!("refusing unsafe artifact path `{rel}`"); }
        let from = src.join(rel);
        let to = output_dir.join(rel);
        if let Some(parent) = to.parent() { std::fs::create_dir_all(parent)?; }
        std::fs::copy(&from, &to).with_context(|| format!("copying {rel} to {}", to.display()))?;
        total += std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0);
    }
    Ok(DownloadResult { output_dir: output_dir.to_path_buf(), files: files.to_vec(), total_bytes: total })
}
