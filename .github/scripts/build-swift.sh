#!/usr/bin/env bash
# Swift adapter: Swift Package Manager release build; publishes executables.
# Cross-compilation via --target uses the official Static Linux SDK
# (aarch64-unknown-linux-musl / x86_64-unknown-linux-musl).
source .github/scripts/common.sh

ARGS=(build -c release)
TARGET_ARGS=()

if [ -n "$TARGET" ]; then
  case "$TARGET" in
    aarch64*|arm64|linux/arm64)
      SWIFT_PLATFORM="aarch64"; BIN_DIR=".build/aarch64-swift-linux-musl/release" ;;
    x86_64*|linux/amd64)
      SWIFT_PLATFORM="x86_64"; BIN_DIR=".build/x86_64-swift-linux-musl/release" ;;
    *)
      echo "ERROR: unsupported Swift target '$TARGET' (supported: aarch64-unknown-linux-musl, x86_64-unknown-linux-musl)" >&2
      exit 1 ;;
  esac

  SWIFT_VER="$(swift --version 2>&1 | sed -n 's/.*Swift version \([0-9][0-9.]*\).*/\1/p' | head -1)"
  if [ -z "$SWIFT_VER" ]; then
    echo "ERROR: could not determine the Swift toolchain version" >&2
    swift --version >&2 || true
    exit 1
  fi
  SDK_BUNDLE_VER="0.1.0"
  SDK_URL="https://download.swift.org/swift-${SWIFT_VER}-release/static-sdk/swift-${SWIFT_VER}-RELEASE/swift-${SWIFT_VER}-RELEASE_static-linux-${SDK_BUNDLE_VER}.artifactbundle.tar.gz"
  if ! swift sdk list 2>/dev/null | grep -q "swift-${SWIFT_VER}-RELEASE_static-linux"; then
    echo "==> Installing Swift Static Linux SDK $SWIFT_VER ($SDK_URL)"
    SDK_TAR="$STAGE/static-linux-sdk.tar.gz"
    curl -fsSL --retry 3 "$SDK_URL" -o "$SDK_TAR"
    SDK_SUM="$(sha256sum "$SDK_TAR" | cut -d' ' -f1)"
    swift sdk install "$SDK_TAR" --checksum "$SDK_SUM"
    rm -f "$SDK_TAR"
  fi
  TARGET_ARGS+=(--swift-sdk "${SWIFT_PLATFORM}-swift-linux-musl")
  ARGS+=("${TARGET_ARGS[@]}")
else
  ARGS+=(--static-swift-stdlib)
fi

ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ swift ${ARGS[*]}"
swift "${ARGS[@]}"

BIN_DIR="$(swift build -c release ${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"} --show-bin-path)"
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
if [ "$(uname -m)" = "x86_64" ] && { [ -z "$TARGET" ] || [[ "$TARGET" == *x86_64* ]]; }; then
  for f in $(find "$DIST" -type f); do
    if file "$f" | grep -q ELF; then objcopy --remove-section .note.gnu.property "$f" 2>/dev/null || true; fi
  done
fi

finish
