# Phase 1 Verification & Baseline Report

**Project:** Cross-Platform High-Speed File Explorer (`core-fs` + `core-net` + `cli-bench`)  
**Phase:** Phase 1 — Cargo Workspace, Core Skeleton, Verification Suite & Baseline Report  
**Date:** 2026-12-15  
**Status:** PASS (All verification gates green)

---

## 1. Environment Info

| Metric | Value |
| --- | --- |
| **Rust Compiler (`rustc`)** | `rustc 1.99.1 (58cf8f9c3 2026-10-13)` |
| **Cargo (`cargo`)** | `cargo 1.99.1 (5f94df478 2026-08-27)` |
| **Rust Edition / Resolver** | `edition = "2024"`, `resolver = "2"` |
| **OS / Kernel** | `Linux huzaifa-Latitude-3510 7.0.0-48-generic #48-Ubuntu SMP PREEMPT_DYNAMIC Wed Dec 2 13:12:37 UTC 2026 x86_64 GNU/Linux` |
| **CPU Cores (`nproc`)** | `8` logical cores |
| **Linux `copy_file_range`** | Available at compile time (`cfg!(target_os = "linux") == true`) |

---

## 2. Project Tree

```text
.
├── .gitignore
├── Cargo.lock
├── Cargo.toml
├── crates
│   ├── cli-bench
│   │   ├── Cargo.toml
│   │   ├── src
│   │   │   └── main.rs
│   │   └── tests
│   │       └── cli_smoke.rs
│   ├── core-fs
│   │   ├── Cargo.toml
│   │   └── src
│   │       └── lib.rs
│   └── core-net
│       ├── Cargo.toml
│       └── src
│           └── lib.rs
└── reports
    └── phase_1_report.md
```

---

## 3. Verification Gates Table

| Gate | Command | Status | Details |
| --- | --- | --- | --- |
| **Formatting** | `cargo fmt --all -- --check` | **PASS** | Ran `cargo fmt --all` to wrap long assertion lines, then verified zero diffs. |
| **Linting** | `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** | 0 warnings, 0 errors across all crates and test targets. |
| **Unit & Integration Tests** | `cargo test --workspace` | **PASS** | 6/6 tests passed (`core-fs`: 3 unit, `core-net`: 2 unit, `cli-bench`: 1 integration). |
| **Release Build** | `cargo build --release -p cli-bench` | **PASS** | Built with `lto = "thin"`, `codegen-units = 1`, `strip = true` in `15.34s`. |
| **Binary Execution** | `./target/release/cli-bench` | **PASS** | Exit code `0`; valid JSON on `stdout` containing `"core-fs:ok"`, `"core-net:ok"`, and `EngineInfo`; structured `tracing` log on `stderr`. |

### Sample Binary Output (`./target/release/cli-bench`)

```text
2026-12-15T17:06:37.150600Z  INFO cli_bench: core engine health check completed core_fs="core-fs:ok" core_net="core-net:ok" target_os=linux cpu_cores=8 copy_file_range=true
{
  "core_fs_ping": "core-fs:ok",
  "core_net_ping": "core-net:ok",
  "engine_info": {
    "version": "0.1.0",
    "target_os": "linux",
    "cpu_cores": 8,
    "copy_file_range_available": true
  }
}
```

---

## 4. Baseline Performance & Footprint Metrics

Measured on the stripped release binary (`target/release/cli-bench`) compiled with `[profile.release]` (`lto = "thin"`, `codegen-units = 1`, `strip = true`):

| Metric | Measured Value | Measurement Method |
| --- | --- | --- |
| **Release Binary Size** | **1.1 MiB** (`1,147,600` bytes) | `ls -lh target/release/cli-bench` & `stat -c%s` |
| **Release Build Time (cold)** | **15.34 s** (`real 15.35s`, `user 50.91s`, `sys 2.87s`) | `/usr/bin/time -p cargo build --release -p cli-bench` |
| **Cold Execution Latency** | **3.89 ms avg** (min `3.682 ms`, max `4.156 ms` over 5 runs; `0:00.00` in `/usr/bin/time -v`) | 5 sequential invocations timed with `date +%s%N` |
| **Peak RSS Memory** | **2,840 KB** (**2.77 MiB**) | `/usr/bin/time -v ./target/release/cli-bench` (`0` major, `126` minor page faults) |

---

## 5. Competitor Baseline Comparison Table

| Dimension | **Our File Explorer (Phase 1 Core)** | **Nautilus (GNOME Files)** | **Windows Explorer** | **LocalSend** | **Spacedrive** |
| --- | --- | --- | --- | --- | --- |
| **Core Language** | Rust (Edition 2024) shared core + Tauri v2 (Desktop) / Flutter (Mobile) | C (GTK4 / GLib / GIO) | C / C++ (Win32 / WinUI / COM Shell) | Dart / Flutter (HTTP/TLS server) | Rust core (Prisma/SQLite) + TypeScript / Tauri |
| **Memory Footprint** | **~2.77 MiB** core CLI RSS (target <50–80 MiB with Tauri WebView) | ~60–150 MiB idle (GTK4 + tracker/thumbnails) | ~80–200+ MiB (Shell host + tabs + extensions) | ~70–130 MiB (Flutter engine runtime) | ~150–400+ MiB (Indexer DB + Tauri WebView) |
| **Tiny-File Parallelism** | Planned: `rayon` work-stealing + Linux `copy_file_range` / `io_uring` batching | Mostly single-threaded GIO copy loop per operation | Single-threaded per copy dialog; high per-file NTFS/Defender overhead | Sequential/limited concurrent HTTP file uploads | Background Rust indexing; standard async file ops |
| **LAN Transfer Protocol** | Planned: mDNS discovery + **QUIC** multiplexed streams (`core-net`) | None built-in (relies on GVfs SMB/SFTP/WebDAV) | SMB / Nearby Sharing (Bluetooth + Wi-Fi Direct) | Multicast UDP discovery + HTTP/2 over TLS (TCP) | P2P library sync (libp2p / custom sync), not pure LAN AirDrop |
| **Cross-Platform Shared Core** | **Yes** — single Rust core (`core-fs`, `core-net`) shared across Linux/macOS/Windows/Android/iOS | No (Linux / GNOME only) | No (Windows only) | Yes (Flutter across Desktop & Mobile, no file-manager engine) | Yes (Rust core across Desktop & Mobile) |

---

## 6. Issues / Warnings / Recommendations

1. **Transient `crates.io` Network Retries:** During the initial `cargo clippy` crate index update, Cargo logged 5 `spurious network error: transfer too slow` warnings before completing cleanly. Once cached in `Cargo.lock` and `~/.cargo`, subsequent builds (`cargo test`, `cargo build --release`) ran offline-speed in `4.35s` (test) and `15.34s` (release).
2. **Binary Size Composition (`1.1 MiB`):** Enabling `tracing-subscriber` with `features = ["env-filter", "json"]` pulls in `regex-automata` and `regex-syntax` (for `EnvFilter` directive matching), which accounts for a significant portion of the `1.1 MiB` stripped binary. If ultra-minimal mobile FFI library size becomes a priority later, `env-filter` can be kept only in `cli-bench` while `core-fs` and `core-net` depend solely on lightweight `tracing` macros (which is already how Phase 1 is structured).
3. **Cargo Resolver Note:** Per specification, the workspace uses `edition = "2024"` with `resolver = "2"`. Note that Cargo supports `resolver = "3"` (MSRV-aware dependency resolution) with Edition 2024 if MSRV enforcement is desired in future CI pipelines.
4. **Workspace Dependency Readiness:** `tokio` and `rayon` are already pinned in `[workspace.dependencies]` in the root `Cargo.toml` without being linked into Phase 1 crates, keeping the Phase 1 binary lean while ensuring consistent versions for Phase 2 (`core-fs` parallel tiny-file I/O) and Phase 3 (`core-net` mDNS + QUIC).
