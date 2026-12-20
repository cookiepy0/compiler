#!/usr/bin/env bash
# Python adapter: PyInstaller (default) or Nuitka (when --extra-arg contains "nuitka").
# Real one-file executables are produced; source-only projects are rejected, not faked.
source .github/scripts/common.sh

export PIP_DISABLE_PIP_VERSION_CHECK=1
PIP=(python3 -m pip install --quiet --disable-pip-version-check)
if ! "${PIP[@]}" --help >/dev/null 2>&1; then
  echo "ERROR: python3/pip is not available" >&2
  exit 1
fi

if [ -f requirements.txt ]; then
  echo "==> Installing requirements.txt"
  "${PIP[@]}" -r requirements.txt
fi
if [ -f pyproject.toml ]; then
  echo "==> Installing project (pyproject.toml)"
  # Support both PEP 621 and poetry-style projects that pip can install.
  "${PIP[@]}" . || "${PIP[@]}" -e .
fi

NAME="${PROJECT_NAME:-app}"
# Find the entry script.
ENTRY=""
for cand in main.py __main__.py app.py cli.py run.py src/main.py src/__main__.py src/app.py; do
  if [ -f "$cand" ]; then ENTRY="$cand"; break; fi
done
if [ -z "$ENTRY" ]; then
  mapfile -t cands < <(find . -maxdepth 2 -type f -name '*.py' ! -path './.git/*' ! -path './.github/*' ! -path './venv/*' ! -path './.venv/*' | sort)
  if [ "${#cands[@]}" -eq 1 ]; then ENTRY="${cands[0]}"; fi
fi
if [ -z "$ENTRY" ]; then
  echo "ERROR: could not determine the Python entrypoint. Name it main.py or pass the script via -- --entrypoint <file> (not supported) — keep a unique root-level .py file." >&2
  echo "Found Python files:" >&2; find . -maxdepth 2 -name '*.py' ! -path './.git/*' | head -20 >&2
  exit 1
fi
echo "Entrypoint: $ENTRY"

if extra_has "nuitka"; then
  echo "==> Python / Nuitka"
  "${PIP[@]}" nuitka ordered-set zstandard
  ARGS=(--onefile --assume-yes-for-downloads --output-dir="$STAGE" --output-filename="$NAME")
  ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
  python3 -m nuitka "${ARGS[@]}" "$ENTRY"
  collect "$STAGE/$NAME" "$NAME"
else
  echo "==> Python / PyInstaller"
  if ! python3 -m PyInstaller --version >/dev/null 2>&1; then
    # Build the bootloader from source for baseline x86-64 so the artifact runs on
    # older x86_64 CPUs (GitHub runners default to x86-64-v3 codegen).
    echo "==> Building PyInstaller (baseline bootloader)"
    CFLAGS="-O2 -march=x86-64 -mtune=generic" PYINSTALLER_COMPILE_BOOTLOADER=1 \
      "${PIP[@]}" --no-binary pyinstaller pyinstaller || {
        echo "WARN: source build failed, falling back to the prebuilt wheel" >&2
        "${PIP[@]}" pyinstaller
      }
  fi
  ARGS=(--onefile --noconfirm --clean --distpath "$STAGE/pyi-dist" --workpath "$STAGE/pyi-work" --specpath "$STAGE/pyi-spec" --name "$NAME")
  # Forward non-nuitka extra args to PyInstaller.
  for a in ${EXTRA[@]+"${EXTRA[@]}"}; do
    case "$a" in *nuitka*) ;; *) ARGS+=("$a") ;; esac
  done
  python3 -m PyInstaller "${ARGS[@]}" "$ENTRY"
  collect "$STAGE/pyi-dist/$NAME" "$NAME"
  chmod +x "$DIST/$NAME"
fi

finish
