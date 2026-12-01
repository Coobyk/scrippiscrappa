# AGENTS.md - scrippiscrappa

A fast, concurrent website scraper written in Rust.

## Project Overview

- **Language**: Rust (Edition 2021)
- **Build System**: Cargo
- **Primary Dependencies**: clap, reqwest, tokio, scraper, url, anyhow, zip; the desktop app uses Rune
- **Workspace members**: root CLI/library crate and `desktop/`

## Build Commands

```bash
# Build debug
cargo build

# Build release
cargo build --release

# Build with locked dependencies (recommended for CI)
cargo build --release --locked

# Run
cargo run --release -- [args]

# Clean build artifacts
cargo clean
```

## Testing

The scraper library has unit and local HTTP integration tests:

```bash
# Run all tests
cargo test --locked

# Run a single test
cargo test test_name_here

# Run tests with output
cargo test -- --nocapture

# Run tests and watch for changes (requires cargo-watch)
cargo watch -x test
```

## Linting & Formatting

```bash
# Format code
cargo fmt

# Check formatting (CI uses this)
cargo fmt -- --check

# Clippy lints
cargo clippy --all-targets -- -D warnings

# All checks (format, clippy, tests)
cargo fmt && cargo clippy --all-targets && cargo test
```

## Code Style Guidelines

### General Conventions

- Follow [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
- Use Rust Edition 2021 features
- Target MSRV (Minimum Supported Rust Version): stable

### Naming Conventions

| Element | Convention | Example |
|---------|------------|---------|
| Functions | snake_case | `extract_links`, `fmt_size` |
| Variables | snake_case | `start_url`, `out_dir` |
| Types/Enums | PascalCase | `UrlType`, `CrawlState`, `Stats` |
| Constants | SCREAMING_SNAKE_CASE | `BOLD`, `GREEN`, `RESET` |
| Modules | snake_case | `mod example_module` |

### Imports

- Group imports by external crate, then standard library, then local
- Use `use` statements for frequently used items
- Prefer absolute paths with crate name for clarity in deeply nested code

```rust
// Ordering: std → external crates → local
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Parser;
use scraper::{Html, Selector};
use tokio::fs;
```

### Error Handling

- Use `anyhow::Result<T>` for application-level errors
- Use `.context()` for adding context to errors
- Use `?` operator consistently
- Never silently ignore errors with `_`

```rust
// Good
fn normalize_url(input: &str) -> Result<String> {
    let s = format!("https://{}", input);
    Ok(url::Url::parse(&s).context("Invalid URL")?.to_string())
}

// Bad - ignores potential error
let host = url.host_str().unwrap_or("unknown");
```

### Async Code

- Use `tokio` for async runtime (already configured with `features = ["full"]`)
- Use `tokio::sync::Mutex` for async mutexes
- Use `std::sync::Mutex` only for non-async contexts
- Always handle `.await` results properly

```rust
// Good
let mut v = s.visited.lock().await;
if v.insert(link.clone()) {
    drop(v);
    enqueue(link, depth+1, md, &s, &tx, nl);
}
```

### Types

- Prefer explicit types for public API parameters
- Use atomic types for shared counters (`AtomicU64`, `AtomicUsize`)
- Use `Ordering::Relaxed` for simple counters (sufficient for statistics)
- Use `Arc<Mutex<T>>` or `Arc<Semaphore>` for shared state

### Formatting Rules

- 4 spaces for indentation
- Max line length: 100 characters (soft guideline)
- No trailing whitespace
- One blank line between function definitions
- Align struct literals and match arms when it aids readability

### Documentation

- Document public functions with doc comments
- Keep comments concise and meaningful
- Avoid obvious comments (e.g., `// Increment counter` for `counter += 1`)

## Project Structure

```
src/
  lib.rs           # Reusable scraper engine, events, progress, tests
  main.rs          # Thin CLI wrapper around the library
desktop/
  src/main.rs      # Native Rune desktop app
winui/
  Scrippiscrappa.WinUI/   # Native WinUI 3 desktop app (C#/.NET, Windows-only)
  Scrippiscrappa.Engine/  # Shared engine-process integration (NDJSON protocol)
  Scrippiscrappa.SmokeTest/ # Headless engine-integration smoke test
packaging/
  windows/installer/     # Independent Rust self-extracting installer workspace
  windows/               # Windows installer/icon packaging scripts and .ico
  macos/make-dmg.sh      # macOS .app + .dmg packaging for the Rune app
Cargo.toml         # Workspace and shared package config
.github/workflows/ # CI/CD pipeline
```

## Machine integration (`--json` mode)

The CLI supports `--json`: NDJSON crawl events on stdout (`started`, `phase`,
`item`, `progress`, `transfer`, `map_written`, `archive`, `finished`) for
embedding the engine in other apps. Write any line to the child's stdin (or
close stdin) to cancel gracefully — keep stdin open for the crawl's lifetime
since EOF acts as a dead man's switch. The WinUI app drives the engine this way;
when spawning it from a GUI process always use hidden-process flags
(`CreateNoWindow`) or a console window pops up.

## WinUI app

Build and run (requires .NET SDK 10 + Windows App SDK 1.8 runtime, Windows-only):

```
cargo build --release --locked   # engine must exist first
dotnet build winui/Scrippiscrappa.WinUI.slnx
dotnet run --project winui/Scrippiscrappa.WinUI/Scrippiscrappa.WinUI.csproj
```

Desktop verification:

```bash
cargo run -p scrippiscrappa-desktop
target/debug/scrippiscrappa-desktop.exe --scene running --snap shot.png --settle
target/debug/scrippiscrappa-desktop.exe --list-scenes
```

## OS installer packaging

The Windows installer tooling is deliberately independent from the main Cargo workspace. Build and check it with its own manifest:

```bash
cargo build --release --locked --manifest-path packaging/windows/installer/Cargo.toml
cargo test --locked --manifest-path packaging/windows/installer/Cargo.toml
cargo clippy --all-targets --locked --manifest-path packaging/windows/installer/Cargo.toml -- -D warnings
```

`packaging/windows/scrippiscrappa.ico` is committed and can be regenerated locally on Windows with `packaging/windows/make-icon.ps1`; CI must not depend on icon-conversion tooling. After building the CLI, desktop app, and installer tools, the Windows packaging script publishes WinUI and creates setup executables, portable executables, and MSIs in `dist/`:

```powershell
dotnet tool install --global wix --version 4.0.6
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/windows/build-windows-installers.ps1 -Version 0.2.1
```

The portable executables support a non-interactive verification mode, for example `scrippiscrappa-desktop-portable-0.2.1.exe --extract-only <dir>`. On macOS runners, `packaging/macos/make-dmg.sh <version> <desktop-binary> <output.dmg>` builds the `scrippiscrappa.app` bundle, generates the `.icns` with `sips`/`iconutil`, and creates the DMG with `hdiutil`.

## CI/CD

`.github/workflows/build.yml` is the single CI/CD pipeline. On pushes to `main` and pull requests it checks formatting, clippy, and the workspace test suite on Ubuntu. On pushes to `main` and `v*` tags it also builds release archives for:

- the CLI on Windows x64, Linux x64, macOS x64, and macOS arm64
- the Rune desktop app on the same four operating-system/architecture combinations
- the self-contained WinUI 3 app on Windows x64
- Windows setup executables, portable executables, and MSIs for both GUI apps
- macOS DMGs for the Rune desktop app on x64 and arm64

Raw archives are uploaded as workflow artifacts and named
`scrippiscrappa-<version>-<os>-<arch>.zip` (Windows) or `.tar.gz` (Unix) for the CLI,
`scrippiscrappa-desktop-<version>-<os>-<arch>.zip`/`.tar.gz` for the Rune app, and
`scrippiscrappa-winui-<version>-windows-x64.zip` for the WinUI publish output. Installer artifacts are named
`scrippiscrappa-winui-setup-<version>.exe`, `scrippiscrappa-winui-portable-<version>.exe`,
`scrippiscrappa-winui-<version>.msi`, `scrippiscrappa-desktop-setup-<version>.exe`,
`scrippiscrappa-desktop-portable-<version>.exe`, `scrippiscrappa-desktop-<version>.msi`, and
`scrippiscrappa-desktop-<version>-macos-<arch>.dmg`. `<version>` is the tag without its leading
`v` for tag builds, or `dev` for branch builds. Branch-build MSIs still use the numeric crate
version internally because Windows Installer requires numeric product versions.

Linux GUI jobs install the system Wayland/X11 development packages needed by the Rune/winit
dependency stack before compiling. The macOS x64 job uses the `macos-15-intel` runner because
GitHub retired `macos-13`. macOS jobs package the DMG immediately after building the desktop
binary. The Windows installer job builds the Rust engine, desktop app, and independent installer
workspace first, then publishes WinUI with `WindowsAppSDKSelfContained=true` and runs
`packaging/windows/build-windows-installers.ps1`. The packaging script copies `scrippiscrappa.exe`
into the WinUI payload, prunes non-en-US Windows App SDK satellite locale folders in the installer
copy, and uses the WiX v4 dotnet tool for both MSIs. The raw WinUI zip is still produced from the
unpruned publish tree.

To cut a release:

1. Bump the crate versions (`Cargo.toml`, `desktop/Cargo.toml`, and `packaging/windows/installer/Cargo.toml`) and refresh both Cargo lockfiles.
2. Commit and push the change to `main`.
3. Create and push a matching tag, for example `git tag v0.2.1 && git push origin v0.2.1`.

Tag pushes build every archive and installer, then the release job creates a GitHub Release named
after the tag with generated release notes and all platform artifacts attached. Only the release
job has `contents: write` permission.

## CLI Design (clap)

- Use `#[derive(Parser)]` derive macro
- Use kebab-case for CLI arguments (`--no-limits`, `--archive-7z`)
- Provide sensible defaults
- Include help descriptions for all options

## Performance Considerations

- Use connection pooling via `reqwest::Client`
- Limit concurrency with `Semaphore`
- Track statistics with atomics to avoid locks
- Use `std::io::Write` for stderr output (faster than println!)

## Git Workflow

- Commits should pass `cargo fmt` and `cargo clippy`
- Use `--locked` flag for reproducible builds in CI
- Target: `main` branch for PRs

## Dependencies Management

- Use version constraints in Cargo.toml (e.g., `version = "4"`)
- Run `cargo update` to update dependencies
- Test with `--locked` before releasing
