# Compact Universal Hint System (`.cuhs`) — Rust Workspace

Multi-crate Rust workspace implementing the 8-step `.cuhs` converter, reader, terminal CLIs, PSP viewer, and Nintendo 3DS viewer.

## Crates & Apps

- `crates/cuhs-format`: `#![no_std]` binary specification (`CUHS` header, 2-layer TOC, flat node table)
- `crates/cuhs-converter` (Step 1): `#![no_std]` + `alloc` UHS88a/95a decrypter & `.cuhs` encoder
- `crates/cuhs-convert-cli` (Step 2): `cuhs-convert <input.uhs> [output.cuhs]`
- `crates/cuhs-reader` (Step 3): `#![no_std]` + `alloc` seekable `.cuhs` reader & session state
- `crates/cuhs-view-cli` (Step 4): `cuhs-view <guide.cuhs>` (Index, Arrow keys, `Esc`/`q` exit)
- `apps/cuhs-psp` (Steps 5–6): `cargo-psp` (`EBOOT.PBP`, `O`/`X` system button assign, confirm + progress bar)
- `apps/cuhs-3ds` (Steps 7–8): `cargo-3ds` (`.3dsx`, dual-screen reader, confirm + progress bar)

## Push to GitHub (Triggers CI for CLIs, PSP & 3DS)

1. Download `cuhs-rust-workspace.zip` from the web workbench and unzip it.
2. Create an empty GitHub repository, then run inside `cuhs-rust-workspace/`:

```bash
git init -b main
git add .
git commit -m "feat: initial CUHS Rust workspace and CI"
git remote add origin https://github.com/<your-user>/<your-repo>.git
git push -u origin main
```

GitHub Actions (`.github/workflows/ci.yml`) will automatically build:
- `cuhs-convert` and `cuhs-view` for Linux, macOS, and Windows
- `EBOOT.PBP` via `cargo-psp`
- `cuhs-3ds.3dsx` via `cargo-3ds` inside `devkitpro/devkitarm:latest`

To create a GitHub Release with all compiled binaries attached automatically, push a `v*` tag:

```bash
git tag v0.1.0
git push origin v0.1.0
```
