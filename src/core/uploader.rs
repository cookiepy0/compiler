//! Packages the working tree into an orphan Git tree in the infrastructure repo
//! (no parent commit, no history) and dispatches the build workflow.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::config::Config;
use super::git::ProjectFile;
use super::github::GitHub;
use crate::utils::base64_encode;

const INFRA_PREFIX: &str = ".github/";

pub struct UploadResult {
    pub commit: String,
    pub blob_count: usize,
    pub reused_infra: usize,
}

pub fn upload(
    gh: &GitHub,
    files: &[ProjectFile],
    branch: &str,
    build_id: &str,
) -> Result<UploadResult> {
    let base = gh.branch_head(&gh.default_branch)
        .with_context(|| format!("the infrastructure repository {} needs a `{}` branch with .github/workflows", gh.repo, gh.default_branch))?;
    let base_tree = gh.tree_recursive(&base)?;

    // Reuse the trusted workflow/script files from the default branch, never from the project.
    let mut entries: Vec<Value> = base_tree
        .iter()
        .filter(|e| {
            let p = e.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let t = e.get("type").and_then(|t| t.as_str()).unwrap_or("");
            p.starts_with(INFRA_PREFIX) && (t == "blob" || t == "commit")
        })
        .map(|e| {
            let mode = match e.get("mode").and_then(|m| m.as_str()) { Some("100755") => "100755", _ => "100644" };
            json!({"path": e["path"], "mode": mode, "type": "blob", "sha": e["sha"]})
        })
        .collect();
    let reused_infra = entries.len();

    // Project files can never override .github/ (workflows are always the infra ones).
    let project_files: Vec<&ProjectFile> = files.iter().filter(|f| !f.rel.starts_with(INFRA_PREFIX)).collect();
    if project_files.is_empty() { bail!("no files to upload after exclusions"); }

    // Upload blobs in small parallel batches (each worker only spawns `gh api`).
    let mut blobs: Vec<(String, &'static str, String)> = Vec::with_capacity(project_files.len());
    for chunk in project_files.chunks(8) {
        let results: Vec<Result<(String, &'static str, String)>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|f| {
                    scope.spawn(move || -> Result<(String, &'static str, String)> {
                        let bytes = std::fs::read(&f.abs).with_context(|| format!("reading {}", f.rel))?;
                        let sha = gh.create_blob(&base64_encode(&bytes)).with_context(|| format!("uploading blob for {}", f.rel))?;
                        Ok((f.rel.clone(), f.mode, sha))
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("upload worker panicked")))).collect()
        });
        for r in results { blobs.push(r?); }
    }
    for (rel, mode, sha) in &blobs {
        entries.push(json!({"path": rel, "mode": mode, "type": "blob", "sha": sha}));
    }
    let blob_count = blobs.len();

    let tree = gh.create_tree(&entries).context("creating remote tree")?;
    let commit = gh.create_commit(&format!("compiler-lite build {build_id}"), &tree).context("creating remote commit")?;
    gh.create_branch(branch, &commit).context("creating remote build branch")?;
    Ok(UploadResult { commit, blob_count, reused_infra })
}

pub fn dispatch(gh: &GitHub, cfg: &Config, branch: &str, inputs: &Value) -> Result<()> {
    gh.dispatch(&cfg.workflow, branch, inputs)
        .with_context(|| format!("dispatching {} on {}", cfg.workflow, gh.repo))
}
