#!/usr/bin/env bash
# Vala adapter: compiles all .vala sources with valac and GLib into one executable.
source .github/scripts/common.sh

if ! command -v valac >/dev/null 2>&1; then
  echo "ERROR: valac is not installed (run setup.sh vala)" >&2
  exit 1
fi
echo "==> $(valac --version)"

mapfile -d '' SOURCES < <(find . -type f -name '*.vala' ! -path './.git/*' ! -path './build/*' ! -path './_build/*' -print0 | sort -z)
if [ "${#SOURCES[@]}" -eq 0 ]; then
  echo "ERROR: no .vala source found for the Vala adapter" >&2
  exit 1
fi

NAME="${PROJECT_NAME:-app}"
ARGS=(--pkg glib-2.0 -o "$STAGE/$NAME")
if [ "$(uname -m)" = "x86_64" ]; then
  ARGS+=(-X -O2 -X -march=x86-64 -X -mtune=generic)
fi
ARGS+=("${SOURCES[@]}")
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ valac ${ARGS[*]}"
valac "${ARGS[@]}"
if [ "$(uname -m)" = "x86_64" ]; then
  objcopy --remove-section .note.gnu.property "$STAGE/$NAME" 2>/dev/null || true
fi
collect "$STAGE/$NAME" "$NAME"
finish
