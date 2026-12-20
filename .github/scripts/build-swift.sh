#!/usr/bin/env bash
# Swift adapter: Swift Package Manager release build; publishes executables.
source .github/scripts/common.sh

ARGS=(build -c release --static-swift-stdlib)
if [ -n "$TARGET" ]; then ARGS+=(--triple "$TARGET"); fi
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ swift ${ARGS[*]}"
swift "${ARGS[@]}"

if [ -n "$TARGET" ]; then BIN_DIR=".build/$TARGET/release"; else BIN_DIR="$(swift build -c release --show-bin-path)"; fi
echo "Swift bin path: $BIN_DIR"
if [ ! -d "$BIN_DIR" ]; then echo "ERROR: Swift build directory $BIN_DIR not found" >&2; exit 1; fi
copy_executables "$BIN_DIR" 1
# Also publish dynamic libraries and Swift resource bundles produced by targets.
while IFS= read -r -d '' f; do
  base="$(basename "$f")"
  case "$base" in
    *.swiftmodule|*.swiftdoc|*.swiftsourceinfo|*.o|*.d|*.json|*.build|*.abi.json|*.swiftinterface) continue ;;
  esac
  collect "$f" "lib/$base"
done < <(find "$BIN_DIR" -maxdepth 1 -type f \( -name '*.so' -o -name '*.a' -o -name '*.dylib' -o -name '*.resources' \) -print0 2>/dev/null)


# The Ubuntu Swift toolchain's CRT/stdlib notes request x86-64-v3; the code itself is
# portable. Drop the note so the static binary runs on baseline x86_64 machines.
for f in $(find "$DIST" -type f); do
  if file "$f" | grep -q ELF; then objcopy --remove-section .note.gnu.property "$f" 2>/dev/null || true; fi
done

finish
