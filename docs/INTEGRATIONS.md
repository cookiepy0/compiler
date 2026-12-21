# Integrations with local build tools

Compiler Lite is primarily `compiler build .`. Integrating external tools transparently is only possible
where the tool exposes an official extension point. This document is explicit about what is real and what
is not.

## Compatibility matrix

| Tool | Transparent interception | Mechanism / alternative | Status |
|------|--------------------------|-------------------------|--------|
| Cargo (`cargo build`, `cargo b`) | Yes (opt-in) | `compiler proxy enable` installs a `cargo` shim in `~/.local/share/compiler/proxy/bin`, prepended to `PATH` by an explicit `compiler proxy enable`; the shim forwards `build`/`b` to `compiler proxy exec cargo`, preserving `--release`, `--profile`, `--target`, `--features`, `--package`, `--bin`, `--example`, `--lib`, `--locked`, `--offline`, `--all-features`, `--no-default-features`, `--jobs`, `--color`, `--quiet`, `--verbose`, `--target-dir` | Implemented and exercised by the CLI |
| Cargo other subcommands (`run`, `test`, `check`, `install`, `publish`, ...) | No | Passed through unchanged to the real Cargo | By design |
| Cargo flags not understood by the proxy (workspace selection, positional args, ...) | No | Falls back to local Cargo with a notice; exit code preserved | By design |
| GCC / Clang | No universal protocol | `compiler build . --language c -- CC=clang` (the adapter selects the compiler; no local `gcc` shim) | Supported through `compiler build` |
| G++ / Clang++ | No universal protocol | `compiler build . --language cpp -- CXX=clang++` | Supported through `compiler build` |
| CMake | No remote compiler protocol | `compiler build . --language cpp` (CMake configure+build runs remotely) | Supported through `compiler build` |
| Make | No remote compiler protocol | `compiler build . --language c` (Make runs remotely) | Supported through `compiler build` |
| Maven / Gradle | No remote compiler protocol | `compiler build . --language java|kotlin`; `./mvnw` and `./gradlew` are preferred when present | Supported through `compiler build` |
| Go | No | `compiler build . --language go`, `--target linux/arm64` | Supported through `compiler build` |
| Bun | No | `compiler build . --language bun`, `--target linux/arm64` (or other Bun compile targets) | Supported through `compiler build` |
| .NET CLI | No | `compiler build . --language csharp`, `--target <rid>` or `-- -r <rid>` | Supported through `compiler build` |
| C/C++ cross toolchains | No | `compiler build . --language c|cpp --target aarch64-linux-gnu` (also `aarch64-linux-musl`; C `x86_64-linux-musl`) | Supported through `compiler build` |

The proxy is never enabled implicitly. `compiler proxy disable` removes the shim and the PATH line from
`~/.bashrc`/`~/.zshrc`; `COMPILER_PROXY_DISABLE=1` bypasses it for a single command. `compiler proxy status`
reports the exact state and reminds that other tools have no universal remote-compiler protocol.

## Cargo proxy details

```bash
compiler proxy enable
cargo build --release --features serde
# -> compiler build . --language rust --release -- --features serde
compiler proxy disable
```

- The shim records the absolute path of the real Cargo and of the `compiler` binary at enable time.
- Arguments are preserved; unknown or unsupported invocations delegate to local Cargo (exit code and logs
  from the local build are preserved).
- On success, files from `./compiler-output/` are copied into `./target/<profile>/` (best effort, executable
  bit set), so tools expecting Cargo's layout can find them. `compiler-output/` remains the verified source
  of truth.
- Debug/release/custom profiles map to `target/debug`, `target/release`, `target/<profile>`.
- Tests, benchmarks, proc-macro builds and build scripts are not run remotely by the proxy; use local Cargo
  for those workflows.

## Why no GCC/CMake "remote compiler" shim

GCC, Clang, CMake and Make do not define a remote-execution protocol, and faking one by wrapping the compiler
binary would silently change semantics (incremental builds, generated files, depfiles, link steps). Instead:

- The whole project is compiled remotely with the native tool (`compiler build .`).
- The adapter supports tool selection and arguments through `--` (`CC=clang`, `CXX=clang++`, CMake flags,
  Make targets).
- The resulting binaries/libraries are verified and downloaded.

This is the same approach used by remote build systems that do not claim universal compiler interception.

## Exit codes

- `0`: build succeeded, artifact verified and imported.
- `1`: build failed, authentication missing, upload/download/verification error.
- `2`: invalid CLI usage.
- Local fallback preserves the real Cargo exit code.
