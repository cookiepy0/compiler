#!/usr/bin/env bash
# Toolchain preparation per language, executed before caches are restored.
# Most toolchains are preinstalled on ubuntu-latest; this installs the rest.
set -euo pipefail
LANG_ID="${1:?language id required}"

need_cmd() { command -v "$1" >/dev/null 2>&1; }

install_dir="$RUNNER_TOOL_CACHE/compiler-tools"
mkdir -p "$install_dir"
HOST_ARCH="$(uname -m)"

ZIG_ARCH="x86_64"
[ "$HOST_ARCH" = "aarch64" ] && ZIG_ARCH="aarch64"
ZIG_DIR="$install_dir/zig-linux-${ZIG_ARCH}-0.13.0"
ZIG_BIN="$ZIG_DIR/zig"

# musl.cc is not reliably reachable from GitHub-hosted runners, and Ubuntu's
# musl-tools package can be built for x86-64-v3. Zig ships self-contained musl
# libc and a cross linker, wrapped under the conventional compiler names used
# by the C/C++ build scripts.
ensure_zig() {
  if [ ! -x "$ZIG_BIN" ]; then
    echo "==> Installing Zig 0.13.0 ($ZIG_ARCH) for musl cross builds"
    curl -fsSL --retry 3 -o "$install_dir/zig.tar.xz" "https://ziglang.org/download/0.13.0/zig-linux-${ZIG_ARCH}-0.13.0.tar.xz"
    tar -xJf "$install_dir/zig.tar.xz" -C "$install_dir"
    rm -f "$install_dir/zig.tar.xz"
  fi
}

ensure_aarch64_musl_cross() {
  ensure_zig
  local wrappers="$install_dir/aarch64-linux-musl-cross/bin"
  mkdir -p "$wrappers"
  cat > "$wrappers/aarch64-linux-musl-gcc" <<EOF
#!/usr/bin/env bash
exec "$ZIG_BIN" cc -target aarch64-linux-musl "\$@"
EOF
  cat > "$wrappers/aarch64-linux-musl-g++" <<EOF
#!/usr/bin/env bash
exec "$ZIG_BIN" c++ -target aarch64-linux-musl "\$@"
EOF
  chmod +x "$wrappers/aarch64-linux-musl-gcc" "$wrappers/aarch64-linux-musl-g++"
  echo "$wrappers" >> "$GITHUB_PATH"
}

ensure_x86_64_musl_cross() {
  ensure_zig
  local wrappers="$install_dir/x86_64-linux-musl-cross/bin"
  mkdir -p "$wrappers"
  cat > "$wrappers/musl-gcc" <<EOF
#!/usr/bin/env bash
exec "$ZIG_BIN" cc -target x86_64-linux-musl "\$@"
EOF
  chmod +x "$wrappers/musl-gcc"
  echo "$wrappers" >> "$GITHUB_PATH"
}

case "$LANG_ID" in
  rust)
    need_cmd cargo || { curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable; echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"; }
    cargo --version && rustc --version
    ;;
  c|cpp)
    need_cmd gcc || true
    need_cmd cmake || true
    need_cmd make || true
    if [ -n "${TARGET:-}" ]; then
      case "$TARGET" in
        *aarch64*gnu*|aarch64|arm64|linux/arm64)
          echo "==> Installing aarch64-linux-gnu cross toolchain"
          sudo apt-get update -qq
          sudo apt-get install -y -qq gcc-aarch64-linux-gnu g++-aarch64-linux-gnu
          ;;
        *x86_64*musl*)
          ensure_x86_64_musl_cross
          ;;
        *aarch64*musl*)
          ensure_aarch64_musl_cross
          ;;
      esac
    fi
    gcc --version | head -1; (g++ --version | head -1) || true
    (cmake --version | head -1) || true
    ;;
  nim)
    need_cmd nim || { sudo apt-get update -qq && sudo apt-get install -y -qq nim; }
    nim --version | head -1
    ;;
  vala)
    need_cmd valac || { sudo apt-get update -qq && sudo apt-get install -y -qq valac; }
    valac --version
    ;;
  fortran)
    need_cmd gfortran || { sudo apt-get update -qq && sudo apt-get install -y -qq gfortran; }
    gfortran --version | head -1
    ;;
  android)
    SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/usr/local/lib/android/sdk}}"
    if [ ! -d "$SDK" ]; then echo "ERROR: Android SDK not found" >&2; exit 1; fi
    [ -n "${ANDROID_HOME:-}" ] || echo "ANDROID_HOME=$SDK" >> "$GITHUB_ENV"
    [ -n "${ANDROID_SDK_ROOT:-}" ] || echo "ANDROID_SDK_ROOT=$SDK" >> "$GITHUB_ENV"
    for cand in "${JAVA_HOME_17_X64:-}" "${JAVA_HOME_21_X64:-}" /usr/lib/jvm/temurin-17-jdk-amd64 /usr/lib/jvm/temurin-21-jdk-amd64 /usr/lib/jvm/java-17-openjdk-amd64 /usr/lib/jvm/java-21-openjdk-amd64; do
      if [ -n "$cand" ] && [ -x "$cand/bin/java" ]; then
        echo "JAVA_HOME=$cand" >> "$GITHUB_ENV"
        export JAVA_HOME="$cand"
        echo "Android JDK: $cand"
        break
      fi
    done
    echo "Android SDK: $SDK"; ls "$SDK/platforms" 2>/dev/null | grep -E '^android-[0-9]+$' | tail -8 || true
    java -version 2>&1 | head -1 || true
    ;;
  bun)
    if ! need_cmd bun && [ ! -x "$HOME/.bun/bin/bun" ]; then
      echo "==> Installing Bun"
      curl -fsSL https://bun.sh/install | bash
    fi
    [ -x "$HOME/.bun/bin/bun" ] && echo "$HOME/.bun/bin" >> "$GITHUB_PATH"
    "$HOME/.bun/bin/bun" --version 2>/dev/null || bun --version
    ;;
  python)
    if [ "$HOST_ARCH" = "x86_64" ]; then
      # Use python-build-standalone's baseline x86_64 interpreter: Ubuntu's system Python
      # and GitHub's toolcache Python are compiled for x86-64-v3, which produces PyInstaller
      # artifacts that crash with "CPU ISA level is lower than required" on older x86_64 CPUs.
      PY_VER="3.11.18"
      PY_DIR="${RUNNER_TOOL_CACHE:-$HOME/.cache}/compiler-python-$PY_VER"
      if [ ! -x "$PY_DIR/python/bin/python3.11" ]; then
        URL="https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-${PY_VER}%2B20261215-x86_64-unknown-linux-gnu-install_only.tar.gz"
        echo "==> Installing portable Python $PY_VER"
        rm -rf "$PY_DIR" && mkdir -p "$PY_DIR"
        curl -fsSL --retry 3 "$URL" -o "$PY_DIR/python.tar.gz"
        tar xzf "$PY_DIR/python.tar.gz" -C "$PY_DIR"
        rm -f "$PY_DIR/python.tar.gz"
      fi
      echo "$PY_DIR/python/bin" >> "$GITHUB_PATH"
      export PATH="$PY_DIR/python/bin:$PATH"
    else
      echo "==> Using system Python on $HOST_ARCH"
      if ! python3 -m pip --version >/dev/null 2>&1; then
        sudo apt-get update -qq
        sudo apt-get install -y -qq python3-pip
      fi
    fi
    python3 --version
    python3 -m pip --version || true
    ;;
  java)
    need_cmd java || true
    need_cmd mvn || true
    need_cmd gradle || true
    java -version 2>&1 | head -1 || true
    ;;
  kotlin)
    need_cmd java || true
    if [ -f "$GITHUB_WORKSPACE/build.gradle" ] || [ -f "$GITHUB_WORKSPACE/build.gradle.kts" ]; then
      echo "Gradle project; using wrapper or system gradle"
    elif ! need_cmd kotlinc; then
      echo "Installing Kotlin compiler 2.0.21"
      curl -fsSL -o "$install_dir/kotlin.zip" https://github.com/JetBrains/kotlin/releases/download/v2.0.21/kotlin-compiler-2.0.21.zip
      python3 -m zipfile -e "$install_dir/kotlin.zip" "$install_dir/"
      chmod +x "$install_dir/kotlinc/bin/"*
      echo "$install_dir/kotlinc/bin" >> "$GITHUB_PATH"
    fi
    ;;
  javascript|typescript)
    node --version && npm --version
    ;;
  go)
    need_cmd go || true
    go version || true
    ;;
  csharp)
    need_cmd dotnet || {
      curl -fsSL https://dot.net/v1/dotnet-install.sh -o "$install_dir/dotnet-install.sh"
      bash "$install_dir/dotnet-install.sh" --channel LTS --install-dir "$install_dir/dotnet"
      echo "$install_dir/dotnet" >> "$GITHUB_PATH"
      echo "$install_dir/dotnet/tools" >> "$GITHUB_PATH"
    }
    dotnet --version || "$install_dir/dotnet/dotnet" --version
    ;;
  swift)
    need_cmd swift || { echo "ERROR: Swift is not available on this runner image" >&2; exit 1; }
    swift --version | head -1
    ;;
  zig)
    ZIG_ARCH="x86_64"; [ "$HOST_ARCH" = "aarch64" ] && ZIG_ARCH="aarch64"
    if ! need_cmd zig; then
      echo "Installing Zig 0.13.0 ($ZIG_ARCH)"
      curl -fsSL -o "$install_dir/zig.tar.xz" "https://ziglang.org/download/0.13.0/zig-linux-${ZIG_ARCH}-0.13.0.tar.xz"
      tar -xJf "$install_dir/zig.tar.xz" -C "$install_dir"
      ln -sf "$install_dir/zig-linux-${ZIG_ARCH}-0.13.0/zig" "$install_dir/zig-bin"
      echo "$install_dir/zig-linux-${ZIG_ARCH}-0.13.0" >> "$GITHUB_PATH"
    fi
    "$install_dir/zig-linux-${ZIG_ARCH}-0.13.0/zig" version 2>/dev/null || zig version
    ;;
  dart)
    DART_ARCH="x64"; [ "$HOST_ARCH" = "aarch64" ] && DART_ARCH="arm64"
    if ! need_cmd dart; then
      echo "Installing Dart stable ($DART_ARCH)"
      curl -fsSL -o "$install_dir/dart.zip" "https://storage.googleapis.com/dart-archive/channels/stable/release/latest/sdk/dartsdk-linux-${DART_ARCH}-release.zip"
      python3 -m zipfile -e "$install_dir/dart.zip" "$install_dir/"
      find "$install_dir/dart-sdk/bin" -type f -exec chmod +x {} + 2>/dev/null || true
      echo "$install_dir/dart-sdk/bin" >> "$GITHUB_PATH"
    fi
    "$install_dir/dart-sdk/bin/dart" --version 2>&1 || dart --version
    ;;
  php)
    need_cmd php || { echo "ERROR: PHP is not available" >&2; exit 1; }
    if ! need_cmd composer; then
      curl -fsSL https://getcomposer.org/installer -o "$install_dir/composer-setup.php"
      php "$install_dir/composer-setup.php" --install-dir="$install_dir" --filename=composer
      echo "$install_dir" >> "$GITHUB_PATH"
    fi
    php --version | head -1
    ;;
  ruby)
    need_cmd ruby || true
    need_cmd bundle || true
    ruby --version || true
    ;;
  *)
    echo "ERROR: no toolchain setup defined for language '$LANG_ID'" >&2
    exit 1
    ;;
esac
