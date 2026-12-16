# Phase 7 Verification & LAN Discovery Report

**Project:** Cross-Platform High-Speed File Explorer (**FastFS** — `core-net` mDNS Discovery + `cli-bench`)  
**Phase:** Phase 7 — LAN Peer Discovery via mDNS (`core-net`), CLI Discovery Subcommand & Verification Report  
**Date:** 2026-12-15  
**Status:** PASS (All verification gates green)

---

## 1. Verification Gates Table

| Gate | Command | Status | Details |
| --- | --- | --- | --- |
| **Formatting** | `cargo fmt --all -- --check` | **PASS** | Zero formatting diffs across all 4 workspace members. |
| **Linting** | `cargo clippy --workspace --all-targets -- -D warnings` | **PASS** | 0 warnings, 0 errors across `core-fs`, `core-net`, `cli-bench`, and `fastfs-desktop`. |
| **Workspace Tests** | `cargo test --workspace` | **PASS** | **34/34 tests passed** (`core-fs`: 15, `core-net`: 6 covering IP selection priority, TXT metadata parsing, DNS label sanitization, self-filtering, and two-peer mutual discovery + `PeerEvent::Removed` on shutdown; `cli-bench`: 4; `fastfs-desktop`: 9). |
| **Release Build** | `cargo build --release -p cli-bench` | **PASS** | Built with `lto = "thin"`, `codegen-units = 1`, `strip = true` in **28.73s**. |
| **Two-Process Live CLI Discovery** | `cli-bench discover` (`Node-Alpha` on `:45901` & `Node-Beta` on `:45902`, `--timeout 3 --json`) | **PASS** | Both processes discovered each other on real LAN IPv4 (`10.215.148.182`), verified accurate `device_name`, `port`, `os_type`, `protocol_version`, filtered out self-announcements, and shut down cleanly (exit code `0`). |

---

## 2. Discovery Latency & Footprint Table

| Metric | Measured Value | Delta / Notes |
| --- | --- | --- |
| **Mutual Discovery Latency (`Node-Alpha` → `Node-Beta`)** | **763.02 ms** | Includes RFC 6762 mDNS initial probing/announcement cycle (~750 ms per spec) + PTR/SRV/TXT/A resolution |
| **Mutual Discovery Latency (`Node-Beta` → `Node-Alpha`)** | **787.41 ms** | Concurrent second process cold-start + mutual discovery |
| **Stripped `cli-bench` Release Binary Size** | **4.14 MiB** (`4,338,584` bytes / `4.2M`) | **+1.26 MiB** vs Phase 4/6 (`2.88 MiB`) from `mdns-sd` v0.21.7, `local-ip-address` (`neli` netlink), `hostname`, and Tokio `rt-multi-thread` + `time` |
| **Peak RSS Memory (Active mDNS Advertising + Browsing)** | **5.69 MiB** (`5,828 KB`) | Measured via `/usr/bin/time -v ./target/release/cli-bench discover --timeout 3 --json` (`0.00s` user CPU, `0.01s` sys CPU) |

---

## 3. Competitor LAN Discovery Comparison

| Dimension | **FastFS `core-net` (Phase 7 — `mdns-sd`)** | **Apple AirDrop (AWDL / mDNS)** | **LocalSend** | **Windows Nearby Sharing** | **KDE Connect** |
| --- | --- | --- | --- | --- | --- |
| **Discovery Protocol** | Standard **mDNS / DNS-SD** (RFC 6762/6763, `_fastfs._udp.local.`, UDP 5353) | Proprietary BLE trigger + Apple Wireless Direct Link (AWDL) + mDNS | Custom UDP Multicast (`224.0.0.167:53317`) + HTTP fallback scan | Bluetooth LE beacons + Wi-Fi Direct | UDP broadcast (`255.255.255.255:1716`) |
| **Zero-Config Discovery Speed** | **~760–790 ms** cold mutual discovery (sub-100 ms for already-running peers) | ~500 ms – 2 s (BLE wake + AWDL negotiation) | ~200–800 ms on LAN (slower if multicast blocked & subnet HTTP scan needed) | ~2–5 s (BLE scan + Wi-Fi Direct handshake) | ~300 ms – 1.5 s on flat IPv4 subnets |
| **Firewall / Router Compatibility** | High — UDP 5353 is universally allowed by home/office routers & OS firewalls (`avahi` / Bonjour) | Works without router via AWDL, but Apple-only | Often requires opening custom UDP/TCP port `53317` in `ufw` / Windows Firewall | Requires Bluetooth + Wi-Fi Direct hardware support | Requires opening UDP/TCP `1714–1764` in `ufw`; IPv4 broadcast blocked across VLANs |
| **Multi-OS Shared Core** | **Yes** — pure Rust (`mdns-sd`) shared across Linux, Windows, macOS, Android, iOS | No (Apple ecosystem only) | Yes (Flutter/Dart) | No (Windows only) | Partial (C++/Qt + Kotlin/Swift rewrites) |
| **Memory Footprint (Discovery)** | **5.69 MiB RSS** (~0% idle CPU) | OS system daemon | ~70–130 MiB (Flutter runtime) | OS system service | ~25–60 MiB (Qt daemon) |

---

## 4. Issues / Warnings / Readiness for Phase 8 (QUIC Transport + Streaming Zstd Tar Archive)

1. **Ubuntu Firewall (`ufw`) & UDP Port 5353:** mDNS uses multicast `224.0.0.251:5353` (and `ff02::fb:5353` for IPv6). On Ubuntu desktop, `avahi-daemon` and `mdns-sd` coexist via `SO_REUSEADDR`/`SO_REUSEPORT`; if `ufw` is enabled with default-deny incoming, users should allow `ufw allow 5353/udp` (and the QUIC transfer port in Phase 8).
2. **Virtual Interface Filtering:** `detect_local_ips()` filters out `lo`, `docker*`, `br-*`, `veth*`, `virbr*`, `cni*`, `flannel*`, and `tailscale*` interfaces when physical LAN interfaces exist, ensuring FastFS advertises the routable LAN IP (`10.215.148.182` on this host) rather than an unreachable `172.17.0.1` Docker bridge.
3. **DNS-SD Label Uniqueness:** Appending the first 8 hex characters of `device_id` to both the DNS-SD instance name and `.local.` hostname prevents A-record collisions when multiple FastFS instances run on the same machine during testing or multi-user sessions.
4. **Crate Isolation Maintained:** `core-net` depends only on `mdns-sd`, `local-ip-address`, `hostname`, `serde`, `thiserror`, `tokio`, and `tracing` — completely free of `tracing-subscriber`, `clap`, `notify`, or UI dependencies.
5. **Readiness for Phase 8 (QUIC Transport + Streaming Zstd Archive):** `PeerInfo` already carries `ip_addr`, `port`, `device_id`, and `protocol_version`, giving the upcoming `quinn` QUIC transport layer everything needed to open direct peer-to-peer TLS 1.3 encrypted QUIC connections with zero extra discovery round-trips.
