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

if [ -n "$TARGET" ]; then
  echo "==> Preparing Rust target $TARGET"
  if command -v rustup >/dev/null 2>&1; then
    if ! rustup target list --installed 2>/dev/null | grep -qx "$TARGET"; then
      rustup target add "$TARGET"
    fi
  fi
  case "$TARGET" in
    aarch64-unknown-linux-gnu)
      if ! command -v aarch64-linux-gnu-gcc >/dev/null 2>&1; then
        echo "==> Installing cross linker gcc-aarch64-linux-gnu"
        sudo env DEBIAN_FRONTEND=noninteractive apt-get update -qq
        sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq gcc-aarch64-linux-gnu
      fi
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER:-aarch64-linux-gnu-gcc}"
      ;;
    x86_64-unknown-linux-musl)
      if ! command -v musl-gcc >/dev/null 2>&1; then
        echo "==> Installing cross linker musl-tools"
        sudo env DEBIAN_FRONTEND=noninteractive apt-get update -qq
        sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq musl-tools
      fi
      export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="${CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER:-musl-gcc}"
      ;;
    aarch64-unknown-linux-musl)
      # rustup ships the musl crt objects/libc for this target; Rust's own LLD
      # links them without needing an external cross C toolchain.
      RUST_SYSROOT="$(rustc --print sysroot)"
      RUST_HOST="$(rustc -vV | sed -n 's/^host: //p')"
      RUST_LLD="$RUST_SYSROOT/lib/rustlib/$RUST_HOST/bin/rust-lld"
      if [ ! -x "$RUST_LLD" ]; then
        echo "ERROR: rust-lld not found at $RUST_LLD" >&2
        exit 1
      fi
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-$RUST_LLD}"
      MUSL_RUSTFLAGS="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS:-}"
      export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="${MUSL_RUSTFLAGS:+$MUSL_RUSTFLAGS }-Clinker-flavor=ld.lld -Clink-self-contained=yes"
      ;;
    i686-unknown-linux-gnu)
      if ! printf 'int main(void){return 0;}\n' | gcc -m32 -x c - -o /dev/null >/dev/null 2>&1; then
        echo "==> Installing 32-bit x86 multilib toolchain"
        sudo env DEBIAN_FRONTEND=noninteractive apt-get update -qq
        sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq gcc-multilib libc6-dev-i386
      fi
      export CARGO_TARGET_I686_UNKNOWN_LINUX_GNU_LINKER="${CARGO_TARGET_I686_UNKNOWN_LINUX_GNU_LINKER:-gcc}"
      RUSTFLAGS_I686="${CARGO_TARGET_I686_UNKNOWN_LINUX_GNU_RUSTFLAGS:-}"
      export CARGO_TARGET_I686_UNKNOWN_LINUX_GNU_RUSTFLAGS="${RUSTFLAGS_I686:+$RUSTFLAGS_I686 }-C link-arg=-m32"
      ;;
    x86_64-unknown-linux-gnu) ;;
    *)
      echo "Note: no cross linker configured for $TARGET; relying on toolchain defaults" >&2
      ;;
  esac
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
