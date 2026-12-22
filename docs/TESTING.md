# Testing

## Local unit tests

```bash
cargo test --locked
```

Covered without network access:

- SHA-256 known vectors and artifact manifest verification.
- Path traversal / absolute path / empty segment rejection.
- Glob exclusion matching.
- Sensitive-file filtering (`.env`, keys, credentials, keystores) and allowed names.
- Non-Git file collection with excluded directories.
- Git working-tree collection: tracked files are included even inside directories such as `src/bin/`
  or `build/`; untracked dependency/build directories stay excluded.

## End-to-end fixtures

`tests/fixtures/` contains real projects built remotely on GitHub Actions through `compiler build`.
All 28 default fixtures in `tests/e2e.sh`, plus the `python-nuitka-deps` fixture in the variant script,
passed with SHA-256 verification:

| Fixture | Language | Toolchain / path exercised | Expected artifact | Result |
|---------|----------|----------------------------|-------------------|--------|
| `rust-hello` | Rust / Cargo | `cargo build --release` | `rust-hello` ELF binary | PASS |
| `rust-profile` | Rust / Cargo | `cargo build --profile tiny` | `rust-profile` ELF binary | PASS |
| `c-hello` | C / Make + GCC | `make` with baseline x86-64 flags | `c-hello` ELF binary | PASS |
| `c-cmake` | C / CMake + GCC | CMake configure + build | `c-hello` ELF binary | PASS |
| `cpp-cmake` | C++ / CMake + G++ | CMake configure + build | `cpp-hello` ELF binary | PASS |
| `cpp-make` | C++ / Make + G++ | `make` with baseline x86-64 flags | `cpp-hello` ELF binary | PASS |
| `python-hello` | Python / PyInstaller | portable python-build-standalone 3.11 + `--onefile` | `python-hello` executable | PASS |
| `java-maven` | Java / Maven | `mvn package` | `java-hello-0.1.0.jar` | PASS |
| `java-gradle` | Java / Gradle | `gradle build -x test` | `java-gradle-0.1.0.jar` | PASS |
| `java-maven-wrapper` | Java / Maven Wrapper | `./mvnw package` (Maven Wrapper 3.3.4, Maven 3.9.11) | `java-hello-0.1.0.jar` | PASS |
| `java-gradle-wrapper` | Java / Gradle Wrapper | `./gradlew build -x test` (Gradle Wrapper 9.9.3) | `java-gradle-0.1.0.jar` | PASS |
| `kotlin-gradle-wrapper` | Kotlin / Gradle Wrapper | `./gradlew build -x test` (Gradle Wrapper 9.9.3) | `libs/kotlin-gradle-0.1.0.jar` | PASS |
| `js-npm` | JavaScript / npm | `npm run build` + `npm pack` | `js-hello-0.1.0.tgz`, `build-output/dist/index.js` | PASS |
| `ts-tsc` | TypeScript / tsc | `tsc` + `npm pack` | `ts-hello-0.1.0.tgz`, `compiled/dist/index.js` | PASS |
| `bun-hello` | Bun | `bun install` + `bun build --compile` | `bun-hello` executable | PASS |
| `go-hello` | Go | `go build` | `go-hello` ELF binary | PASS |
| `csharp-hello` | C# / .NET | `dotnet publish` | `app/csharp-hello` apphost + DLLs | PASS |
| `kotlin-hello` | Kotlin | `kotlinc -include-runtime` | `kotlin-hello.jar` | PASS |
| `kotlin-gradle` | Kotlin / Gradle | `gradle build -x test` | `libs/kotlin-gradle-0.1.0.jar` | PASS |
| `swift-hello` | Swift / SPM | `swift build -c release --static-swift-stdlib` | `swift-hello` executable | PASS |
| `zig-hello` | Zig | `zig build` with baseline CPU when targeting host | `bin/zig-hello` executable | PASS |
| `dart-hello` | Dart | `dart compile exe` | `dart-hello` executable | PASS |
| `php-hello` | PHP / Composer | package + Composer metadata | `php-hello-php.tar.gz` | PASS |
| `ruby-hello` | Ruby | `gem build` | `ruby-hello.gem` | PASS |
| `nim-hello` | Nim | `nim c -d:release` | `nim-hello` executable | PASS |
| `vala-hello` | Vala | `valac --pkg glib-2.0` | `vala-hello` executable | PASS |
| `fortran-hello` | Fortran | `gfortran -O2` | `fortran-hello` executable | PASS |
| `android-hello` | Android / Gradle | `./gradlew assembleDebug` (Android SDK/AGP 8.7.3, JDK 17) | `app-debug.apk` | PASS |

Run the full matrix (or a single fixture/language id):

```bash
tests/e2e.sh rust-hello
tests/e2e.sh
```

The script copies each fixture to a temporary directory, runs `compiler build . --release --language <id>`,
checks the expected artifact files exist in the output directory, and reports PASS/FAIL. Each fixture
state is isolated under the workspace (`COMPILER_E2E_DIR`), so the user's default state/config is untouched.

## Non-default modes and cross-targets

`tests/e2e-variants.sh` exercises opt-in modes, cross-targets, wrapper behavior and C# RIDs:

| Variant | Language | Path exercised | Expected artifact | Result |
|---------|----------|----------------|-------------------|--------|
| `python-nuitka` | Python | `-- nuitka` (Nuitka onefile) | `python-hello` executable | PASS |
| `python-nuitka-deps` | Python | Nuitka with `requests`, `urllib3`, `rich` | `python-nuitka-deps` executable | PASS |
| `dart-js` | Dart | `-- js` (`dart compile js`) | `dart-hello.js` | PASS |
| `rust-cross-aarch64` | Rust | `--target aarch64-unknown-linux-gnu` | ARM aarch64 `rust-hello` | PASS |
| `rust-cross-musl` | Rust | `--target x86_64-unknown-linux-musl` | static-pie `rust-hello` | PASS |
| `rust-cross-arm64-musl` | Rust | `--target aarch64-unknown-linux-musl` (rustup's `rust-lld`) | static ARM aarch64 `rust-hello` | PASS |
| `go-cross-arm64` | Go | `--target linux/arm64` | ARM aarch64 `go-hello` | PASS |
| `c-cross-aarch64` | C / Make | `--target aarch64-linux-gnu` | ARM aarch64 `c-hello` | PASS |
| `c-cmake-cross-aarch64` | C / CMake | `--target aarch64-linux-gnu` | ARM aarch64 `c-hello` | PASS |
| `c-cross-aarch64-musl` | C / Make | `--target aarch64-linux-musl` (Zig cross wrapper) | static ARM aarch64 `c-hello` | PASS |
| `c-cross-x86_64-musl` | C / Make | `--target x86_64-linux-musl` (Zig cross wrapper) | static x86-64 `c-hello` | PASS |
| `cpp-cross-aarch64` | C++ / Make | `--target aarch64-linux-gnu` | ARM aarch64 `cpp-hello` | PASS |
| `cpp-cmake-cross-aarch64` | C++ / CMake | `--target aarch64-linux-gnu` | ARM aarch64 `cpp-hello` | PASS |
| `cpp-cross-aarch64-musl` | C++ / Make | `--target aarch64-linux-musl` (Zig cross wrapper) | static ARM aarch64 `cpp-hello` | PASS |
| `swift-cross-aarch64` | Swift | `--target aarch64-unknown-linux-musl` (Static Linux SDK) | static ARM aarch64 `swift-hello` | PASS |
| `bun-cross-arm64` | Bun | `--target linux/arm64` | ARM aarch64 `bun-hello` | PASS |
| `csharp-rid-arm64` | C# | `-- -r linux-arm64 --self-contained false` | ARM aarch64 apphost + DLL | PASS |
| `csharp-rid-target-arm64` | C# | `--target linux-arm64 -- --self-contained false` | ARM aarch64 apphost + DLL | PASS |
| `csharp-rid-musl-x64` | C# | `-- -r linux-musl-x64 --self-contained false` | musl x86-64 apphost + DLL | PASS |
| `csharp-rid-musl-arm64` | C# | `-- -r linux-musl-arm64 --self-contained false` | musl ARM aarch64 apphost + DLL | PASS |
| `csharp-rid-win-x64` | C# | `-- -r win-x64 --self-contained false` | PE32+ x86-64 apphost + DLL | PASS |
| `csharp-rid-osx-arm64` | C# | `-- -r osx-arm64 --self-contained false` | Mach-O arm64 apphost + DLL | PASS |
| `csharp-rid-osx-x64` | C# | `-- -r osx-x64 --self-contained false` | Mach-O x86-64 apphost + DLL | PASS |

```bash
tests/e2e-variants.sh python-nuitka-deps
tests/e2e-variants.sh
```

Nuitka's onefile payload contains an inner executable linked separately from the final artifact.
Ubuntu's toolchain marks such binaries with an `x86-64-v3` ISA note even when compiled with
`-march=x86-64`; the Python adapter wraps the compiler during the Nuitka build and removes that note
from every linked ELF, so the resulting onefile binary also runs on baseline x86-64 hosts.

C/C++ musl cross builds use Zig's self-contained musl libc via wrapper scripts named
`aarch64-linux-musl-gcc`/`aarch64-linux-musl-g++` and `musl-gcc`. This replaced musl.cc (unreachable
from GitHub-hosted runners during validation) and Ubuntu's `musl-tools` (its static musl libraries on
the runner are built for x86-64-v3 and crashed with `Illegal instruction` on a Core 2 host).

### Native ARM64 execution (`.github/workflows/arm-smoke.yml`)

Run with:

```bash
gh workflow run arm-smoke.yml --ref main
```

The workflow runs on `ubuntu-24.04-arm` and builds *and executes* the core fixtures on native ARM64:

- `rust-hello`, `c-hello`, `c-cmake`, `cpp-make`, `cpp-cmake`, `go-hello`, `swift-hello`,
  `bun-hello`, and `csharp-hello`.

All nine printed their expected greeting and reported "executed OK on aarch64"; the C# case uses
`dotnet publish -r linux-arm64 --self-contained false` and runs the generated apphost with the
runner's .NET runtime.

### What was actually executed

- All 28 default fixtures in the first table and all 23 variants in the second table were built end-to-end
  through `cookiepy0/compiler` on GitHub Actions, downloaded, verified against `MANIFEST.sha256`,
  and imported by the CLI.
- Native x86-64 executable artifacts were executed on the local Arch Linux host (an older x86-64 CPU
  without x86-64-v2/v3) and printed their expected greetings:
  Rust (release and custom `tiny` profile), C (Make, CMake and `x86_64-linux-musl`), C++ (CMake and
  Make), Python (PyInstaller, Nuitka and Nuitka with third-party deps), Go, Swift, Zig, Dart, Nim, Vala and Fortran.
  The Nuitka deps binary printed the bundled `requests 2.32.3` and `urllib3 2.8.1` versions.
- The Node.js artifacts (JavaScript, TypeScript and Dart `-- js`) were executed with local `node`.
- Wrapper-built JARs were executed locally: `java-maven-wrapper` with Temurin JRE 17; the Java and
  Kotlin Gradle wrapper JARs with JRE 25 (their fixture uses a Java 25 toolchain / class file 69).
  The non-wrapper Gradle/Kotlin Gradle JARs also ran with JRE 17/25.
- The C# `linux-x64` apphost and DLL were executed with the .NET 8 runtime and printed the expected
  greeting. ARM64 artifacts are described below.
- Cross-compiled ARM64 artifacts were inspected with `file` and executed under `qemu-aarch64` with an
  Ubuntu 24.04 arm64 base rootfs (`-L` where dynamically linked):
  - C and C++ GNU cross builds (Make and CMake), C and C++ static musl builds, Rust
    `aarch64-unknown-linux-gnu` / `aarch64-unknown-linux-musl` (static), Swift static musl, Go static,
    and Bun `linux/arm64` all printed their expected greetings.
  - The C# `linux-arm64` apphost was executed under QEMU with the official ARM64 .NET 8 runtime;
    it printed its expected greeting. All nine fixtures also executed natively on the ARM64 runner.
- `--runner ubuntu-24.04-arm` was exercised directly through `compiler build . --language go --runner ubuntu-24.04-arm`;
  the output reported `Platform: host (ubuntu-24.04-arm)`, and the downloaded Go binary executed
  under `qemu-aarch64`.
- `compiler status`, `logs`, `download`, `clean`, `languages`, `version`, `config` and
  `proxy enable|disable|status` were exercised manually; the Cargo proxy forwarded `cargo build --release`
  to Compiler Lite and copied the verified binary into `./target/release/`.
- The unauthenticated path was verified with an empty `GH_CONFIG_DIR`; it prints the documented
  `GitHub authentication required.` instructions and exits before uploading anything.

Validation used portable Temurin JRE, .NET runtimes, an Ubuntu ARM64 rootfs and `qemu-aarch64` only to
execute downloaded artifacts. They are not requirements of Compiler Lite itself.

### Not exercised end-to-end / known limits

- The Android fixture produced a valid `app-debug.apk` (APK signing block, Gradle metadata); it was verified
  by file format and checksum but not installed/launched on an emulator or device. `assembleRelease` and
  project-specific signing configurations were not exercised.
- The native x86-64 Bun artifact could not be executed on the local Core 2/Pentium E5300 host: Bun's
  x86-64 runtime requires SSE4.2 (Nehalem or newer), and its `-baseline` packages are aliases of the
  same binary, so the process exits with `Illegal instruction` (132). The build, SHA-256 verification
  and ARM64 execution (QEMU + native ARM runner) all passed. Bun cross-targets other than
  `linux/arm64` (musl, Windows, macOS) were not built.
- C++ `x86_64-linux-musl` is explicitly rejected because no cross toolchain is installed; C/C++ musl
  targets other than the three validated above are not implemented.
- Swift `--target x86_64-unknown-linux-musl` is implemented with the same Static Linux SDK path but
  was not built separately; only `aarch64-unknown-linux-musl` was validated.
- C# artifacts for `linux-musl-x64`, `linux-musl-arm64`, `win-x64`, `win-arm64`, `osx-arm64` and
  `osx-x64` were verified by file format and SHA-256 but not executed (no matching host/runtime).
  Self-contained .NET publishes were not tested; the variants use `--self-contained false`.
- Gradle wrapper builds download the configured Gradle distribution on the runner; the wrapper
  fixtures were validated with Gradle 9.9.3 and Maven 3.9.11. The Java Gradle wrapper fixture needs
  Java 25 (class file version 69), so a JRE 17 cannot run that specific JAR.

The implementation follows the adapter scripts in `.github/scripts/` and the workflows in
`.github/workflows/`; adapters fail the build when no artifact is produced rather than faking success.
