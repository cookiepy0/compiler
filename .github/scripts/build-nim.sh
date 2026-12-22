#!/usr/bin/env bash
# Nim adapter: nim c release build of the project entrypoint.
source .github/scripts/common.sh

if ! command -v nim >/dev/null 2>&1; then
  echo "ERROR: nim is not installed (run setup.sh nim)" >&2
  exit 1
fi
echo "==> $(nim --version | head -1)"

ENTRY=""
for cand in src/main.nim src/*.nim main.nim *.nim; do
  for f in $cand; do
    if [ -f "$f" ]; then ENTRY="$f"; break 2; fi
  done
done
if [ -z "$ENTRY" ]; then
  ENTRY="$(find . -type f -name '*.nim' ! -path './.git/*' ! -path './nimcache/*' | sort | head -1)"
fi
if [ -z "$ENTRY" ]; then
  echo "ERROR: no .nim source found for the Nim adapter" >&2
  exit 1
fi

NAME="${PROJECT_NAME:-app}"
ARGS=(c -d:release --hints:off --out:"$STAGE/$NAME")
if [ "$(uname -m)" = "x86_64" ]; then
  ARGS+=(--passC:-march=x86-64 --passC:-mtune=generic --passL:-march=x86-64 --passL:-mtune=generic)
fi
ARGS+=("$ENTRY")
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ nim ${ARGS[*]}"
nim "${ARGS[@]}"
if [ "$(uname -m)" = "x86_64" ]; then
  objcopy --remove-section .note.gnu.property "$STAGE/$NAME" 2>/dev/null || true
fi
collect "$STAGE/$NAME" "$NAME"
finish
