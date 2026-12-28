# Build and package

Build on Windows x64 with Rust 1.95 or later (`x86_64-pc-windows-msvc`), MSVC Build
Tools and a Windows SDK with `rc.exe`. Use the checked-in `Cargo.lock`.
Keep this workspace next to its parent project's `vendor/tools`,
`NetworkTunnel.ico`, and `THIRD-PARTY-NOTICES.txt`.

From `rust-native`:

```text
cargo xtask verify-tools
cargo xtask test
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask all
```

`cargo xtask fetch-tools` downloads only missing or invalid packages from
the original pinned URLs. It checks the archive and individual files before
replacing vendored files. Normal builds verify the local inputs and do not
download tools. `cargo xtask test` builds the fake backend before running the
workspace tests. `cargo xtask dist` stages the portable app only; use
`cargo xtask all` to rebuild both the app and its matching setup executable.
The release executables are unsigned. Release builds use the Windows GUI
subsystem and embed the original icon and version information.
