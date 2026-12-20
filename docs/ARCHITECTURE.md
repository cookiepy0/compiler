# Architecture

```text
compiler CLI (Rust, local)                     GitHub (remote infrastructure)
┌──────────────────────────────┐               ┌─────────────────────────────────────┐
│ cli/        argument parsing │               │ compiler.yml (workflow_dispatch)    │
│ core/detector via adapters/  │  gh api       │   └─ reusable-build.yml (workflow_call)
│ core/git.rs working tree     │ ────────────► │        ├─ validate inputs           │
│ core/uploader.rs orphan tree │               │        ├─ checkout project          │
│ core/github.rs gh api calls  │               │        ├─ setup.sh <language>       │
│ core/builder.rs orchestration│               │        ├─ actions/cache (per lang)  │
│ core/downloader.rs verify    │ ◄──────────── │        ├─ .github/scripts/build-*.sh│
│ core/config.rs / state.rs    │ gh run download│        └─ upload-artifact          │
└──────────────────────────────┘               └─────────────────────────────────────┘
```

## Why Git trees instead of commits to your repository

The CLI creates blobs, a tree and a parentless commit in the **infrastructure** repository through the
GitHub API, points a temporary ref (`compiler-builds/<build-id>`) at it, and dispatches the workflow on
that ref. Consequences:

- The local project does not need to be a Git repository, and nothing is pushed to the user's repo.
- Uncommitted and untracked files are included exactly as they exist on disk.
- No history is uploaded: the commit has no parents.
- `.github/` entries are always taken from the infrastructure repository's default branch, so a project
  cannot replace the workflow or inject build scripts.
- The temporary branch is deleted after the run (unless `keep_remote_branch` is enabled).

## Upload selection

For Git repositories: `git ls-files -c -o --exclude-standard` (tracked files as they exist on disk plus
untracked non-ignored files). Deleted files are skipped. Symlinks and submodules are skipped.

For plain directories: a recursive walk skipping build/dependency directories (`.git`, `target`,
`node_modules`, `dist`, `build`, `.venv`, `vendor`-adjacent outputs, etc.).

Both paths apply:

- `.gitignore` (through Git) and `extra_excludes` globs.
- A sensitive-file deny list (`.env*`, `*.pem`, `*.key`, `id_rsa*`, `.npmrc`, `.netrc`, keystores,
  credential/secret JSON/YAML/TOML files, `.ssh/`, `.aws/`, `.gnupg/`, ...).
- A per-file size limit (`max_file_bytes`).

## Integrity and security

- Artifacts are built with a `MANIFEST.sha256` generated inside the runner from the actual output files.
- The CLI refuses artifacts without a manifest, malformed hashes, absolute paths, `..` segments,
  symlinks and files not listed in the manifest. It verifies every hash before copying.
- Workflow permissions are `contents: read`; checkout uses `persist-credentials: false`.
- No secrets are passed to the reusable workflow or to build steps. The project is untrusted input.
- The CLI never reads the GitHub token: all API calls shell out to `gh`, so credentials stay in the
  GitHub CLI keyring/config and are never printed or copied.

## State and configuration

- `~/.config/compiler/config.json` - user configuration (see README).
- `~/.local/state/compiler/state.json` - last build (run id, branch, artifact, output files).
- `~/.local/state/compiler/logs/<build-id>.log` - saved logs.
- `~/.local/state/compiler/downloads/<build-id>/` - temporary download/verification directory.

## Failure semantics

- Detection failure -> explicit error, no upload.
- Upload/dispatch failure -> remote branch removed, build marked failed.
- Workflow conclusion != success -> failed-step logs are printed and saved, CLI exits non-zero.
- Artifact missing/unverifiable -> build reported as successful remotely but the CLI exits non-zero and
  does not import unverified files.

## Extending

1. Add `src/adapters/<id>.rs` implementing `Adapter` (id, display name, tools, markers, detection).
2. Register it in `src/adapters/mod.rs`.
3. Add `.github/scripts/build-<id>.sh` using `common.sh` (`collect`, `copy_executables`, `finish`).
4. Add a toolchain setup branch in `.github/scripts/setup.sh` and, optionally, a cache step in
   `reusable-build.yml`.
5. Add a fixture under `tests/fixtures/` and document the language in the README table.

The CLI core and workflow dispatch logic do not change.
