# Testing

## Local unit tests

```bash
cargo test
```

Covered without network access:

- SHA-256 known vectors and artifact manifest verification.
- Path traversal / absolute path / empty segment rejection.
- Glob exclusion matching.
- Sensitive-file filtering (`.env`, keys, credentials, keystores) and allowed names.
- Non-Git file collection with excluded directories.

## End-to-end fixtures

`tests/fixtures/` contains real projects:

| Fixture | Language | Expected artifact |
|---------|----------|-------------------|
| `rust-hello` | Rust / Cargo | `rust-hello` ELF binary |
| `c-hello` | C / Make + GCC | `c-hello` ELF binary |
| `cpp-cmake` | C++ / CMake + G++ | `cpp-hello` ELF binary |
| `python-hello` | Python / PyInstaller | `main` one-file executable |
| `java-maven` | Java / Maven | `java-hello-0.1.0.jar` |
| `js-npm` | JavaScript / npm | `.tgz` package + `build-output/dist/index.js` |
| `ts-tsc` | TypeScript / tsc | `.tgz` package + `compiled/dist/index.js` |
| `go-hello` | Go | `go-hello` binary |
| `csharp-hello` | C# / .NET | `app/csharp-hello` (apphost) + `app/*.dll` |

Each end-to-end run performs:

1. Detection and Git analysis.
2. Working-tree packaging (including uncommitted files).
3. Blob/tree/commit upload and workflow dispatch.
4. Run polling and conclusion detection.
5. Log retrieval on failure.
6. Artifact download with `gh run download`.
7. SHA-256 manifest verification and import into `./compiler-output/`.

Run a fixture with:

```bash
compiler build tests/fixtures/rust-hello --release
```

## What was actually executed

See the repository's Actions runs for the `Compiler Lite` workflow. Successful runs have a
`compiler-build-*` artifact containing `MANIFEST.sha256`; failures are surfaced with their logs.
`docs/TESTING.md` is updated with the result matrix after each validation round; claims of support are
only made for adapters that produced a verified artifact end to end.

## CI

`.github/workflows/release.yml` runs `cargo test --locked`, builds the release binary, smoke-tests
`compiler version`, `compiler languages` and `compiler config path`, and uploads the binary artifact.
