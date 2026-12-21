#!/usr/bin/env bash
# C++ adapter: CMake (CMakeLists.txt) with G++/Clang++, or Make.
# Cross-compilation via --target: aarch64-linux-gnu, aarch64-linux-musl
# (or aliases such as arm64 / linux/arm64).
source .github/scripts/common.sh

CROSS_PREFIX=""
HOST_ARCH="$(uname -m)"
BASELINE_FLAGS=""
if [ "$HOST_ARCH" = "x86_64" ]; then BASELINE_FLAGS="-march=x86-64 -mtune=generic"; fi
case "$TARGET" in
  ""|native|x86_64|linux/amd64|x86_64-linux-gnu|x86_64-unknown-linux-gnu) ;;
  aarch64|arm64|linux/arm64|aarch64-linux-gnu|aarch64-unknown-linux-gnu)
    CROSS_PREFIX="aarch64-linux-gnu"; BASELINE_FLAGS="" ;;
  aarch64-linux-musl|aarch64-unknown-linux-musl)
    CROSS_PREFIX="aarch64-linux-musl"; BASELINE_FLAGS="-static" ;;
  x86_64-linux-musl|x86_64-unknown-linux-musl)
    echo "ERROR: x86_64 C++ musl cross toolchain is not installed; use aarch64-linux-musl or aarch64-linux-gnu" >&2
    exit 1 ;;
  *)
    echo "ERROR: unsupported C++ target '$TARGET' (supported: aarch64-linux-gnu, aarch64-linux-musl)" >&2
    exit 1 ;;
esac

CXX_BIN="${CXX:-g++}"
if extra_has "clang"; then
  CXX_BIN="clang++"
elif extra_has "g++"; then
  CXX_BIN="g++"
fi
if [ -n "$CROSS_PREFIX" ]; then
  CXX_BIN="${CROSS_PREFIX}-g++"
fi
export CXX="$CXX_BIN${BASELINE_FLAGS:+ $BASELINE_FLAGS}"

if [ -f CMakeLists.txt ]; then
  echo "==> C++ / CMake with $CXX_BIN${TARGET:+ (target $TARGET)}"
  ARGS=(-S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_COMPILER="$CXX_BIN")
  if [ -n "$CROSS_PREFIX" ]; then
    ARGS+=(-DCMAKE_SYSTEM_NAME=Linux)
    case "$CROSS_PREFIX" in
      aarch64-*) ARGS+=(-DCMAKE_SYSTEM_PROCESSOR=aarch64) ;;
      *) ARGS+=(-DCMAKE_SYSTEM_PROCESSOR=x86_64) ;;
    esac
  fi
  [ -n "$BASELINE_FLAGS" ] && ARGS+=("-DCMAKE_CXX_FLAGS=$BASELINE_FLAGS")
  cmake "${ARGS[@]}"
  cmake --build build -j "$(nproc)"
  copy_executables build 2
  while IFS= read -r -d '' f; do collect "$f" "lib/$(basename "$f")"; done < <(find build -type f \( -name '*.so' -o -name '*.so.*' -o -name '*.a' \) -print0 2>/dev/null)
elif [ -f GNUmakefile ] || [ -f makefile ] || [ -f Makefile ]; then
  echo "==> C++ / Make with $CXX_BIN${TARGET:+ (target $TARGET)}"
  ARGS=(-j "$(nproc)")
  ARGS+=("CXX=$CXX_BIN${BASELINE_FLAGS:+ $BASELINE_FLAGS}")
  ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
  make "${ARGS[@]}"
  while IFS= read -r -d '' f; do
    rel="${f#./}"
    case "$rel" in
      .git/*|.github/*|build/*|compiler-output/*|*.sh|*.py) continue ;;
    esac
    collect "$f" "$rel"
  done < <(find . -maxdepth 2 -type f -perm -u+x ! -path './.git/*' ! -path './.github/*' -print0)
  copy_executables build 3
else
  echo "ERROR: no CMakeLists.txt or Makefile found for the C++ adapter" >&2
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
