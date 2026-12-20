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
| `c-hello` | C / Make + GCC | `make` with baseline x86-64 flags | `c-hello` ELF binary | PASS |
| `cpp-cmake` | C++ / CMake + G++ | `cmake` configure + build | `cpp-hello` ELF binary | PASS |
| `python-hello` | Python / PyInstaller | portable python-build-standalone 3.11 + `--onefile` | `python-hello` executable | PASS |
| `java-maven` | Java / Maven | `mvn package` | `java-hello-0.1.0.jar` | PASS |
| `js-npm` | JavaScript / npm | `npm run build` + `npm pack` | `js-hello-0.1.0.tgz`, `build-output/dist/index.js` | PASS |
| `ts-tsc` | TypeScript / tsc | `tsc` + `npm pack` | `ts-hello-0.1.0.tgz`, `compiled/dist/index.js` | PASS |
| `go-hello` | Go | `go build` | `go-hello` ELF binary | PASS |
| `csharp-hello` | C# / .NET | `dotnet publish` | `app/csharp-hello` apphost + DLLs | PASS |
| `kotlin-hello` | Kotlin | `kotlinc -include-runtime` | `kotlin-hello.jar` | PASS |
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

### What was actually executed

- All 15 fixtures above were built end-to-end through `cookiepy0/compiler` on GitHub Actions, downloaded
  with `gh run download`, verified against `MANIFEST.sha256`, and imported by the CLI.
- The native executable artifacts (Rust, C, C++, Python, Go, Swift, Zig, Dart) were executed on the local
  Arch Linux x86_64 host (an older x86-64 CPU without x86-64-v3) and printed their expected greetings.
- The Node.js artifacts (JavaScript, TypeScript) were executed with local `node` and printed their greetings.
- Java/Kotlin/C# artifacts were verified as present and non-empty; no local JVM/.NET runtime is installed
  on the test host to execute them. PHP/Ruby produce deployable packages (`.tar.gz` / `.gem`) rather than
  executables.
- `compiler status`, `logs`, `download`, `clean`, `languages`, `version`, `config` and
  `proxy enable|disable|status` were exercised manually; the Cargo proxy forwarded `cargo build --release`
  to Compiler Lite and copied the verified binary into `./target/release/`.
- The unauthenticated path was verified with an empty `GH_CONFIG_DIR`; it prints the documented
  `GitHub authentication required.` instructions and exits before uploading anything.

### Not exercised end-to-end (implemented code paths, not claimed as validated)

- Python Nuitka mode (`-- nuitka`).
- Java/Kotlin Gradle paths (fixtures use Maven and `kotlinc`; Gradle scripts exist in the workflows).
- C with CMake and C++ with Make (fixtures exercise C/Make and C++/CMake).
- Dart JavaScript output (`-- js`).
- Cross-compilation targets (`--target`), custom Cargo profiles beyond debug/release, and C# RIDs.
- C# `apphost` execution on a machine with .NET (artifact presence was verified only).

The implementation follows the adapter scripts in `.github/scripts/` and the workflows in
`.github/workflows/`; adapters fail the build when no artifact is produced rather than faking success.
