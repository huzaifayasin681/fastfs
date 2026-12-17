<div align="center">
  <img src="apps/desktop/src-tauri/icons/icon.svg" alt="FastFS Logo" width="96" height="96" />
  <h1>FastFS</h1>
  <p><strong>A blazing-fast, native Rust File Explorer with built-in LAN QUIC AirDrop, Zero-Install Mobile QR Drop, Viewer & Parallel Image Converter.</strong></p>

  <p>
    <img src="https://img.shields.io/badge/Rust-Edition%202024-orange?logo=rust" alt="Rust Edition 2024" />
    <img src="https://img.shields.io/badge/Tauri-v2-24C8DB?logo=tauri" alt="Tauri v2" />
    <img src="https://img.shields.io/badge/Linux%20.deb-7.69%20MiB-2563eb" alt="Linux .deb size" />
    <img src="https://img.shields.io/badge/fastfsd%20Daemon-8.1%20MiB%20RAM-22c55e" alt="fastfsd RAM" />
    <img src="https://img.shields.io/badge/Tests-61%2F61%20Passing-22c55e" alt="Tests Passing" />
    <img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License" />
  </p>
</div>

<p align="center">
  <img src="docs/screenshot-main.png" alt="FastFS Desktop File Explorer" width="100%" />
</p>

<details>
  <summary><strong>More Screenshots (Disk Usage Analyzer)</strong></summary>
  <br />
  <p align="center">
    <img src="docs/screenshot-disk-usage.png" alt="FastFS Disk Usage Analyzer" width="100%" />
  </p>
</details>

---

## Why FastFS?

Modern desktop file managers still struggle with two everyday tasks:
1. **Tiny-file workloads** (`node_modules`, Git repos, datasets) stall single-threaded copy loops and freeze folder views.
2. **Moving files between devices on local Wi-Fi** still requires clunky cloud uploads, cables, or installing apps on every phone.

**FastFS** solves both using a lean, reusable Rust core (`core-fs`, `core-net`, `core-media`) powering a **7.38 MiB `.deb`** native Tauri v2 desktop app and a standalone CLI.

---

## Verified Release Benchmarks

Measured on Ubuntu Linux (`x86_64`, 8 logical cores, Rust `1.99.1`, `lto = "thin"`, `strip = true`, medians across 3 release runs):

| Benchmark | Workload | FastFS Result | Baseline Comparison |
| :--- | :--- | ---: | :--- |
| **Parallel Directory Scan** | 10,001 tiny files (`node_modules`-style) | **8.98 ms** (`1.11M files/s`) | Faster than Linux `find \| wc -l` (`9.62 ms`) while collecting full metadata |
| **Parallel Copy (All)** | 10,003 tiny files + 10 MB bundles | **47.21 ms** (`755.7 MB/s`) | **2.77x–2.93x faster** than native Linux `cp -r` (`126.86 ms`) |
| **Parallel Copy (`.gitignore`)** | Skips `dist/` & `*.log` automatically | **35.09 ms** (`800.8 MB/s`) | **3.73x–3.97x faster** than `cp -r` |
| **Atomic Folder Move** | 10,000-file folder (same mount) | **0.0149 ms** (`14.9 µs`) | Instant `rename(2)` with cross-device parallel fallback |
| **LAN QUIC + Zstd AirDrop** | 5,003 tiny files + 10 MB bundles (TLS 1.3) | **75.25 ms** (`306.7 MB/s`, `66.5k files/s`) | Single encrypted stream — zero per-file RTT overhead |
| **Desktop IPC Listing** | 10,000 files sorted off-thread | **14.04 ms** | Virtualized scroll (~35 DOM nodes at locked 60 FPS) |
| **Ubuntu `.deb` Installer** | Full Desktop App + Viewer + Converter + AirDrop | **7.38 MiB** | ~15–20x smaller than Electron file managers |

> Full phase-by-phase verification reports are archived in [`reports/`](reports/).

---

## Key Features

### High-Speed File Management
- **Parallel Copy & `.gitignore`-Aware Paste:** Multi-threaded `rayon` engine using Linux `copy_file_range` zero-copy with live streaming progress, cancellation, and conflict resolution (*Replace / Skip / Keep Both*).
- **Daily-Driver Desktop UX:** Multi-tabs (`Ctrl+T`), Split Pane (`F3`), Inspector (`Ctrl+I`), List & Thumbnail Grid views, Drag-and-Drop, Marquee drag-selection, inline rename (`F2`), Undo/Redo (`Ctrl+Z`), OS Trash, Pinned Bookmarks, and debounced `inotify` live auto-refresh.
- **Instant Search (`Ctrl+K`):** Type-to-Search in the current folder, sub-5ms recursive filename search, plus **Parallel Content Search** (*Inside Files* mode, `ripgrep`-style respecting `.gitignore` and skipping binaries).
- **Developer & Security Power Tools:**
  - **Git Status Badges & Branch Pill** — auto-detects Git repos, shows active branch and `M`/`U`/`A` file indicators off-thread.
  - **Built-in File Diff Viewer** — select any 2 files → Right-click → *Compare / Diff Files*.
  - **Authenticated File Encryption (`.fastfs.enc`)** — PBKDF2-HMAC-SHA256 + AES-256-GCM one-click file lock/unlock.
  - **Disk Usage Analyzer** — parallel subfolder size breakdown + Top 20 Largest Files.
  - **3-Stage Duplicate File Finder** — size grouping → 8 KB partial hash → parallel SHA-256 verification with one-click Trash Extras.
  - **Batch Rename**, **Built-in ZIP/TAR Compress & Extract**, **Open Terminal Here** & **Open in VS Code / Cursor**.

### Zero-Compromise Built-in Viewer & Parallel Image Converter
- **Direct Disk Streaming (No Base64 IPC):** Images, PDFs, audio, and video stream directly via Tauri's asset protocol.
- **Lazy-Loaded Viewers:** Markdown (`Rendered / Raw`), PDF (`pdfjs-dist` with page jump & native touchpad pinch-zoom), Images (zoom, drag-to-pan, rotate, `←`/`→` folder browse), syntax-highlighted Code, and HTML5 Audio/Video — **0 ms startup overhead** when closed.
- **Parallel Rust Image Converter (`core-media`):** Batch convert across all CPU cores to **WebP, JPG, PNG, BMP, ICO, GIF, TIFF** with quality slider, aspect-preserving downscale, automatic EXIF/GPS stripping, size-savings report, and **Combine Images to PDF**.

### Ubuntu ↔ Android (Pixel 9) Ecosystem Daemon (`fastfsd`)
- **8.1 MiB Background Daemon (`systemd --user`):** Runs silently on login (`fastfsd.service`) keeping QUIC AirDrop, mDNS discovery, and the authenticated **HMAC-SHA256 Continuity Hub** alive 24/7 even when the desktop window is closed.
- **Pixel 9 / Android Continuity Hub:** One-time QR pairing for **Universal Clipboard**, **Automatic 2FA / OTP Forwarding**, **Browser Link Handoff**, **Desktop Notification Mirroring**, **Incoming Call Auto-Pause (MPRIS)**, and **Media / Volume / Lock Remote**.
- **Built-in Pixel 9 ADB Bridge:** Live battery/storage telemetry, one-click **Wireless ADB**, low-latency **Screen Mirroring (`scrcpy`)**, **Grab Screenshot → Ubuntu Clipboard (`Ctrl+V`)**, **Incremental Camera Roll Sync**, wireless `/sdcard` browsing, **One-Click APK Install**, **Find / Ring Pixel**, and **Live Logcat**.
- **Flutter Android Companion App (`apps/android-companion/`):** Ready-to-build Material 3 dark-graphite companion app for Pixel 9.

### LAN AirDrop & Zero-Install Mobile QR Drop
- **Zero-Config LAN AirDrop:** Automatic mDNS peer discovery (`_fastfs._udp.local.`) + encrypted **QUIC (TLS 1.3)** streaming Zstd `tar` transfers with interactive Accept/Decline consent modal.
- **Zero-Install Mobile QR Web Drop:** Scan a QR code from any iPhone or Android browser on the same Wi-Fi (or offline hotspot) to upload multi-GB files via raw binary streaming (optional 4-digit PIN), download folders as native `.zip` archives, or exchange **LAN Clipboard / Text Snippets** instantaneously.

---

## Architecture

```text
file-explorer/
├── crates/
│   ├── core-fs/        # Parallel scanner, zero-copy copier, search index, archive, disk usage, duplicates
│   ├── core-net/       # mDNS discovery, QUIC TLS 1.3 + Zstd streaming, Axum QR Web Drop server
│   ├── core-media/     # Parallel Rust image converter (7 formats) & pure-Rust multi-image PDF builder
│   ├── fastfsd/        # 8.1 MiB Ubuntu systemd background daemon & Pixel 9 ADB/Continuity bridge
│   └── cli-bench/      # Production CLI (copy, scan, discover, send, receive, web-drop, benchmarks)
├── apps/
│   ├── desktop/        # Tauri v2 + React 19 + TypeScript + Tailwind v4 + TanStack Virtual desktop app
│   └── android-companion/ # Flutter Android (Pixel 9) Continuity Companion app
└── reports/            # Phase 1–10 verification reports & benchmark logs
```

---

## Quick Start

### Option 1: Install `.deb` on Ubuntu / Debian
Download the latest `FastFS_0.1.0_amd64.deb` from [**Releases**](https://github.com/huzaifayasin681/fastfs/releases) and run:
```bash
sudo apt install ./FastFS_0.1.0_amd64.deb
```

### Option 2: Build from Source (Linux)
```bash
# 1. Install Ubuntu system dependencies for Tauri v2
sudo apt update && sudo apt install -y \
  libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev

# 2. Clone & run tests
git clone https://github.com/huzaifayasin681/fastfs.git
cd fastfs
cargo test --workspace

# 3. Build Desktop Release (.deb)
cd apps/desktop
npm install
npm run tauri build -- --bundles deb
```

### Option 3: Use the High-Speed CLI (`cli-bench`)
```bash
cargo build --release -p cli-bench

# Parallel copy with live progress bar (respecting .gitignore)
./target/release/cli-bench copy ./my-repo ./backup --ignore

# Run the 10,000-file copy & QUIC benchmarks on your machine
./target/release/cli-bench bench-copy --files 10000
./target/release/cli-bench bench-quic --files 5000
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Space` | Quick View (Image / PDF / Markdown / Code / Media) |
| `Ctrl+K` | Global Recursive Rust Search |
| `Ctrl+F` / Type anywhere | Instant Filter / Type-to-Search |
| `Ctrl+T` / `Ctrl+W` | New Tab / Close Tab |
| `F3` / `Ctrl+I` | Toggle Split Pane / Inspector Panel |
| `F2` / `Ctrl+Shift+N` | Inline Rename / New Folder |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy / Cut / Paste |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo |
| `Alt+←` / `Alt+→` / `Backspace` | Back / Forward / Parent Folder |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom Folder/File View (or Pinch on Touchpad) |

---

## License

Dual-licensed under [MIT](LICENSE) or Apache-2.0 at your option.

---

<p align="center">
  If you find <strong>FastFS</strong> useful or interesting, consider giving it a ⭐ on GitHub!
</p>
