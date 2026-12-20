#!/usr/bin/env bash
# Rust adapter: Cargo, profiles, optional target triple, extra cargo flags.
# Publishes executables, dynamic libraries and (with --lib) any linked library artifacts.
source .github/scripts/common.sh

PROFILE_FLAG=()
if [ "$PROFILE" = "release" ]; then
  PROFILE_FLAG=(--release)
elif [ "$PROFILE" != "debug" ]; then
  PROFILE_FLAG=(--profile "$PROFILE")
fi

# `--target-dir` is managed here; never let extra args redirect it.
ARGS=(build "${PROFILE_FLAG[@]}")
if [ -n "$TARGET" ]; then
  ARGS+=(--target "$TARGET")
fi
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})

echo "+ cargo ${ARGS[*]}"
cargo "${ARGS[@]}"

if [ -n "$TARGET" ]; then
  OUT="target/$TARGET"
else
  OUT="target"
fi
case "$PROFILE" in
  debug) OUT="$OUT/debug" ;;
  release) OUT="$OUT/release" ;;
  *) OUT="$OUT/$PROFILE" ;;
esac

if [ ! -d "$OUT" ]; then
  echo "ERROR: expected Cargo output directory $OUT was not produced" >&2
  ls -la target 2>/dev/null || true
  exit 1
fi
echo "Cargo output directory: $OUT"

# Executables (bin targets), cdylibs, and the readable static/dynamic libs.
copy_executables "$OUT" 1
while IFS= read -r -d '' f; do
  base="$(basename "$f")"
  case "$base" in
    *.so|*.dylib|*.dll) collect "$f" "$base" ;;
    *.rlib|*.a) collect "$f" "lib/$base" ;;
  esac
done < <(find "$OUT" -maxdepth 1 -type f \( -name '*.so' -o -name '*.dylib' -o -name '*.dll' -o -name '*.rlib' -o -name '*.a' \) -print0 2>/dev/null)

# Examples: publish their binaries too when requested explicitly.
if extra_has "--example" || extra_has "--examples"; then
  copy_executables "$OUT/examples" 1
fi

finish
