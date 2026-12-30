#!/usr/bin/env bash
# Bun adapter: install dependencies with Bun, run the `build` script when the
# project defines one, and emit a standalone `bun build --compile` executable.
# Cross-compilation uses Bun's built-in `--target=bun-<os>-<arch>[-musl]`.
source .github/scripts/common.sh

export PATH="$HOME/.bun/bin:$PATH"
if ! command -v bun >/dev/null 2>&1; then
  echo "ERROR: bun is not installed (run setup.sh bun)" >&2
  exit 1
fi
echo "==> Bun $(bun --version)"

if [ -f bun.lock ] || [ -f bun.lockb ]; then
  bun install --frozen-lockfile --no-progress
else
  bun install --no-progress
fi

HAS_BUILD="$(bun -e 'try{const p=require("./package.json");process.stdout.write(p.scripts&&p.scripts.build?"1":"0")}catch(e){process.stdout.write("0")}')"
NAME="${PROJECT_NAME:-app}"

if [ "$HAS_BUILD" = "1" ]; then
  echo "==> bun run build"
  bun run build
  for d in dist build; do
    if [ -d "$d" ]; then collect "$d" "build-output/$d"; fi
  done
  echo "==> bun pm pack"
  bun pm pack --destination "$STAGE" || true
  while IFS= read -r -d '' f; do collect "$f" "$(basename "$f")"; done < <(find "$STAGE" -maxdepth 1 -type f -name '*.tgz' -print0)
fi

# Standalone executable: when requested (`-- compile`) or when the project has no
# build script of its own. Bun compiles TypeScript/JavaScript directly.
BUN_TARGET=""
case "$TARGET" in
  ""|native|x86_64|linux/amd64|x86_64-linux-gnu|x86_64-unknown-linux-gnu) ;;
  aarch64|arm64|linux/arm64|aarch64-linux-gnu|aarch64-unknown-linux-gnu) BUN_TARGET="bun-linux-arm64" ;;
  x86_64-linux-musl|x86_64-unknown-linux-musl) BUN_TARGET="bun-linux-x64-musl" ;;
  aarch64-linux-musl|aarch64-unknown-linux-musl|linux/arm64-musl) BUN_TARGET="bun-linux-arm64-musl" ;;
  x86_64-pc-windows-msvc|windows/amd64|win-x64) BUN_TARGET="bun-windows-x64" ;;
  aarch64-apple-darwin|darwin/arm64|osx-arm64) BUN_TARGET="bun-darwin-arm64" ;;
  x86_64-apple-darwin|darwin/amd64|osx-x64) BUN_TARGET="bun-darwin-x64" ;;
  *) echo "ERROR: unsupported Bun target '$TARGET' (use a linux/windows/darwin target)" >&2; exit 1 ;;
esac

if extra_has "compile" || [ "$HAS_BUILD" != "1" ]; then
  ENTRY="$(bun -e '
const fs = require("fs");
let p = {};
try { p = require("./package.json"); } catch (e) {}
const cands = [];
const bin = typeof p.bin === "string" ? p.bin : (p.bin && typeof p.bin === "object" ? Object.values(p.bin)[0] : null);
for (const c of [bin, p.module, p.main, "index.ts", "index.tsx", "index.js", "index.mjs", "index.cjs",
  "src/index.ts", "src/index.tsx", "src/index.js", "src/main.ts", "src/main.js"]) {
  if (c && typeof c === "string") cands.push(c);
}
for (const c of cands) { if (fs.existsSync(c)) { process.stdout.write(c); break; } }
')"
  if [ -z "$ENTRY" ]; then
    echo "ERROR: could not determine the Bun entrypoint (set package.json main/bin or add index.ts)" >&2
    exit 1
  fi
  echo "==> bun build --compile $ENTRY${BUN_TARGET:+ (target $BUN_TARGET)}"
  ARGS=(build --compile "$ENTRY" --outfile "$STAGE/$NAME")
  if [ -n "$BUN_TARGET" ]; then ARGS+=("--target=$BUN_TARGET"); fi
  for a in ${EXTRA[@]+"${EXTRA[@]}"}; do
    case "$a" in compile|--compile) ;; *) ARGS+=("$a") ;; esac
  done
  bun "${ARGS[@]}"
  BIN="$STAGE/$NAME"
  [ -f "$BIN" ] || BIN="$STAGE/$NAME.exe"
  if [ ! -f "$BIN" ]; then
    echo "ERROR: bun build --compile did not produce $NAME" >&2
    ls -la "$STAGE" >&2 || true
    exit 1
  fi
  collect "$BIN" "$(basename "$BIN")"
fi

finish
