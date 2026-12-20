#!/usr/bin/env bash
# Go adapter: go build for every main package, outputs named binaries into dist/bin.
# Cross-compilation: --target accepts GOOS/GOARCH (linux/arm64), GOOS-GOARCH (linux-arm64)
# or a common Rust-style triple (aarch64-unknown-linux-gnu).
source .github/scripts/common.sh

if [ -n "$TARGET" ]; then
  case "$TARGET" in
    linux/amd64|linux-x86_64|linux/arm64|linux-aarch64|windows/amd64|windows/arm64|darwin/amd64|darwin/arm64) ;;
    *unknown-linux-gnu)
      arch="${TARGET%%-*}"
      case "$arch" in
        x86_64) GOOS=linux; GOARCH=amd64 ;;
        aarch64) GOOS=linux; GOARCH=arm64 ;;
        armv7*) GOOS=linux; GOARCH=arm ;;
        *) echo "ERROR: unsupported Go target triple: $TARGET" >&2; exit 1 ;;
      esac
      export GOOS GOARCH
      ;;
    *-*)
      export GOOS="${TARGET%%-*}"; export GOARCH="${TARGET#*-}"
      ;;
    *)
      echo "ERROR: unsupported Go target '$TARGET'. Use GOOS/GOARCH (e.g. linux/arm64)." >&2; exit 1
      ;;
  esac
  if [ -z "${GOOS:-}" ]; then export GOOS="${TARGET%%/*}"; export GOARCH="${TARGET#*/}"; fi
  echo "==> cross-compiling for $GOOS/$GOARCH"
fi

mkdir -p "$STAGE/bin"
ARGS=(build -trimpath -ldflags="-s -w" -o "$STAGE/bin/")
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ go ${ARGS[*]} ./..."
go build "${ARGS[@]}" ./...

copy_executables "$STAGE/bin" 1
if [ -n "${GOOS:-}" ] && [ "${GOOS}" != "windows" ]; then
  while IFS= read -r -d '' f; do collect "$f" "bin/$(basename "$f")"; done < <(find "$STAGE/bin" -maxdepth 1 -type f ! -perm -u+x -print0)
fi
if [ "$(find "$STAGE/bin" -type f | wc -l)" -eq 0 ]; then
  echo "ERROR: no main packages found (go build produced no binaries)" >&2
  exit 1
fi

finish
