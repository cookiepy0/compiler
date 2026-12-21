#!/usr/bin/env bash
# End-to-end validation of non-default modes: Nuitka, Dart JS, Rust/Go cross-targets, C# RID.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="${COMPILER_E2E_DIR:-$(mktemp -d /tmp/compiler-e2e-variants-XXXXXX)}"
mkdir -p "$WORK"
ONLY="${1:-}"
export PATH="$HOME/.local/bin:$PATH"

# label | fixture | language | expected relative artifact path(s) | build options
SPECS=(
  "python-nuitka|python-hello|python|python-hello|-- nuitka"
  "dart-js|dart-hello|dart|dart-hello.js|-- js"
  "rust-cross-aarch64|rust-hello|rust|rust-hello|--target aarch64-unknown-linux-gnu"
  "rust-cross-musl|rust-hello|rust|rust-hello|--target x86_64-unknown-linux-musl"
  "go-cross-arm64|go-hello|go|go-hello|--target linux/arm64"
  "python-nuitka-deps|python-nuitka-deps|python|python-nuitka-deps|-- nuitka"
  "c-cross-aarch64|c-hello|c|c-hello|--target aarch64-linux-gnu"
  "c-cmake-cross-aarch64|c-cmake|c|c-hello|--target aarch64-linux-gnu"
  "c-cross-aarch64-musl|c-hello|c|c-hello|--target aarch64-linux-musl"
  "c-cross-x86_64-musl|c-hello|c|c-hello|--target x86_64-linux-musl"
  "cpp-cross-aarch64-musl|cpp-make|cpp|cpp-hello|--target aarch64-linux-musl"
  "cpp-cross-aarch64|cpp-make|cpp|cpp-hello|--target aarch64-linux-gnu"
  "cpp-cmake-cross-aarch64|cpp-cmake|cpp|cpp-hello|--target aarch64-linux-gnu"
  "rust-cross-arm64-musl|rust-hello|rust|rust-hello|--target aarch64-unknown-linux-musl"
  "swift-cross-aarch64|swift-hello|swift|swift-hello|--target aarch64-unknown-linux-musl"
  "bun-cross-arm64|bun-hello|bun|bun-hello|--target linux/arm64"
  "csharp-rid-arm64|csharp-hello|csharp|app/csharp-hello.dll app/csharp-hello|-- -r linux-arm64 --self-contained false"
  "csharp-rid-target-arm64|csharp-hello|csharp|app/csharp-hello.dll app/csharp-hello|--target linux-arm64 -- --self-contained false"
  "csharp-rid-musl-x64|csharp-hello|csharp|app/csharp-hello.dll app/csharp-hello|-- -r linux-musl-x64 --self-contained false"
  "csharp-rid-musl-arm64|csharp-hello|csharp|app/csharp-hello.dll app/csharp-hello|-- -r linux-musl-arm64 --self-contained false"
  "csharp-rid-win-x64|csharp-hello|csharp|app/csharp-hello.exe app/csharp-hello.dll|-- -r win-x64 --self-contained false"
  "csharp-rid-osx-arm64|csharp-hello|csharp|app/csharp-hello app/csharp-hello.dll|-- -r osx-arm64 --self-contained false"
  "csharp-rid-osx-x64|csharp-hello|csharp|app/csharp-hello app/csharp-hello.dll|-- -r osx-x64 --self-contained false"
)

pass=0; fail=0
for spec in "${SPECS[@]}"; do
  IFS='|' read -r label fixture lang expected extra <<< "$spec"
  [ -n "$ONLY" ] && [ "$ONLY" != "$label" ] && [ "$ONLY" != "$fixture" ] && continue
  src="$ROOT/tests/fixtures/$fixture"
  proj="$WORK/$label/$fixture"
  out="$WORK/out-$label"
  rm -rf "$WORK/$label" "$out"
  mkdir -p "$WORK/$label"
  cp -r "$src" "$proj"
  log="$WORK/$label.log"
  echo "===== $label ($fixture, $lang) ====="
  # shellcheck disable=SC2086
  if (cd "$proj" && COMPILER_STATE_DIR="$WORK/state-$label" compiler build . --release --language "$lang" --output "$out" $extra) >"$log" 2>&1; then
    ok=1
    for rel in $expected; do
      if [ ! -e "$out/$rel" ]; then echo "  MISSING expected artifact: $rel"; ok=0; fi
    done
    if [ "$ok" = 1 ]; then
      echo "  PASS: $(grep -m1 'SHA-256:' "$log" | sed 's/^ *//')"
      pass=$((pass + 1))
    else
      echo "  FAIL: build succeeded but artifact check failed (log: $log)"
      fail=$((fail + 1))
    fi
  else
    echo "  FAIL: build failed (log: $log)"
    tail -20 "$log" | sed 's/^/    /'
    fail=$((fail + 1))
  fi
done

echo
echo "Variants summary: $pass passed, $fail failed (workspace: $WORK)"
[ "$fail" -eq 0 ]
