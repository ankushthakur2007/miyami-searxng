# Contributing

Build with the Rust 1.99 toolchain or the containerized development helper. Use the locked dependency graph for reproducible checks.

```bash
./build.sh fmt --all -- --check
./build.sh clippy --workspace --all-targets --locked -- -D warnings
./build.sh test --workspace --locked
./build.sh build --release --locked
```

Engine implementations should preserve upstream provider semantics where applicable, use bounded timeouts and provide deterministic offline request/parser fixtures. Add narrowly scoped regressions for changed behavior. Avoid including credentials or private instance configuration in fixtures and deployment examples.

Submit focused pull requests explaining behavior, configuration or compatibility changes. CI runs formatting, Clippy, locked tests, dependency advisory checks, workflow linting and the source container build. Advanced CodeQL and Trivy analyses report to the GitHub Security tab. Release tags must match the workspace version.
