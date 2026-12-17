# CUHS Reader — Universal Hint System for CLI, PSP & Nintendo 3DS

An offline-first **Universal Hint System (`.uhs`)** reader for the **Command Line**, **PlayStation Portable (PSP)**, and **Nintendo 3DS**.

It lets you read spoiler-controlled video game hint guides—revealing one hint at a time from gentle nudges to full solutions—without needing a PC or web browser.

---

## Why `.cuhs`? (Performance & Memory)

Standard `.uhs` files (from [uhs-hints.com](https://www.uhs-hints.com/)) store hints as encrypted, line-oriented text trees. Reading and decrypting large RPG or adventure guides from scratch on slow Memory Sticks or SD cards with limited handheld RAM is slow and makes jumping to later chapters awkward.

To keep handheld reading snappy and lightweight, this project converts `.uhs` files into **Compact Universal Hint System (`.cuhs`)**:
- **Pre-decrypted UTF-8 text** (no cipher math while browsing hints)
- **Embedded 2-layer Table of Contents** (Chapters and Sub-sections) for instant chapter jumping
- **Direct byte-offset seeking** so the PSP and 3DS load only the active section into memory

Both the PSP and 3DS apps can read `.cuhs` directly *and* include a built-in `.uhs` → `.cuhs` converter (they will always ask for confirmation before converting a `.uhs` file on your storage card and show a live progress bar).

---

## Downloads

Pre-built binaries are attached to every tagged **GitHub Release** (`v*`):
- **Command Line (`cuhs-convert`, `cuhs-view`)** — Linux, macOS, and Windows
- **PSP (`EBOOT.PBP`)** — ready for PSP Custom Firmware or PPSSPP
- **Nintendo 3DS (`cuhs-3ds.3dsx` / `cuhs-3ds.smdh`)** — ready for the 3DS Homebrew Launcher

---

## Deploying & Where to Put Guide Files

### 1. Command Line (PC / Mac / Linux)

Convert any `.uhs` file into `.cuhs`:
```bash
cuhs-convert my_game.uhs
# Writes my_game.cuhs (or specify an output path: cuhs-convert in.uhs out.cuhs)
```

Open a `.cuhs` guide in the terminal viewer:
```bash
cuhs-view my_game.cuhs
```
- **Up / Down**: Move through the Table of Contents or hint tree
- **Right / Enter**: Open a section or reveal the next progressive hint
- **Left / Backspace**: Go back up one level
- **Esc / `q`**: Exit

---

### 2. PlayStation Portable (PSP)

1. On your PSP Memory Stick (`ms0:/`), create the app folder and copy `EBOOT.PBP` into it:
   ```text
   ms0:/PSP/GAME/UHSReader/EBOOT.PBP
   ```
2. Create a `guides` subfolder right next to `EBOOT.PBP` and copy your `.cuhs` (or `.uhs`) files there:
   ```text
   ms0:/PSP/GAME/UHSReader/guides/my_game.cuhs
   ```
3. Launch **CUHS Hints Reader** from the PSP XMB Game menu.

**Controls**:
- **D-Pad Up / Down**: Navigate lists
- **Confirm / Back (`X` / `O`)**: Automatically follows your PSP system button assignment (`BUTTON_ASSIGN`, US/EU vs. JP)
- **Triangle (`△`)**: Jump back to the 2-layer Table of Contents at any time

---

### 3. Nintendo 3DS / New 3DS

1. On your 3DS SD card (`sdmc:/`), copy `cuhs-3ds.3dsx` (and optionally `cuhs-3ds.smdh`) into a folder under `/3ds/`:
   ```text
   sdmc:/3ds/cuhs-reader/cuhs-3ds.3dsx
   sdmc:/3ds/cuhs-reader/cuhs-3ds.smdh
   ```
2. Create the guides folder and copy your `.cuhs` (or `.uhs`) files there:
   ```text
   sdmc:/3ds/cuhs-reader/guides/my_game.cuhs
   ```
3. Open **Homebrew Launcher** on your 3DS and launch **CUHS Hints**.

**Controls**:
- **Bottom Screen**: Displays the file chooser, 2-layer Table of Contents, and section tree
- **Top Screen**: Displays progressive hints and conversion progress
- **D-Pad / `A` / `B`**: Navigate, open, and reveal hints one step at a time
- **Select**: Jump back to the Table of Contents
- **Start**: Exit back to the Homebrew Launcher

---

## Building From Source

### Desktop CLIs (`cuhs-convert` & `cuhs-view`)
```bash
cargo test --workspace
cargo build --release --bin cuhs-convert --bin cuhs-view
```

### PSP (`EBOOT.PBP`)
Requires nightly Rust (`rust-src` component) and `cargo-psp`:
```bash
cargo install cargo-psp --locked
cd apps/cuhs-psp
cargo psp --release
```

### Nintendo 3DS (`.3dsx`)
Requires `devkitPro` (`devkitARM`, `3ds-tools`), nightly Rust (`rust-src` component), and `cargo-3ds`:
```bash
cargo install --locked --git https://github.com/rust3ds/cargo-3ds
cd apps/cuhs-3ds
cargo 3ds build --release
```
