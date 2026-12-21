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

`tests/fixtures/` contains real projects built remotely on GitHub Actions through `compiler build`:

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
| `js-npm` | JavaScript / npm | `npm run build` + `npm pack` | `js-hello-0.1.0.tgz`, `build-output/dist/index.js` | PASS |
| `ts-tsc` | TypeScript / tsc | `tsc` + `npm pack` | `ts-hello-0.1.0.tgz`, `compiled/dist/index.js` | PASS |
| `go-hello` | Go | `go build` | `go-hello` ELF binary | PASS |
| `csharp-hello` | C# / .NET | `dotnet publish` | `app/csharp-hello` apphost + DLLs | PASS |
| `kotlin-hello` | Kotlin | `kotlinc -include-runtime` | `kotlin-hello.jar` | PASS |
| `kotlin-gradle` | Kotlin / Gradle | `gradle build -x test` | `libs/kotlin-gradle-0.1.0.jar` | PASS |
| `swift-hello` | Swift / SPM | `swift build -c release --static-swift-stdlib` | `swift-hello` executable | PASS |
| `zig-hello` | Zig | `zig build` with baseline CPU when targeting host | `bin/zig-hello` executable | PASS |
| `dart-hello` | Dart | `dart compile exe` | `dart-hello` executable | PASS |
| `php-hello` | PHP / Composer | package + Composer metadata | `php-hello-php.tar.gz` | PASS |
| `ruby-hello` | Ruby | `gem build` | `ruby-hello.gem` | PASS |

Run the full matrix (or a single fixture/language id):

```bash
tests/e2e.sh rust-hello
tests/e2e.sh
```

The script copies each fixture to a temporary directory, runs `compiler build . --release --language <id>`,
checks the expected artifact files exist in the output directory, and reports PASS/FAIL. Each fixture
state is isolated under the workspace (`COMPILER_E2E_DIR`), so the user's default state/config is untouched.

## Non-default modes and cross-targets

`tests/e2e-variants.sh` exercises the opt-in modes and target flags:

| Variant | Language | Path exercised | Expected artifact | Result |
|---------|----------|----------------|-------------------|--------|
| `python-nuitka` | Python | `-- nuitka` (Nuitka onefile) | `python-hello` executable | PASS |
| `dart-js` | Dart | `-- js` (`dart compile js`) | `dart-hello.js` | PASS |
| `rust-cross-aarch64` | Rust | `--target aarch64-unknown-linux-gnu` | ARM aarch64 `rust-hello` | PASS |
| `rust-cross-musl` | Rust | `--target x86_64-unknown-linux-musl` | static-pie `rust-hello` | PASS |
| `go-cross-arm64` | Go | `--target linux/arm64` | ARM aarch64 `go-hello` | PASS |
| `csharp-rid-arm64` | C# | `-- -r linux-arm64 --self-contained false` | ARM aarch64 apphost + DLL | PASS |

```bash
tests/e2e-variants.sh python-nuitka
tests/e2e-variants.sh
```

Nuitka's onefile payload contains an inner executable linked separately from the final artifact.
Ubuntu's toolchain marks such binaries with an `x86-64-v3` ISA note even when compiled with
`-march=x86-64`; the Python adapter wraps the compiler during the Nuitka build and removes that note
from every linked ELF, so the resulting onefile binary also runs on baseline x86-64 hosts.

### What was actually executed

- All 20 fixtures in the first table were built end-to-end through `cookiepy0/compiler` on GitHub
  Actions, downloaded with `gh run download`, verified against `MANIFEST.sha256`, and imported by the CLI.
- All six variants were built and verified the same way.
- One later combined rerun hit two infrastructure failures: Maven Central plugin resolution failed for
  `java-maven`, and a `kotlin-gradle` workflow stayed queued for 30 minutes. Both configurations passed
  in individual runs (before and after that attempt), so no adapter change was required.
- Native x86-64 executable artifacts were executed on the local Arch Linux host (an older x86-64 CPU
  without x86-64-v2/v3) and printed their expected greetings:
  Rust (release and custom `tiny` profile), C (Make and CMake), C++ (CMake and Make), Python
  (PyInstaller and Nuitka), Go, Swift, Zig and Dart.
- The Node.js artifacts (JavaScript, TypeScript and Dart `-- js`) were executed with local `node`.
- The Java Gradle and Kotlin Gradle JARs were executed with Temurin JRE 17/25; the Kotlin Gradle
  fixture uses `jvmToolchain(17)`. Maven and `kotlinc` artifacts were verified as valid JARs with
  `Main-Class` manifests (the full-matrix run also produced them).
- The C# `linux-x64` apphost and DLL were executed with the .NET 8 runtime and printed the expected
  greeting. The `linux-arm64` RID artifact was inspected with `file`/`readelf` and is an ARM aarch64
  apphost plus architecture-neutral DLL; it was not executed because no arm64 host is available.
- The cross-target artifacts were inspected with `file`/`readelf`: Rust and C# apphosts are ARM aarch64,
  Go is a statically linked ARM aarch64 executable, and the Rust musl binary is a static-pie x86-64
  executable that was executed locally.
- `compiler status`, `logs`, `download`, `clean`, `languages`, `version`, `config` and
  `proxy enable|disable|status` were exercised manually; the Cargo proxy forwarded `cargo build --release`
  to Compiler Lite and copied the verified binary into `./target/release/`.
- The unauthenticated path was verified with an empty `GH_CONFIG_DIR`; it prints the documented
  `GitHub authentication required.` instructions and exits before uploading anything.

Validation used portable Temurin JRE and .NET runtimes only to execute downloaded artifacts. They are not
requirements of Compiler Lite itself.

### Not exercised end-to-end

- C/C++ cross toolchains and Swift cross builds (not implemented; only Rust and Go cross-targets are
  supported).
- C# RIDs other than `linux-x64` and `linux-arm64`, and execution of the arm64 apphost on arm64 hardware.
- Gradle/Maven wrapper scripts (`./gradlew`, `./mvnw`); the fixtures use the runner's system Gradle/Maven.
- Nuitka with non-trivial third-party dependencies; the fixture is a single-file program.
- C# `apphost` execution on a machine with a .NET runtime older than 8.0.

The implementation follows the adapter scripts in `.github/scripts/` and the workflows in
`.github/workflows/`; adapters fail the build when no artifact is produced rather than faking success.
