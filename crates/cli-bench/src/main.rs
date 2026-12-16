//! Production CLI & benchmarking harness for `core-fs` and `core-net`.

use std::fs::{self, File};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use core_fs::{
    CopyOptions, EngineInfo, ScanOptions, TransferProgress, copy_directory, scan_directory,
};
use core_net::{
    DiscoveryConfig, PeerEvent, PeerInfo, WebDropEvent, send_paths, start_discovery,
    start_receiver, start_web_drop,
};
use indicatif::{ProgressBar, ProgressStyle};
use serde::Serialize;
use tempfile::Builder;
use tokio::sync::mpsc;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "cli-bench",
    version,
    about = "High-speed cross-platform File Explorer CLI & benchmark suite"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print core engine health and compile-time capability diagnostics (default).
    Health,

    /// Copy a directory in parallel with live progress and Ctrl-C cancellation.
    Copy {
        /// Source directory path.
        src: PathBuf,
        /// Destination directory path.
        dst: PathBuf,
        /// Respect `.gitignore` / `.ignore` rules.
        #[arg(long)]
        ignore: bool,
        /// Skip files that already exist at the destination.
        #[arg(long)]
        no_overwrite: bool,
        /// Override worker thread count (0 = auto-detect CPU cores).
        #[arg(long, default_value_t = 0)]
        threads: usize,
        /// Suppress progress bar and output final `CopyReport` as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Recursively scan a directory in parallel.
    Scan {
        /// Directory path to scan.
        path: PathBuf,
        /// Respect `.gitignore` / `.ignore` rules.
        #[arg(long)]
        ignore: bool,
        /// Output full `ScanResult` as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Benchmark parallel directory scanning against single-threaded Rust and Linux `find`.
    BenchScan {
        /// Number of tiny files to generate in `/tmp`.
        #[arg(long, default_value_t = 10_000)]
        files: usize,
    },

    /// Benchmark parallel directory copying against single-threaded Rust and Linux `cp -r`.
    BenchCopy {
        /// Number of tiny files to generate in `/tmp` (plus 2 x 5 MB bundles).
        #[arg(long, default_value_t = 10_000)]
        files: usize,
    },

    /// Advertise this machine and discover nearby FastFS peers on the LAN via mDNS.
    Discover {
        /// Optional custom device name to advertise (defaults to system hostname).
        #[arg(long)]
        name: Option<String>,
        /// Local QUIC port to advertise.
        #[arg(long, default_value_t = 45890)]
        port: u16,
        /// Optional duration in seconds to browse before exiting (runs until Ctrl-C if omitted).
        #[arg(long)]
        timeout: Option<u64>,
        /// Output a JSON report of `local_device`, `discovered_peers`, and `discovery_latency_ms`.
        #[arg(long)]
        json: bool,
    },

    /// Start a QUIC TLS 1.3 receiver and unpack incoming Zstd tar transfers into `save_dir`.
    Receive {
        /// Directory where incoming files/folders will be unpacked.
        save_dir: PathBuf,
        /// UDP port to bind (default: 45890).
        #[arg(long, default_value_t = 45890)]
        port: u16,
        /// Exit cleanly after receiving 1 transfer (for scripted/integration tests).
        #[arg(long)]
        one_shot: bool,
    },

    /// Send a file or directory to a peer over QUIC + Zstd streaming tar.
    Send {
        /// Target peer address (`ip:port`, e.g. `127.0.0.1:45890`).
        peer: SocketAddr,
        /// Source file or directory path to send.
        src: PathBuf,
        /// Respect `.gitignore` / `.ignore` rules when sending directories.
        #[arg(long)]
        ignore: bool,
        /// Suppress progress bar and output `TransferSummary` as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Benchmark in-process loopback QUIC + Zstd streaming on tiny files + 10 MB bundles.
    BenchQuic {
        /// Number of tiny files (1–4 KB) to generate and transfer (plus 2 x 5 MB bundles).
        #[arg(long, default_value_t = 5_000)]
        files: usize,
    },

    /// Start an embedded HTTP + QR Web Drop server for zero-install phone uploads/downloads.
    WebDrop {
        /// Optional file or directory path to share for mobile download.
        #[arg(long)]
        share: Vec<PathBuf>,
        /// Optional save directory for mobile uploads (defaults to `/tmp/fastfs-webdrop`).
        #[arg(long)]
        save_dir: Option<PathBuf>,
        /// TCP port to bind (0 = OS-assigned ephemeral port).
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Optional duration in seconds before shutting down cleanly.
        #[arg(long)]
        timeout: Option<u64>,
    },
}

#[derive(Debug, Serialize)]
struct DiscoverReport {
    local_device: DiscoveryConfig,
    discovered_peers: Vec<PeerInfo>,
    discovery_latency_ms: Option<f64>,
}

#[derive(Debug, Serialize)]
struct DiagnosticsReport {
    core_fs_ping: &'static str,
    core_net_ping: &'static str,
    engine_info: EngineInfo,
}

struct BenchRow {
    label: &'static str,
    items: usize,
    elapsed_ms: f64,
}

struct CopyBenchRow {
    label: &'static str,
    files: usize,
    bytes: u64,
    elapsed_ms: f64,
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(true)
        .compact()
        .init();
}

fn run_health_check() -> Result<()> {
    let fs_status = core_fs::ping();
    let net_status = core_net::ping();
    let engine_info = core_fs::engine_info();

    info!(
        core_fs = fs_status,
        core_net = net_status,
        target_os = %engine_info.target_os,
        cpu_cores = engine_info.cpu_cores,
        copy_file_range = engine_info.copy_file_range_available,
        "core engine health check completed"
    );

    let report = DiagnosticsReport {
        core_fs_ping: fs_status,
        core_net_ping: net_status,
        engine_info,
    };

    let json = serde_json::to_string_pretty(&report)?;
    println!("{json}");
    Ok(())
}

fn run_copy_cmd(
    src: PathBuf,
    dst: PathBuf,
    ignore: bool,
    no_overwrite: bool,
    threads: usize,
    json_output: bool,
) -> Result<()> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_for_signal = Arc::clone(&cancel_flag);

    ctrlc::set_handler(move || {
        cancel_for_signal.store(true, Ordering::SeqCst);
        warn!("Ctrl-C received; cancelling copy gracefully...");
    })
    .context("failed to register Ctrl-C handler")?;

    let opts = CopyOptions {
        overwrite: !no_overwrite,
        respect_gitignore: ignore,
        include_hidden: true,
        preserve_permissions: true,
        threads,
        ..CopyOptions::default()
    };

    if json_output {
        let report = copy_directory(&src, &dst, &opts, None, Some(cancel_flag))?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let (tx, mut rx) = mpsc::channel::<TransferProgress>(64);
    let src_bg = src.clone();
    let dst_bg = dst.clone();
    let cancel_bg = Arc::clone(&cancel_flag);

    let worker =
        thread::spawn(move || copy_directory(&src_bg, &dst_bg, &opts, Some(tx), Some(cancel_bg)));

    let pb = ProgressBar::new_spinner();
    let bar_style = ProgressStyle::with_template(
        "{spinner:.green} [{elapsed_precise}] [{bar:36.cyan/blue}] {bytes}/{total_bytes} ({bytes_per_sec}, ETA {eta}) {msg}",
    )
    .unwrap_or_else(|_| ProgressStyle::default_bar())
    .progress_chars("#>-");
    pb.set_style(bar_style);
    pb.enable_steady_tick(Duration::from_millis(80));

    let mut length_set = false;
    while let Some(progress) = rx.blocking_recv() {
        if !length_set && progress.total_bytes > 0 {
            pb.set_length(progress.total_bytes);
            length_set = true;
        }
        pb.set_position(progress.bytes_copied);
        let mb_s = if progress.elapsed_ms > 0.0 {
            (progress.bytes_copied as f64 / 1_000_000.0) / (progress.elapsed_ms / 1000.0)
        } else {
            0.0
        };
        pb.set_message(format!(
            "{}/{} files | {:.1} MB/s",
            progress.files_copied, progress.total_files, mb_s
        ));
    }

    let report = worker
        .join()
        .map_err(|_| anyhow::anyhow!("copy worker thread panicked"))??;

    if report.cancelled {
        pb.abandon_with_message("cancelled");
        println!(
            "Copy cancelled after {:.2} ms: {} files copied, {} skipped ({:.2} MB).",
            report.elapsed_ms,
            report.files_copied,
            report.files_skipped,
            report.bytes_copied as f64 / 1_000_000.0
        );
    } else {
        pb.finish_and_clear();
        println!(
            "Copied {} files ({} dirs, {} skipped, {:.2} MB) in {:.2} ms ({:.0} files/s, {:.1} MB/s)",
            report.files_copied,
            report.dirs_created,
            report.files_skipped,
            report.bytes_copied as f64 / 1_000_000.0,
            report.elapsed_ms,
            report.files_per_sec,
            report.throughput_mb_s
        );
        if !report.errors.is_empty() {
            eprintln!("Non-fatal errors ({}):", report.errors.len());
            for err in &report.errors {
                eprintln!("  - {err}");
            }
        }
    }

    Ok(())
}

fn run_scan_cmd(path: PathBuf, respect_gitignore: bool, json_output: bool) -> Result<()> {
    let opts = ScanOptions {
        respect_gitignore,
        ..ScanOptions::default()
    };

    let result = scan_directory(&path, &opts)?;

    if json_output {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }

    let files_per_sec = if result.elapsed_ms > 0.0 {
        (result.total_files as f64) / (result.elapsed_ms / 1000.0)
    } else {
        0.0
    };
    println!(
        "Scanned {} (ignore={}): {} files, {} dirs, {:.2} MB in {:.2} ms ({:.0} files/s, {} errors skipped)",
        path.display(),
        respect_gitignore,
        result.total_files,
        result.total_dirs,
        result.total_bytes as f64 / 1_000_000.0,
        result.elapsed_ms,
        files_per_sec,
        result.errors_skipped
    );
    Ok(())
}

fn generate_node_modules_fixture(root: &Path, target_files: usize) -> Result<usize> {
    fs::write(root.join(".gitignore"), "dist/\n*.log\n")?;
    let nm_root = root.join("node_modules");
    fs::create_dir(&nm_root)?;

    let files_per_pkg = 50usize;
    let num_pkgs = target_files.div_ceil(files_per_pkg).max(1);
    let mut created = 0usize;
    let payload = b"export const v = 42;\n";

    for pkg_idx in 0..num_pkgs {
        if created >= target_files {
            break;
        }
        let pkg_dir = nm_root.join(format!("pkg_{pkg_idx:04}"));
        let src_dir = pkg_dir.join("src");
        let dist_dir = pkg_dir.join("dist");
        fs::create_dir_all(&src_dir)?;
        fs::create_dir_all(&dist_dir)?;

        for file_idx in 0..files_per_pkg {
            if created >= target_files {
                break;
            }
            let file_path = if file_idx < 35 {
                src_dir.join(format!("mod_{file_idx:02}.js"))
            } else if file_idx < 45 {
                dist_dir.join(format!("bundle_{file_idx:02}.js"))
            } else {
                pkg_dir.join(format!("build_{file_idx:02}.log"))
            };
            let mut f = File::create(&file_path)?;
            f.write_all(payload)?;
            created += 1;
        }
    }

    Ok(created)
}

fn walk_single_threaded(dir: &Path) -> Result<(usize, usize)> {
    let mut files = 0usize;
    let mut dirs = 0usize;
    let mut stack = vec![dir.to_path_buf()];

    while let Some(current) = stack.pop() {
        let read_dir = match fs::read_dir(&current) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry_res in read_dir {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if ft.is_dir() {
                dirs += 1;
                stack.push(entry.path());
            } else {
                let _ = entry.metadata();
                files += 1;
            }
        }
    }

    Ok((files, dirs))
}

fn run_linux_find(root: &Path) -> Result<(usize, f64)> {
    let start = Instant::now();
    let output = Command::new("sh")
        .arg("-c")
        .arg("find \"$1\" | wc -l")
        .arg("sh")
        .arg(root)
        .output()
        .context("failed to execute `find <dir> | wc -l`")?;

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let count_str = String::from_utf8_lossy(&output.stdout);
    let count = count_str.trim().parse::<usize>().unwrap_or(0);
    Ok((count, elapsed_ms))
}

fn run_bench_scan_cmd(target_files: usize) -> Result<()> {
    let tmp = Builder::new()
        .prefix("fe-bench-scan-")
        .tempdir_in("/tmp")
        .context("failed to create temp benchmark directory in /tmp")?;

    let gen_start = Instant::now();
    let created_files = generate_node_modules_fixture(tmp.path(), target_files)?;
    let gen_ms = gen_start.elapsed().as_secs_f64() * 1000.0;
    info!(
        dir = %tmp.path().display(),
        files = created_files,
        gen_ms = format!("{gen_ms:.2}"),
        "generated node_modules-style benchmark tree"
    );

    let par_all = scan_directory(
        tmp.path(),
        &ScanOptions {
            respect_gitignore: false,
            include_hidden: true,
            ..ScanOptions::default()
        },
    )?;

    let par_ignore = scan_directory(
        tmp.path(),
        &ScanOptions {
            respect_gitignore: true,
            include_hidden: true,
            ..ScanOptions::default()
        },
    )?;

    let st_start = Instant::now();
    let (st_files, _st_dirs) = walk_single_threaded(tmp.path())?;
    let st_ms = st_start.elapsed().as_secs_f64() * 1000.0;

    let (find_entries, find_ms) = run_linux_find(tmp.path())?;

    let rows = [
        BenchRow {
            label: "core-fs parallel (all)",
            items: par_all.total_files,
            elapsed_ms: par_all.elapsed_ms,
        },
        BenchRow {
            label: "core-fs parallel (.gitignore)",
            items: par_ignore.total_files,
            elapsed_ms: par_ignore.elapsed_ms,
        },
        BenchRow {
            label: "std::fs::read_dir (1-thread)",
            items: st_files,
            elapsed_ms: st_ms,
        },
        BenchRow {
            label: "Linux `find | wc -l` (all paths)",
            items: find_entries,
            elapsed_ms: find_ms,
        },
    ];

    println!("Benchmark: {created_files} tiny files (fixture generated in {gen_ms:.2} ms)");
    println!(
        "{:<34} {:>10} {:>12} {:>14} {:>12}",
        "Method", "Items", "Time (ms)", "Items/sec", "Speedup"
    );
    println!("{}", "-".repeat(86));

    for row in &rows {
        let rate = if row.elapsed_ms > 0.0 {
            (row.items as f64) / (row.elapsed_ms / 1000.0)
        } else {
            0.0
        };
        let speedup = if row.elapsed_ms > 0.0 {
            st_ms / row.elapsed_ms
        } else {
            0.0
        };
        println!(
            "{:<34} {:>10} {:>12.2} {:>14.0} {:>11.2}x",
            row.label, row.items, row.elapsed_ms, rate, speedup
        );
    }

    tmp.close()
        .context("failed to clean up /tmp benchmark directory")?;
    Ok(())
}

fn generate_copy_fixture(root: &Path, target_files: usize) -> Result<(usize, u64)> {
    fs::write(root.join(".gitignore"), "dist/\n*.log\n")?;
    let nm_root = root.join("node_modules");
    fs::create_dir(&nm_root)?;

    let files_per_pkg = 50usize;
    let num_pkgs = target_files.div_ceil(files_per_pkg).max(1);
    let mut created = 0usize;
    let mut total_bytes = 0u64;

    let buf_4k = vec![b'x'; 4096];

    for pkg_idx in 0..num_pkgs {
        if created >= target_files {
            break;
        }
        let pkg_dir = nm_root.join(format!("pkg_{pkg_idx:04}"));
        let src_dir = pkg_dir.join("src");
        let dist_dir = pkg_dir.join("dist");
        fs::create_dir_all(&src_dir)?;
        fs::create_dir_all(&dist_dir)?;

        for file_idx in 0..files_per_pkg {
            if created >= target_files {
                break;
            }
            let file_path = if file_idx < 35 {
                src_dir.join(format!("mod_{file_idx:02}.js"))
            } else if file_idx < 45 {
                dist_dir.join(format!("bundle_{file_idx:02}.js"))
            } else {
                pkg_dir.join(format!("build_{file_idx:02}.log"))
            };
            let size = 1024 * ((file_idx % 4) + 1);
            fs::write(&file_path, &buf_4k[..size])?;
            created += 1;
            total_bytes += size as u64;
        }
    }

    let bundles_dir = root.join("bundles");
    fs::create_dir(&bundles_dir)?;
    let chunk_1m = vec![0x5Au8; 1024 * 1024];
    for idx in 0..2usize {
        let mut f = File::create(bundles_dir.join(format!("vendor_{idx}.bundle.bin")))?;
        for _ in 0..5 {
            f.write_all(&chunk_1m)?;
        }
        created += 1;
        total_bytes += 5 * 1024 * 1024;
    }

    Ok((created, total_bytes))
}

fn copy_single_threaded(src: &Path, dst: &Path) -> Result<(usize, u64)> {
    fs::create_dir_all(dst)?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];

    while let Some((cur_src, cur_dst)) = stack.pop() {
        for entry_res in fs::read_dir(&cur_src)? {
            let entry = entry_res?;
            let ft = entry.file_type()?;
            let dest_path = cur_dst.join(entry.file_name());
            if ft.is_dir() {
                fs::create_dir_all(&dest_path)?;
                stack.push((entry.path(), dest_path));
            } else {
                let n = fs::copy(entry.path(), &dest_path)?;
                files += 1;
                bytes += n;
            }
        }
    }

    Ok((files, bytes))
}

fn run_linux_cp_r(src: &Path, dst: &Path) -> Result<f64> {
    let start = Instant::now();
    let status = Command::new("cp")
        .arg("-r")
        .arg(src)
        .arg(dst)
        .status()
        .context("failed to execute `cp -r`")?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    if !status.success() {
        bail!("`cp -r` exited with status {status}");
    }
    Ok(elapsed_ms)
}

fn run_bench_copy_cmd(target_files: usize) -> Result<()> {
    let src_tmp = Builder::new()
        .prefix("fe-bench-copy-src-")
        .tempdir_in("/tmp")
        .context("failed to create source temp dir in /tmp")?;

    let gen_start = Instant::now();
    let (created_files, fixture_bytes) = generate_copy_fixture(src_tmp.path(), target_files)?;
    let gen_ms = gen_start.elapsed().as_secs_f64() * 1000.0;
    info!(
        dir = %src_tmp.path().display(),
        files = created_files,
        bytes = fixture_bytes,
        gen_ms = format!("{gen_ms:.2}"),
        "generated copy benchmark tree"
    );

    let dst_par_all = Builder::new()
        .prefix("fe-bench-copy-par-all-")
        .tempdir_in("/tmp")?;
    let rep_par_all = copy_directory(
        src_tmp.path(),
        dst_par_all.path(),
        &CopyOptions {
            respect_gitignore: false,
            ..CopyOptions::default()
        },
        None,
        None,
    )?;
    dst_par_all.close()?;

    let dst_par_ign = Builder::new()
        .prefix("fe-bench-copy-par-ign-")
        .tempdir_in("/tmp")?;
    let rep_par_ign = copy_directory(
        src_tmp.path(),
        dst_par_ign.path(),
        &CopyOptions {
            respect_gitignore: true,
            ..CopyOptions::default()
        },
        None,
        None,
    )?;
    dst_par_ign.close()?;

    let dst_st = Builder::new()
        .prefix("fe-bench-copy-st-")
        .tempdir_in("/tmp")?;
    let st_start = Instant::now();
    let (st_files, st_bytes) = copy_single_threaded(src_tmp.path(), dst_st.path())?;
    let st_ms = st_start.elapsed().as_secs_f64() * 1000.0;
    dst_st.close()?;

    let dst_cp_parent = Builder::new()
        .prefix("fe-bench-copy-cpr-")
        .tempdir_in("/tmp")?;
    let dst_cp_target = dst_cp_parent.path().join("copy");
    let cp_ms = run_linux_cp_r(src_tmp.path(), &dst_cp_target)?;
    dst_cp_parent.close()?;

    src_tmp.close()?;

    let rows = [
        CopyBenchRow {
            label: "core-fs parallel (all)",
            files: rep_par_all.files_copied,
            bytes: rep_par_all.bytes_copied,
            elapsed_ms: rep_par_all.elapsed_ms,
        },
        CopyBenchRow {
            label: "core-fs parallel (.gitignore)",
            files: rep_par_ign.files_copied,
            bytes: rep_par_ign.bytes_copied,
            elapsed_ms: rep_par_ign.elapsed_ms,
        },
        CopyBenchRow {
            label: "std::fs::copy (1-thread)",
            files: st_files,
            bytes: st_bytes,
            elapsed_ms: st_ms,
        },
        CopyBenchRow {
            label: "Linux `cp -r`",
            files: st_files,
            bytes: st_bytes,
            elapsed_ms: cp_ms,
        },
    ];

    println!(
        "Copy Benchmark: {created_files} files ({:.2} MB, fixture generated in {gen_ms:.2} ms)",
        fixture_bytes as f64 / 1_000_000.0
    );
    println!(
        "{:<32} {:>8} {:>11} {:>12} {:>12} {:>14}",
        "Method", "Files", "Time (ms)", "Files/sec", "MB/s", "Speedup vs cp"
    );
    println!("{}", "-".repeat(94));

    for row in &rows {
        let secs = row.elapsed_ms / 1000.0;
        let files_per_sec = if secs > 0.0 {
            row.files as f64 / secs
        } else {
            0.0
        };
        let mb_s = if secs > 0.0 {
            (row.bytes as f64 / 1_000_000.0) / secs
        } else {
            0.0
        };
        let speedup = if row.elapsed_ms > 0.0 {
            cp_ms / row.elapsed_ms
        } else {
            0.0
        };
        println!(
            "{:<32} {:>8} {:>11.2} {:>12.0} {:>12.1} {:>13.2}x",
            row.label, row.files, row.elapsed_ms, files_per_sec, mb_s, speedup
        );
    }

    Ok(())
}

fn run_discover_cmd(
    name: Option<String>,
    port: u16,
    timeout_secs: Option<u64>,
    json_output: bool,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime for mDNS discovery")?;

    rt.block_on(async move {
        let mut cfg = DiscoveryConfig::new(port);
        if let Some(custom_name) = name {
            cfg.device_name = custom_name;
        }

        let start = Instant::now();
        let mut handle = start_discovery(cfg)?;
        let mut rx = handle.subscribe();

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_for_sig = Arc::clone(&stop_flag);
        ctrlc::set_handler(move || {
            stop_for_sig.store(true, Ordering::SeqCst);
        })
        .context("failed to register Ctrl-C handler")?;

        if !json_output {
            info!(
                device_id = %handle.local_info().device_id,
                device_name = %handle.local_info().device_name,
                port = handle.local_info().port,
                "advertising and browsing _fastfs._udp.local."
            );
        }

        let mut first_peer_latency_ms: Option<f64> = None;
        let deadline = timeout_secs.map(|s| Instant::now() + Duration::from_secs(s));

        loop {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                break;
            }

            let wait = match deadline {
                Some(dl) => dl
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(100)),
                None => Duration::from_millis(100),
            };

            match tokio::time::timeout(wait, rx.recv()).await {
                Ok(Ok(PeerEvent::Found(peer))) => {
                    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                    if first_peer_latency_ms.is_none() {
                        first_peer_latency_ms = Some(elapsed);
                    }
                    if !json_output {
                        println!(
                            "[FOUND +{:.1}ms] {} ({}) @ {}:{} [id={}]",
                            elapsed,
                            peer.device_name,
                            peer.os_type,
                            peer.ip_addr,
                            peer.port,
                            peer.device_id
                        );
                    }
                }
                Ok(Ok(PeerEvent::Removed {
                    device_id,
                    device_name,
                })) => {
                    if !json_output {
                        println!("[REMOVED] {} [id={}]", device_name, device_id);
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                Err(_) => continue,
            }
        }

        let report = DiscoverReport {
            local_device: handle.local_info().clone(),
            discovered_peers: handle.peers(),
            discovery_latency_ms: first_peer_latency_ms,
        };

        handle.shutdown()?;

        if json_output {
            println!("{}", serde_json::to_string_pretty(&report)?);
        }

        Ok(())
    })
}

fn run_receive_cmd(save_dir: PathBuf, port: u16, one_shot: bool) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime for QUIC receiver")?;

    rt.block_on(async move {
        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
        let mut handle = start_receiver(bind_addr, save_dir.clone(), true, None, None).await?;
        println!(
            "FastFS QUIC receiver listening on {} (saving to {})",
            handle.local_addr(),
            save_dir.display()
        );

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_sig = Arc::clone(&stop_flag);
        ctrlc::set_handler(move || {
            stop_sig.store(true, Ordering::SeqCst);
        })
        .context("failed to register Ctrl-C handler")?;

        loop {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            match tokio::time::timeout(Duration::from_millis(150), handle.next_completed()).await {
                Ok(Some(summary)) => {
                    println!(
                        "Received {} files ({:.2} MB) in {:.2} ms ({:.1} MB/s)",
                        summary.files_transferred,
                        summary.bytes_transferred as f64 / 1_000_000.0,
                        summary.elapsed_ms,
                        summary.throughput_mb_s
                    );
                    if one_shot {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => continue,
            }
        }

        handle.shutdown();
        Ok(())
    })
}

fn run_send_cmd(peer: SocketAddr, src: PathBuf, ignore: bool, json_output: bool) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime for QUIC sender")?;

    rt.block_on(async move {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_sig = Arc::clone(&cancel_flag);
        ctrlc::set_handler(move || {
            cancel_sig.store(true, Ordering::SeqCst);
            warn!("Ctrl-C received; cancelling QUIC transfer...");
        })
        .context("failed to register Ctrl-C handler")?;

        let sender_name = DiscoveryConfig::new(0).device_name;

        if json_output {
            let summary = send_paths(peer, &sender_name, &[src], ignore, None, Some(cancel_flag))
                .await?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
            return Ok(());
        }

        let (tx, mut rx) = mpsc::channel::<TransferProgress>(64);
        let pb = ProgressBar::new_spinner();
        let bar_style = ProgressStyle::with_template(
            "{spinner:.green} [{elapsed_precise}] [{bar:36.cyan/blue}] {bytes}/{total_bytes} ({bytes_per_sec}, ETA {eta}) {msg}",
        )
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .progress_chars("#>-");
        pb.set_style(bar_style);
        pb.enable_steady_tick(Duration::from_millis(80));

        let pb_clone = pb.clone();
        let ui_task = tokio::spawn(async move {
            let mut length_set = false;
            while let Some(p) = rx.recv().await {
                if !length_set && p.total_bytes > 0 {
                    pb_clone.set_length(p.total_bytes);
                    length_set = true;
                }
                pb_clone.set_position(p.bytes_copied);
                let mb_s = if p.elapsed_ms > 0.0 {
                    (p.bytes_copied as f64 / 1_000_000.0) / (p.elapsed_ms / 1000.0)
                } else {
                    0.0
                };
                pb_clone.set_message(format!(
                    "{}/{} files | {:.1} MB/s",
                    p.files_copied, p.total_files, mb_s
                ));
            }
        });

        let summary = send_paths(
            peer,
            &sender_name,
            &[src],
            ignore,
            Some(tx),
            Some(cancel_flag),
        )
        .await?;
        let _ = ui_task.await;
        pb.finish_and_clear();

        let ratio = if summary.compressed_bytes_wire > 0 {
            summary.bytes_transferred as f64 / summary.compressed_bytes_wire as f64
        } else {
            1.0
        };
        println!(
            "Sent {} files ({:.2} MB raw -> {:.2} MB wire, {:.2}x Zstd) in {:.2} ms ({:.0} files/s, {:.1} MB/s)",
            summary.files_transferred,
            summary.bytes_transferred as f64 / 1_000_000.0,
            summary.compressed_bytes_wire as f64 / 1_000_000.0,
            ratio,
            summary.elapsed_ms,
            summary.files_per_sec,
            summary.throughput_mb_s
        );
        Ok(())
    })
}

fn run_bench_quic_cmd(target_files: usize) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime for QUIC benchmark")?;

    rt.block_on(async move {
        let src_tmp = Builder::new()
            .prefix("fe-bench-quic-src-")
            .tempdir_in("/tmp")
            .context("failed to create QUIC bench source dir")?;
        let dst_tmp = Builder::new()
            .prefix("fe-bench-quic-dst-")
            .tempdir_in("/tmp")
            .context("failed to create QUIC bench dest dir")?;

        let payload_root = src_tmp.path().join("project_bundle");
        fs::create_dir(&payload_root)?;

        let gen_start = Instant::now();
        let (created_files, fixture_bytes) = generate_copy_fixture(&payload_root, target_files)?;
        let gen_ms = gen_start.elapsed().as_secs_f64() * 1000.0;

        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let receiver =
            start_receiver(bind_addr, dst_tmp.path().to_path_buf(), true, None, None).await?;

        let summary = send_paths(
            receiver.local_addr(),
            "BenchSender",
            &[payload_root],
            false,
            None,
            None,
        )
        .await?;

        receiver.shutdown();

        let expected_total = created_files + 1; // +1 for .gitignore
        if summary.files_transferred != expected_total {
            bail!(
                "QUIC file count mismatch: expected {expected_total}, got {}",
                summary.files_transferred
            );
        }

        let raw_mb = summary.bytes_transferred as f64 / 1_000_000.0;
        let wire_mb = summary.compressed_bytes_wire as f64 / 1_000_000.0;
        let ratio = if summary.compressed_bytes_wire > 0 {
            summary.bytes_transferred as f64 / summary.compressed_bytes_wire as f64
        } else {
            1.0
        };

        println!(
            "QUIC + Zstd Benchmark: {} files ({:.2} MB raw, fixture generated in {gen_ms:.2} ms)",
            summary.files_transferred,
            fixture_bytes as f64 / 1_000_000.0
        );
        println!(
            "{:<28} {:>8} {:>11} {:>12} {:>12} {:>12} {:>10}",
            "Transport", "Files", "Time (ms)", "Files/sec", "Raw MB/s", "Wire (MB)", "Zstd"
        );
        println!("{}", "-".repeat(98));
        println!(
            "{:<28} {:>8} {:>11.2} {:>12.0} {:>12.1} {:>12.2} {:>9.2}x",
            "QUIC TLS 1.3 + Zstd(3) tar",
            summary.files_transferred,
            summary.elapsed_ms,
            summary.files_per_sec,
            summary.throughput_mb_s,
            wire_mb,
            ratio
        );
        println!(
            "Raw payload: {:.2} MB -> Wire payload: {:.2} MB",
            raw_mb, wire_mb
        );

        src_tmp.close()?;
        dst_tmp.close()?;
        Ok(())
    })
}

fn run_web_drop_cmd(
    share: Vec<PathBuf>,
    save_dir: Option<PathBuf>,
    port: u16,
    timeout_secs: Option<u64>,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio runtime for Web Drop")?;

    rt.block_on(async move {
        let target_save = save_dir.unwrap_or_else(|| PathBuf::from("/tmp/fastfs-webdrop"));
        let device_name = DiscoveryConfig::new(0).device_name;
        let bind_ip = IpAddr::V4(Ipv4Addr::UNSPECIFIED);

        let handle = start_web_drop(bind_ip, port, device_name, target_save.clone(), share).await?;
        let info = handle.info();
        println!("FastFS QR Web Drop active");
        println!("URL: {}", info.url);
        println!("PORT: {}", info.port);
        println!("TOKEN: {}", info.token);
        println!("SAVE_DIR: {}", target_save.display());
        println!("SHARED_ITEMS: {}", info.shared_items.len());

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_sig = Arc::clone(&stop_flag);
        ctrlc::set_handler(move || {
            stop_sig.store(true, Ordering::SeqCst);
        })
        .context("failed to register Ctrl-C handler")?;

        let mut rx = handle.subscribe();
        let deadline = timeout_secs.map(|s| Instant::now() + Duration::from_secs(s));

        loop {
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            if let Some(dl) = deadline
                && Instant::now() >= dl
            {
                break;
            }
            match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
                Ok(Ok(WebDropEvent::FileUploaded {
                    file_name,
                    saved_path,
                    bytes_written,
                })) => {
                    println!(
                        "[UPLOADED] {} ({} bytes) -> {}",
                        file_name,
                        bytes_written,
                        saved_path.display()
                    );
                }
                Ok(Ok(WebDropEvent::FileDownloaded {
                    item_name,
                    bytes_sent,
                })) => {
                    println!("[DOWNLOADED] {} ({} bytes)", item_name, bytes_sent);
                }
                Ok(Ok(WebDropEvent::TextReceived { text })) => {
                    println!("[TEXT] {}", text);
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => break,
                Err(_) => continue,
            }
        }

        handle.shutdown();
        Ok(())
    })
}

fn main() -> Result<()> {
    init_tracing();

    let cli = Cli::parse();
    match cli.command {
        None | Some(Commands::Health) => run_health_check(),
        Some(Commands::Copy {
            src,
            dst,
            ignore,
            no_overwrite,
            threads,
            json,
        }) => run_copy_cmd(src, dst, ignore, no_overwrite, threads, json),
        Some(Commands::Scan { path, ignore, json }) => run_scan_cmd(path, ignore, json),
        Some(Commands::BenchScan { files }) => run_bench_scan_cmd(files),
        Some(Commands::BenchCopy { files }) => run_bench_copy_cmd(files),
        Some(Commands::Discover {
            name,
            port,
            timeout,
            json,
        }) => run_discover_cmd(name, port, timeout, json),
        Some(Commands::Receive {
            save_dir,
            port,
            one_shot,
        }) => run_receive_cmd(save_dir, port, one_shot),
        Some(Commands::Send {
            peer,
            src,
            ignore,
            json,
        }) => run_send_cmd(peer, src, ignore, json),
        Some(Commands::BenchQuic { files }) => run_bench_quic_cmd(files),
        Some(Commands::WebDrop {
            share,
            save_dir,
            port,
            timeout,
        }) => run_web_drop_cmd(share, save_dir, port, timeout),
    }
}
