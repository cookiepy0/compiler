#!/usr/bin/env bash
# Shared helpers for Compiler Lite remote build scripts.
# Runs inside an isolated, ephemeral GitHub Actions runner.
set -euo pipefail

: "${PROFILE:=debug}"
: "${TARGET:=}"
: "${EXTRA_ARGS:=}"
: "${COMPILER_DIST:?COMPILER_DIST is not set}"
: "${GITHUB_WORKSPACE:?GITHUB_WORKSPACE is not set}"

DIST="$COMPILER_DIST"
OUT_DIR="${TMPDIR:-/tmp}/compiler-build-out"
STAGE="${TMPDIR:-/tmp}/compiler-build-stage"
mkdir -p "$DIST" "$OUT_DIR" "$STAGE"
export COMPILER_LITE_REMOTE=1

# EXTRA holds one argument per line (the CLI sends a newline-separated list).
EXTRA=()
while IFS= read -r line; do
  [ -n "$line" ] && EXTRA+=("$line")
done <<< "$EXTRA_ARGS"

# extra_has <substring>: true when any extra argument contains the substring.
extra_has() {
  local needle="$1" a
  for a in ${EXTRA[@]+"${EXTRA[@]}"}; do
    case "$a" in *"$needle"*) return 0 ;; esac
  done
  return 1
}

# emit_extra_prefix <prefix>: print extra arguments starting with prefix.
extra_values_with_prefix() {
  local prefix="$1" a
  for a in ${EXTRA[@]+"${EXTRA[@]}"}; do
    case "$a" in "$prefix"*) echo "${a#"$prefix"}" ;; esac
  done
}

# collect <src> [dest_rel]: copy a file or directory to the artifact staging area.
collect() {
  local src="$1" dest="${2:-}"
  if [ -f "$src" ]; then
    mkdir -p "$DIST/$(dirname "$dest")"
    cp -f "$src" "$DIST/$dest"
  elif [ -d "$src" ]; then
    mkdir -p "$STAGE/$(dirname "${dest:-x}")"
    cp -a "$src" "$STAGE/$dest"
    mkdir -p "$DIST/$(dirname "$dest")"
    cp -a "$STAGE/$dest" "$DIST/$dest"
    rm -rf "$STAGE/$dest"
  else
    echo "ERROR: cannot collect missing path: $src" >&2
    return 1
  fi
}

# copy_executables <dir> [maxdepth]: copy regular executable files found under dir.
copy_executables() {
  local dir="$1" depth="${2:-2}"
  [ -d "$dir" ] || return 0
  while IFS= read -r -d '' f; do
    local rel="${f#"$dir"/}"
    [ -n "$rel" ] || continue
    case "$f" in
      *.so|*.so.*|*.a|*.o|*.d|*.rlib|*.rmeta|*.dylib|*.dll|*.pdb|*.exp) continue ;;
    esac
    collect "$f" "$rel"
  done < <(find "$dir" -maxdepth "$depth" -type f -perm -u+x -print0 2>/dev/null)
}

# finish: generate MANIFEST.sha256 (sorted, relative paths) and fail if empty.
finish() {
  local tmp="$STAGE/MANIFEST.sha256"
  : > "$tmp"
  (
    cd "$DIST"
    find . -type f ! -name MANIFEST.sha256 -print0 | sort -z | while IFS= read -r -d '' f; do
      rel="${f#./}"
      sha256sum "$rel"
    done
  ) > "$tmp"
  mv -f "$tmp" "$DIST/MANIFEST.sha256"
  if [ ! -s "$DIST/MANIFEST.sha256" ]; then
    echo "ERROR: the build produced no artifact files" >&2
    exit 1
  fi
  echo "Artifacts:"
  cat "$DIST/MANIFEST.sha256"
}

# tar_workspace <name>: package the working tree (excluding VCS and infra) into DIST.
tar_workspace() {
  local name="$1"
  tar -C "$GITHUB_WORKSPACE" \
    --exclude='./.git' --exclude='./.github' --exclude='./compiler-output*' \
    -czf "$DIST/$name" .
}

echo "==> Compiler Lite remote build: profile=$PROFILE target=${TARGET:-host} dist=$DIST"
