#!/usr/bin/env bash
# End-to-end validation of every Compiler Lite adapter against real GitHub Actions.
# Requirements: installed `compiler` binary, authenticated `gh`, infra repo initialized.
# Each fixture is copied to a temporary directory so it is built as a standalone project
# (the fixtures live inside this Git repository, and a Git project's root is its repo root).
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="${COMPILER_E2E_DIR:-$(mktemp -d /tmp/compiler-e2e-XXXXXX)}"
mkdir -p "$WORK"
ONLY="${1:-}"
export PATH="$HOME/.local/bin:$PATH"

# fixture : language-id : expected relative artifact path(s)
SPECS=(
  "rust-hello:rust:rust-hello"
  "c-hello:c:c-hello"
  "cpp-cmake:cpp:cpp-hello"
  "python-hello:python:python-hello"
  "java-maven:java:java-hello-0.1.0.jar"
  "js-npm:javascript:js-hello-0.1.0.tgz build-output/dist/index.js"
  "ts-tsc:typescript:ts-hello-0.1.0.tgz compiled/dist/index.js"
  "go-hello:go:go-hello"
  "csharp-hello:csharp:app/csharp-hello.dll"
  "kotlin-hello:kotlin:kotlin-hello.jar"
  "swift-hello:swift:swift-hello"
  "zig-hello:zig:bin/zig-hello"
  "dart-hello:dart:dart-hello"
  "php-hello:php:php-hello-php.tar.gz"
  "ruby-hello:ruby:ruby-hello.gem"
)

pass=0; fail=0
for spec in "${SPECS[@]}"; do
  IFS=: read -r fixture lang expected <<< "$spec"
  [ -n "$ONLY" ] && [ "$ONLY" != "$fixture" ] && [ "$ONLY" != "$lang" ] && continue
  src="$ROOT/tests/fixtures/$fixture"
  proj="$WORK/$fixture"
  out="$WORK/out-$fixture"
  rm -rf "$proj" "$out"
  cp -r "$src" "$proj"
  log="$WORK/$fixture.log"
  echo "===== $fixture ($lang) ====="
  if (cd "$proj" && COMPILER_STATE_DIR="$WORK/state-$fixture" compiler build . --release --language "$lang" --output "$out") >"$log" 2>&1; then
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
    tail -15 "$log" | sed 's/^/    /'
    fail=$((fail + 1))
  fi
done

echo
echo "E2E summary: $pass passed, $fail failed (workspace: $WORK)"
[ "$fail" -eq 0 ]
