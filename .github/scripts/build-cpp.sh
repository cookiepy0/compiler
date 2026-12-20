#!/usr/bin/env bash
# C++ adapter: CMake (CMakeLists.txt) with G++/Clang++, or Make.
# Tool selection: CXX=clang++ in --extra-arg, or CXX=g++ (default).
source .github/scripts/common.sh

CXX_BIN="${CXX:-g++}"
if extra_has "clang"; then
  CXX_BIN="clang++"
elif extra_has "g++"; then
  CXX_BIN="g++"
fi
export CXX="$CXX_BIN -march=x86-64 -mtune=generic"

if [ -f CMakeLists.txt ]; then
  echo "==> C++ / CMake with $CXX_BIN"
  ARGS=(-S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_COMPILER="$CXX_BIN" "-DCMAKE_CXX_FLAGS=-march=x86-64 -mtune=generic")
  if [ -n "$TARGET" ]; then
    ARGS=(-S . -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_COMPILER="$CXX_BIN" "-DCMAKE_CXX_FLAGS=--target=$TARGET")
  fi
  cmake "${ARGS[@]}"
  cmake --build build -j "$(nproc)"
  copy_executables build 2
  while IFS= read -r -d '' f; do collect "$f" "lib/$(basename "$f")"; done < <(find build -type f \( -name '*.so' -o -name '*.so.*' -o -name '*.a' \) -print0 2>/dev/null)
elif [ -f GNUmakefile ] || [ -f makefile ] || [ -f Makefile ]; then
  echo "==> C++ / Make with $CXX_BIN"
  ARGS=(-j "$(nproc)")
  if [ -n "$TARGET" ]; then ARGS+=("CXX=$CXX_BIN --target=$TARGET"); fi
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
for f in $(find "$DIST" -type f); do
  if file "$f" | grep -q ELF; then objcopy --remove-section .note.gnu.property "$f" 2>/dev/null || true; fi
done

finish
