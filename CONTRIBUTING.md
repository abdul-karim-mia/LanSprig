# Contributing

Use GitHub Issues and focused pull requests. Reproduce bugs with synthetic files and never commit live share URLs, private paths or credentials.

Install stable Rust and native build tools. Windows needs MSVC and the Windows SDK; macOS needs Xcode tools; Linux needs pkg-config, libxkbcommon-dev, libdbus-1-dev and libwayland-dev. Run cargo fmt --all -- --check, cargo test --locked, node tests/app-links.cjs and cargo build --release --locked. Include manual platform checks. Keep the executable lightweight and avoid default telemetry.

Release: update Cargo.toml version and lockfile, then push a matching vX.Y.Z tag. The Package releases workflow tests and packages Windows, macOS and Linux for x64 and ARM64, generates checksums and creates a draft prerelease. Review and publish explicitly. macOS and Linux desktop support is not fully verified. Contributions use MIT; dependencies retain their licenses.