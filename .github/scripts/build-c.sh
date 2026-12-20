#!/usr/bin/env bash
# C adapter: CMake (CMakeLists.txt) with GCC/Clang, or Make.
# Tool selection: CC=clang in --extra-arg, or CC=gcc (default).
source .github/scripts/common.sh

CC_BIN="${CC:-gcc}"
if extra_has "clang"; then
  CC_BIN="clang"
elif extra_has "gcc"; then
  CC_BIN="gcc"
fi
# GitHib runners default to x86-64-v3 codegen; compile for the baseline so artifacts
# run on any x86_64 Arch machine. Override with CC/CXX in --extra-arg if needed.
export CC="$CC_BIN -march=x86-64 -mtune=generic"

if [ -f CMakeLists.txt ]; then
  echo "==> C / CMake with $CC_BIN"
  ARGS=(-S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER="$CC_BIN" "-DCMAKE_C_FLAGS=-march=x86-64 -mtune=generic")
  if [ -n "$TARGET" ]; then
    ARGS=(-S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER="$CC_BIN" "-DCMAKE_C_FLAGS=--target=$TARGET")
  fi
  cmake "${ARGS[@]}"
  cmake --build build -j "$(nproc)"
  copy_executables build 2
  while IFS= read -r -d '' f; do collect "$f" "lib/$(basename "$f")"; done < <(find build -type f \( -name '*.so' -o -name '*.so.*' -o -name '*.a' \) -print0 2>/dev/null)
elif [ -f GNUmakefile ] || [ -f makefile ] || [ -f Makefile ]; then
  echo "==> C / Make with $CC_BIN"
  ARGS=(-j "$(nproc)")
  if [ -n "$TARGET" ]; then ARGS+=("CC=$CC_BIN --target=$TARGET"); fi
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
for f in $(find "$DIST" -type f); do
  if file "$f" | grep -q ELF; then objcopy --remove-section .note.gnu.property "$f" 2>/dev/null || true; fi
done

finish
