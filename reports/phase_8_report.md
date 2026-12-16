# Phase 8 Verification & QUIC Throughput Report

**Project:** Cross-Platform High-Speed File Explorer (**FastFS** — `core-net` QUIC + Zstd Streaming + `cli-bench`)  
**Phase:** Phase 8 — QUIC Transport, On-the-Fly Zstd Tar Streaming, Handshake Consent & Throughput Report  
**Date:** 2026-12-15  
**Status:** PASS (All verification gates green)

---

## 1. Verification Gates Table

| Gate | Command | Status | Details |
| --- | --- | --- | --- |
| **Formatting** | `cargo fmt --all -- --check` | **PASS** | Zero formatting diffs across all 4 workspace members. |
| **Linting** | `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** | 0 warnings, 0 errors across `core-fs`, `core-net`, `cli-bench`, and `fastfs-desktop`. |
| **Workspace Tests (SHA-256 & Zip-Slip)** | `cargo test --workspace` | **PASS** | **38/38 tests passed** (`core-fs`: 15, `core-net`: 10 including **2,000 tiny files + two 5 MB files end-to-end QUIC TLS 1.3 SHA-256 verification**, handshake rejection writing zero files, atomic `cancel_flag`, and **Zip-Slip `../escape.txt` crafted tar archive rejection**; `cli-bench`: 4; `fastfs-desktop`: 9). |
| **Release Build** | `cargo build --release -p cli-bench` | **PASS** | Built with `lto = "thin"`, `codegen-units = 1`, `strip = true` in **55.03s**. |
| **Two-Process Loopback `receive` / `send`** | `cli-bench receive /tmp/rx_phase8 --port 45910 --one-shot` + `cli-bench send 127.0.0.1:45910 <2000_files> --json` | **PASS** | Transferred **2,000 files (3.58 MB)** in **34.69 ms** end-to-end (**57,655 files/sec**, **103.3 MB/s**; receiver unpacked in **24.19 ms** / **148.2 MB/s**); verified 2,000 files on disk and cleaned up `/tmp`. |

---

## 2. QUIC + Zstd Streaming Benchmark Table (5,000 Tiny Files + 10 MB Bundles)

**Fixture:** 5,003 files totaling **23.08 MB** raw (5,000 tiny 1–4 KB files across 100 packages + two 5 MB bundles + `.gitignore`), streamed over loopback **QUIC TLS 1.3 (`quinn` + `rustls`/`ring`) + Zstd (level 3) `tar`**.

### Median & Footprint Summary (Across 3 Dedicated Runs + RSS Run)

| Metric | Measured Value | Delta / Notes |
| --- | ---: | --- |
| **Median End-to-End Time (5,003 files, 23.08 MB)** | **91.90 ms** | Raw runs: `92.51 ms`, `88.18 ms`, `91.90 ms` (`85.98 ms` in RSS run) |
| **Median File Transfer Rate** | **54,439 files/s** | Peak: **58,191 files/s** (no per-file RTT or HTTP request overhead!) |
| **Median Raw Throughput** | **251.2 MB/s** | Peak: **268.5 MB/s** (full end-to-end scan + TLS 1.3 + Zstd + unpack + ack) |
| **Wire Zstd Compression Ratio** | **625.87x** (`23.08 MB → 0.04 MB`) | Repetitive synthetic fixture; real-world `node_modules` text/JS compresses ~3.5x–6x, incompressible video/JPEG ~1.0x |
| **Stripped `cli-bench` Binary Size** | **7.29 MiB** (`7,639,792` bytes / `7.3M`) | **+3.15 MiB** vs Phase 7 (`4.14 MiB`) from `quinn`, `rustls`, `ring`, `rcgen`, `zstd-sys` (libzstd 1.6.0), and `tar` |
| **Peak RSS Memory (In-Process Sender + Receiver)** | **15.05 MiB** (`15,416 KB`) | Measured via `/usr/bin/time -v ./target/release/cli-bench bench-quic --files 5000` (`0` major page faults, `144%` CPU) |

---

## 3. Competitor LAN Transfer Protocol Comparison

| Dimension | **FastFS `core-net` (Phase 8)** | **Apple AirDrop** | **LocalSend** | **Windows Nearby Sharing** | **SCP / SFTP** |
| --- | --- | --- | --- | --- | --- |
| **Transport & Encryption** | **QUIC (UDP) + TLS 1.3** (ephemeral self-signed X.509, 1-RTT) | Proprietary AWDL + HTTPS/TLS | **HTTP/2 over TCP + TLS** | Bluetooth / Wi-Fi Direct | **SSH over TCP** |
| **Tiny-File Head-of-Line Blocking** | **Eliminated** — on-the-fly streaming `tar` packs 5,000 tiny files into a single continuous Zstd stream (**>54,000 files/s**) | Uses CPIO/streamed archives over AWDL (Apple-only) | High per-file HTTP POST metadata & filesystem round-trip overhead on thousands of tiny files | Severe per-file overhead; not suited for `node_modules` trees | Severe per-file SFTP `OPEN`/`WRITE`/`CLOSE` RTT latency (often <500 files/s on LAN) |
| **On-the-Fly Compression** | **Zstd level 3** (multi-hundred MB/s encode/decode, massive bandwidth savings on source/docs) | Minimal/none | None | None | Optional slow single-threaded zlib (`-C`) |
| **Receiver Consent & Security** | Bidirectional JSON control stream (`TransferOffer` → `TransferDecision`) + strict **Zip-Slip** path sanitizer | iOS/macOS AirDrop accept prompt | In-app accept prompt | Windows toast accept prompt | SSH key/password auth (no interactive per-transfer prompt) |
| **Cross-Platform Shared Core** | **Yes** — single Rust crate (`core-net`) for Linux, Windows, macOS, Android, iOS | No (Apple only) | Yes (Flutter/Dart) | No (Windows only) | CLI only |

---

## 4. Issues / Warnings / Readiness for Phase 9 (Desktop AirDrop UI + Bidirectional Control)

1. **QUIC Flow-Control Window Tuning:** Setting `stream_receive_window(64 MiB)`, `receive_window(128 MiB)`, and `send_window(64 MiB)` on `quinn::TransportConfig` prevented flow-control stalls on fast loopback/LAN links, achieving **251–268 MB/s** and **>54,000 tiny files/s** end-to-end.
2. **Stream Finish Semantics:** `async_compression::tokio::write::ZstdEncoder::shutdown().await` invokes `poll_shutdown` on the underlying `quinn::SendStream`, which flushes the Zstd frame trailer and finishes the QUIC stream atomically. On the receiver side, awaiting `conn.closed()` briefly (with a 2s timeout) after writing `TransferDecision` or the final `TransferSummary` ack ensures the sender always reads the control frame before connection teardown.
3. **Firewall Note (Ubuntu `ufw`):** For real multi-device LAN transfers, allow both mDNS (`5353/udp`) and the FastFS QUIC port (`45890/udp` by default) in `ufw` / Windows Firewall.
4. **`rustls` Crypto Provider Note:** `rustls` 0.23.49 marks `rustls::crypto::ring::default_provider()` deprecated in favor of `aws-lc-rs` for post-quantum key exchange; we kept `ring` per specification with `#[allow(deprecated)]` isolated to two helper functions so switching to `aws-lc-rs` later is a 2-line change if PQ key exchange is desired.
5. **Readiness for Phase 9 (Desktop AirDrop UI):** `core-net` exposes both `start_discovery` (`PeerInfo`, `PeerEvent`) and `start_receiver` / `send_paths` (`IncomingTransferRequest::respond(bool)`, `TransferProgress`, `TransferSummary`) with zero CLI/UI coupling, ready to plug straight into `apps/desktop/src-tauri` for the "Nearby Devices" sidebar panel, incoming transfer approval modal, and live QUIC progress drawer.
