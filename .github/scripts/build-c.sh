#!/usr/bin/env bash
# C adapter: CMake (CMakeLists.txt) with GCC/Clang, or Make.
# Cross-compilation via --target: aarch64-linux-gnu, aarch64-linux-musl,
# x86_64-linux-musl (or aliases such as arm64 / linux/arm64).
source .github/scripts/common.sh

CROSS_PREFIX=""
HOST_ARCH="$(uname -m)"
NATIVE_BASELINE=""
if [ "$HOST_ARCH" = "x86_64" ]; then NATIVE_BASELINE="-march=x86-64 -mtune=generic"; fi
BASELINE_FLAGS="$NATIVE_BASELINE"
case "$TARGET" in
  ""|native|x86_64|linux/amd64|x86_64-linux-gnu|x86_64-unknown-linux-gnu) ;;
  aarch64|arm64|linux/arm64|aarch64-linux-gnu|aarch64-unknown-linux-gnu)
    CROSS_PREFIX="aarch64-linux-gnu"; BASELINE_FLAGS="" ;;
  aarch64-linux-musl|aarch64-unknown-linux-musl)
    CROSS_PREFIX="aarch64-linux-musl"; BASELINE_FLAGS="-static" ;;
  x86_64-linux-musl|x86_64-unknown-linux-musl)
    CROSS_PREFIX="musl"; BASELINE_FLAGS="$NATIVE_BASELINE -static" ;;
  *)
    echo "ERROR: unsupported C target '$TARGET' (supported: aarch64-linux-gnu, aarch64-linux-musl, x86_64-linux-musl)" >&2
    exit 1 ;;
esac

CC_BIN="${CC:-gcc}"
if extra_has "clang"; then
  CC_BIN="clang"
elif extra_has "gcc"; then
  CC_BIN="gcc"
fi
if [ "$CROSS_PREFIX" = "musl" ]; then
  CC_BIN="musl-gcc"
elif [ -n "$CROSS_PREFIX" ]; then
  CC_BIN="${CROSS_PREFIX}-gcc"
fi
export CC="$CC_BIN${BASELINE_FLAGS:+ $BASELINE_FLAGS}"

if [ -f CMakeLists.txt ]; then
  echo "==> C / CMake with $CC_BIN${TARGET:+ (target $TARGET)}"
  ARGS=(-S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER="$CC_BIN")
  if [ -n "$CROSS_PREFIX" ]; then
    ARGS+=(-DCMAKE_SYSTEM_NAME=Linux)
    case "$CROSS_PREFIX" in
      aarch64-*) ARGS+=(-DCMAKE_SYSTEM_PROCESSOR=aarch64) ;;
      *) ARGS+=(-DCMAKE_SYSTEM_PROCESSOR=x86_64) ;;
    esac
  fi
  [ -n "$BASELINE_FLAGS" ] && ARGS+=("-DCMAKE_C_FLAGS=$BASELINE_FLAGS")
  cmake "${ARGS[@]}"
  cmake --build build -j "$(nproc)"
  copy_executables build 2
  while IFS= read -r -d '' f; do collect "$f" "lib/$(basename "$f")"; done < <(find build -type f \( -name '*.so' -o -name '*.so.*' -o -name '*.a' \) -print0 2>/dev/null)
elif [ -f GNUmakefile ] || [ -f makefile ] || [ -f Makefile ]; then
  echo "==> C / Make with $CC_BIN${TARGET:+ (target $TARGET)}"
  ARGS=(-j "$(nproc)")
  ARGS+=("CC=$CC_BIN${BASELINE_FLAGS:+ $BASELINE_FLAGS}")
  ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
  make "${ARGS[@]}"
  # Binaries are whatever executable regular files the build produced at the root or bin/build dirs.
  while IFS= read -r -d '' f; do
    rel="${f#./}"
    case "$rel" in
      .git/*|.github/*|build/*|compiler-output/*|*.sh|*.py) continue ;;
    esac
    collect "$f" "$rel"
  done < <(find . -maxdepth 2 -type f -perm -u+x ! -path './.git/*' ! -path './.github/*' -print0)
  copy_executables build 3
else
  echo "ERROR: no CMakeLists.txt or Makefile found for the C adapter" >&2
  exit 1
fi

# Runner CRT objects advertise x86-64-v3 in .note.gnu.property; our code is built for
# the baseline, so drop that note to let the artifacts run on any x86_64 machine.
if [ "$HOST_ARCH" = "x86_64" ] && { [ -z "$TARGET" ] || [[ "$TARGET" == *x86_64* ]]; }; then
  for f in $(find "$DIST" -type f); do
    if file "$f" | grep -q ELF; then objcopy --remove-section .note.gnu.property "$f" 2>/dev/null || true; fi
  done
fi

finish
