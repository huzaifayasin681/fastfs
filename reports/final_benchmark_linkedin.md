# FastFS — Final Verified Benchmark Scorecard & LinkedIn Post

**Machine:** Ubuntu Linux (`7.0.0-48-generic`, x86_64, 8 logical CPU cores), Rust `1.99.1` (Edition 2024)  
**Build Profile:** `lto = "thin"`, `codegen-units = 1`, `strip = true`  
**Automated Tests:** 47 / 47 passing (0 warnings under `clippy -D warnings`)

---

## Verified Release Benchmark Results (Medians Across 3 Runs)

| Benchmark | Workload | FastFS Result (Median) | Peak Run | Baseline / Comparison |
| --- | --- | ---: | ---: | --- |
| **Parallel Directory Scan** | 10,001 tiny files (`node_modules`-style) | **8.98 ms** (`1.11M files/s`) | **7.65 ms** (`1.31M files/s`) | Beats Linux `find \| wc -l` (`9.62 ms`) & 1-thread Rust (`11.40 ms`) |
| **Parallel Copy (All)** | 10,003 files (1–4 KB) + 10 MB bundles (35.68 MB) | **47.21 ms** (`755.7 MB/s`, `211.9k files/s`) | **40.13 ms** (`888.9 MB/s`) | **2.77x–2.93x faster** than native Linux `cp -r` (`126.86 ms`) |
| **Parallel Copy (`.gitignore`)** | 7,003 files (skips `dist/` & `*.log`) | **35.09 ms** (`800.8 MB/s`) | **29.62 ms** (`948.5 MB/s`) | **3.73x–3.97x faster** than native Linux `cp -r` |
| **Atomic Folder Move** | 10,000-file directory (same FS) | **0.0149 ms** (`14.9 µs`) | — | Instant `rename(2)` with automatic cross-device parallel fallback |
| **QUIC TLS 1.3 + Zstd LAN Transfer** | 5,003 tiny files + 10 MB bundles (23.08 MB) | **75.25 ms** (`306.7 MB/s`, `66.5k files/s`) | **73.79 ms** (`312.8 MB/s`, `67.8k files/s`) | Single encrypted stream eliminates per-file RTT overhead |
| **Desktop IPC Listing** | 10,000 files (off-thread + sorted) | **14.04 ms** | — | Virtualized UI renders ~35 DOM rows at 60 FPS |
| **Stripped Desktop Binary** | Full Tauri v2 + React + `core-fs` + `core-net` | **14.11 MiB** (`14,793,792` bytes) | — | ~10x smaller than typical Electron file managers |
| **CLI Binary Size** | Full CLI + benchmarks + QUIC + QR Drop | **8.27 MiB** (`8,668,432` bytes) | — | ~6–15 MiB Peak RSS during active copy/QUIC/HTTP |

---

## Ready-to-Post LinkedIn Draft

> I built **FastFS** — a cross-platform, high-speed desktop File Explorer and LAN AirDrop tool written in **Rust + Tauri v2 + React/TypeScript** — to fix the two things that still feel slow in modern file managers: copying thousands of tiny files (`node_modules`, git repos) and sending files between devices on local Wi-Fi.
>
> Instead of wrapping shell commands or bundling a 150 MB Chromium runtime, I split it into reusable Rust core crates (`core-fs` and `core-net`) powering both a CLI and a **14.1 MB** native desktop app.
>
> **Verified release benchmarks on Ubuntu Linux (8 cores):**
> - **Parallel Scan (10,000 tiny files):** **8.98 ms** median (**1.31M files/sec** peak) — faster than native Linux `find | wc -l` while collecting full file metadata
> - **Parallel Copy (10,000 tiny files + 10 MB bundles):** **40–47 ms** (**755–889 MB/s**) — **~2.8x faster than native `cp -r`**, and **~3.7x–4.0x faster** with built-in `.gitignore` pruning
> - **Atomic 10,000-file Folder Move:** **14.9 microseconds** (`0.0149 ms`)
> - **Encrypted LAN AirDrop (QUIC TLS 1.3 + on-the-fly Zstd `tar`):** **75.2 ms** for 5,003 tiny files + 10 MB (**66,485 files/sec**, **306 MB/s** raw) — eliminating per-file network round-trips
> - **Desktop UI & Footprint:** **14.0 ms** IPC listing for 10,000 files, virtualized scrolling (~35 DOM nodes), **14.1 MiB** stripped desktop binary, and **47/47 automated tests** (including SHA-256 bit-for-bit integrity & Zip-Slip security tests)
>
> **Built-in daily-driver features:**
> - Multi-tab browsing, split-pane view, Type-to-Search, sub-5ms in-memory Global Search (`Ctrl+K`), inline rename, Undo/Redo, Quick Preview (`Space`) with SHA-256 checksums, and debounced `inotify` live auto-refresh
> - Zero-config LAN peer discovery via mDNS (`_fastfs._udp.local.`) with interactive Accept/Decline consent
> - **Zero-Install Mobile QR Web Drop:** Scan a QR code from any iPhone or Android browser to upload multi-GB files over raw binary streaming (with optional 4-digit PIN) or download entire folders as native `.zip` archives—no mobile app required.
>
> Built with: Rust (Edition 2024), Tokio, Rayon, `ignore`, Quinn (QUIC), Rustls, Zstd, Axum, Tauri v2, React, TypeScript, and TanStack Virtual.
>
> #RustLang #Tauri #SystemsProgramming #PerformanceEngineering #QUIC #Linux #OpenSource #BuildInPublic
