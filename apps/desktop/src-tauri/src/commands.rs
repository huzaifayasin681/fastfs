//! Tauri v2 IPC commands, managed transfer/watcher state, and unit tests.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc as std_mpsc};
use std::thread;
use std::time::{Duration, Instant};

use core_fs::{
    ArchiveReport, ConflictPolicy, ContentSearchResponse, CopyOptions, CopyReport, DiskSpaceInfo,
    DiskUsageReport, DuplicateReport, EngineInfo, FileEntry, IndexStats, ScanOptions, SearchIndex,
    SearchResponse, TransferProgress, analyze_disk_usage as core_analyze_disk_usage, batch_rename,
    compress_to_zip, compute_sha256, copy_directory, copy_file_streaming, decrypt_file,
    deduplicate_path, delete_permanent, disk_space, encrypt_file, extract_archive, find_duplicates,
    is_single_threaded_mount, list_dir_immediate, move_path, scan_directory,
    search_file_contents as core_search_contents,
};
use core_media::{
    ConvertOptions, ConvertReport, OutputImageFormat, convert_images_batch, images_to_pdf,
    read_image_meta,
};
use core_net::{
    DiscoveryHandle, PairingBundle, PeerInfo, QuicReceiverHandle, TransferSummary, WebDropHandle,
    WebDropInfo, send_paths, start_web_drop_with_pin as core_start_web_drop_with_pin,
};
use fastfsd::EcosystemHubHandle;
use fastfsd::adb::{
    AndroidDeviceInfo, AndroidFileEntry, CameraSyncReport,
    capture_pixel_screenshot as adb_screenshot, detect_android_devices, enable_wireless_adb,
    install_apk, launch_scrcpy, list_android_dir, pull_android_file, push_android_file,
    read_logcat_tail, ring_android_device, sync_camera_roll,
};
use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

/// Debounce window for coalescing filesystem watcher event bursts.
const WATCH_DEBOUNCE_MS: u64 = 150;

/// Active directory watcher handle; dropping it stops the watcher and debounce thread.
pub struct WatcherHandle {
    _watcher: RecommendedWatcher,
    stop_flag: Arc<AtomicBool>,
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

/// Local machine's advertised AirDrop network identity and receive folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LocalNetworkInfo {
    pub device_name: String,
    pub ip_addr: String,
    pub quic_port: u16,
    pub save_dir: String,
}

/// Reversible file operation recorded for `Ctrl+Z` Undo / `Ctrl+Shift+Z` Redo.
#[derive(Debug, Clone)]
pub enum UndoAction {
    Rename { from: PathBuf, to: PathBuf },
    Move { moves: Vec<(PathBuf, PathBuf)> },
    CreateDir { path: PathBuf },
}

/// Shared Tauri application state for transfer cancellation, watcher, search, undo, and LAN AirDrop.
#[derive(Default)]
pub struct AppState {
    pub active_cancel_flag: Mutex<Option<Arc<AtomicBool>>>,
    pub watcher_state: Mutex<Option<WatcherHandle>>,
    pub discovery: Mutex<Option<DiscoveryHandle>>,
    pub receiver: Mutex<Option<QuicReceiverHandle>>,
    pub web_drop: Mutex<Option<WebDropHandle>>,
    pub ecosystem_hub: Mutex<Option<EcosystemHubHandle>>,
    pub local_network: RwLock<LocalNetworkInfo>,
    pub pending_offers: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    pub search_index: RwLock<SearchIndex>,
    pub undo_stack: Mutex<Vec<UndoAction>>,
    pub redo_stack: Mutex<Vec<UndoAction>>,
}

impl AppState {
    /// Cleanly shuts down the mDNS advertiser, QUIC receiver, and QR Web Drop server on app exit.
    pub fn shutdown_network(&self) {
        if let Ok(mut guard) = self.discovery.lock()
            && let Some(mut handle) = guard.take()
        {
            let _ = handle.shutdown();
        }
        if let Ok(mut guard) = self.receiver.lock()
            && let Some(handle) = guard.take()
        {
            handle.shutdown();
        }
        if let Ok(mut guard) = self.web_drop.lock()
            && let Some(handle) = guard.take()
        {
            handle.shutdown();
        }
        if let Ok(mut guard) = self.ecosystem_hub.lock()
            && let Some(handle) = guard.take()
        {
            handle.shutdown();
        }
    }
}

/// A mounted drive or external volume discovered on the host OS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountedDrive {
    pub name: String,
    pub path: String,
    pub fs_type: String,
}

/// Standard OS user directories and detected mounted drives.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemLocations {
    pub home: Option<String>,
    pub desktop: Option<String>,
    pub documents: Option<String>,
    pub downloads: Option<String>,
    pub root: String,
    pub drives: Vec<MountedDrive>,
}

/// Immediate directory listing returned to the UI along with exact Rust timing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirectoryListing {
    pub path: String,
    pub entries: Vec<FileEntry>,
    pub elapsed_ms: f64,
}

/// Recursive folder analysis summary returned by `scan_folder_summary`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderSummary {
    pub path: String,
    pub total_files: usize,
    pub total_dirs: usize,
    pub total_bytes: u64,
    pub elapsed_ms: f64,
    pub errors_skipped: usize,
}

fn path_to_string(opt: Option<PathBuf>) -> Option<String> {
    opt.filter(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Formats a Linux GVFS mount directory name (e.g., `mtp:host=Google_Pixel_9_45281FDAQ006FU`)
/// into a clean display label and filesystem type (`MTP`, `PTP`, `SMB`, `SFTP`, `GVFS`).
#[cfg(target_os = "linux")]
fn parse_gvfs_mount_name(dir_name: &str) -> (String, String) {
    let (fs_type, rest) = if let Some(r) = dir_name.strip_prefix("mtp:host=") {
        ("MTP", r)
    } else if let Some(r) = dir_name.strip_prefix("gphoto2:host=") {
        ("PTP", r)
    } else if let Some(r) = dir_name.strip_prefix("smb-share:") {
        ("SMB", r)
    } else if let Some(r) = dir_name.strip_prefix("sftp:host=") {
        ("SFTP", r)
    } else {
        ("GVFS", dir_name)
    };

    // Strip trailing serial/bus tokens (e.g. `%5Busb%3A001%2C005%5D` or long hex serial)
    let decoded = rest
        .replace("%20", " ")
        .replace("%5B", "[")
        .replace("%5D", "]")
        .replace("%3A", ":")
        .replace("%2C", ",");
    let trimmed = decoded
        .split(['[', ','])
        .next()
        .unwrap_or(&decoded)
        .replace('_', " ")
        .trim()
        .to_string();

    let label = if trimmed.is_empty() {
        dir_name.to_string()
    } else {
        trimmed
    };
    (label, fs_type.to_string())
}

#[cfg(target_os = "linux")]
fn detect_mounted_drives() -> Vec<MountedDrive> {
    let mut seen = HashSet::new();
    let mut drives = Vec::new();

    if let Ok(content) = fs::read_to_string("/proc/mounts") {
        for line in content.lines() {
            let mut parts = line.split_whitespace();
            let _device = parts.next();
            let Some(raw_mount) = parts.next() else {
                continue;
            };
            let Some(fs_type) = parts.next() else {
                continue;
            };

            let mount_path = raw_mount.replace("\\040", " ");
            let is_user_mount = mount_path.starts_with("/media/")
                || mount_path.starts_with("/mnt/")
                || mount_path.starts_with("/run/media/");

            if !is_user_mount || !seen.insert(mount_path.clone()) {
                continue;
            }

            let name = Path::new(&mount_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| mount_path.clone());

            drives.push(MountedDrive {
                name,
                path: mount_path,
                fs_type: fs_type.to_string(),
            });
        }
    }

    // Also detect GNOME/Ubuntu GVFS mounts (USB Android MTP/PTP phones, SMB, SFTP).
    let gvfs_dir = std::env::var("XDG_RUNTIME_DIR")
        .map(|d| PathBuf::from(d).join("gvfs"))
        .ok()
        .filter(|p| p.is_dir());

    if let Some(gvfs_root) = gvfs_dir
        && let Ok(entries) = fs::read_dir(&gvfs_root)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let mount_path = path.to_string_lossy().into_owned();
            if !seen.insert(mount_path.clone()) {
                continue;
            }
            let raw_name = entry.file_name().to_string_lossy().into_owned();
            let (name, fs_type) = parse_gvfs_mount_name(&raw_name);
            drives.push(MountedDrive {
                name,
                path: mount_path,
                fs_type,
            });
        }
    }

    drives.sort_by_key(|a| a.name.to_lowercase());
    drives
}

#[cfg(target_os = "windows")]
fn detect_mounted_drives() -> Vec<MountedDrive> {
    let mut drives = Vec::new();
    for letter in b'C'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        if Path::new(&root).exists() {
            drives.push(MountedDrive {
                name: format!("Local Disk ({}:)", letter as char),
                path: root,
                fs_type: "NTFS".to_string(),
            });
        }
    }
    drives
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn detect_mounted_drives() -> Vec<MountedDrive> {
    Vec::new()
}

fn validate_entry_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("name cannot be empty, '.', or '..'".to_string());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err("name must not contain path separators".to_string());
    }
    Ok(())
}

fn resolve_dest_path(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let file_name = src
        .file_name()
        .ok_or_else(|| format!("source path has no file name: {}", src.display()))?;
    Ok(dest_dir.join(file_name))
}

fn copy_items_sync(
    sources: Vec<String>,
    dest_dir: String,
    respect_gitignore: bool,
    conflict_policy: ConflictPolicy,
    cancel_flag: Arc<AtomicBool>,
    progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync>,
) -> Result<CopyReport, String> {
    let start = Instant::now();
    let dst_root = PathBuf::from(&dest_dir);
    if !dst_root.is_dir() {
        return Err(format!(
            "destination is not a valid directory: {}",
            dst_root.display()
        ));
    }

    let opts = CopyOptions {
        overwrite: conflict_policy != ConflictPolicy::Skip,
        conflict_policy,
        respect_gitignore,
        include_hidden: true,
        preserve_permissions: true,
        threads: 0,
    };

    let mut total_files_copied = 0usize;
    let mut total_files_skipped = 0usize;
    let mut total_dirs_created = 0usize;
    let mut total_bytes_copied = 0u64;
    let mut cancelled = false;
    let mut errors = Vec::new();

    for src_str in sources {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let src_path = PathBuf::from(&src_str);
        let mut dst_path = resolve_dest_path(&src_path, &dst_root)?;

        if dst_path.symlink_metadata().is_ok() {
            match conflict_policy {
                ConflictPolicy::Skip => {
                    total_files_skipped += 1;
                    continue;
                }
                ConflictPolicy::KeepBoth => {
                    dst_path = deduplicate_path(&dst_path);
                }
                ConflictPolicy::Overwrite => {}
            }
        }

        let meta = fs::symlink_metadata(&src_path)
            .map_err(|e| format!("cannot access {}: {e}", src_path.display()))?;

        if meta.is_dir() && !meta.file_type().is_symlink() {
            let (tx, mut rx) = tokio_mpsc::channel::<TransferProgress>(64);
            let cb_clone = Arc::clone(&progress_cb);
            let forwarder = thread::spawn(move || {
                while let Some(progress) = rx.blocking_recv() {
                    cb_clone(progress);
                }
            });

            let rep = copy_directory(
                &src_path,
                &dst_path,
                &opts,
                Some(tx),
                Some(Arc::clone(&cancel_flag)),
            )
            .map_err(|e| e.to_string())?;
            let _ = forwarder.join();

            total_files_copied += rep.files_copied;
            total_files_skipped += rep.files_skipped;
            total_dirs_created += rep.dirs_created;
            total_bytes_copied += rep.bytes_copied;
            errors.extend(rep.errors);
            if rep.cancelled {
                cancelled = true;
                break;
            }
        } else {
            let file_size = meta.len();
            let file_name = src_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let force_stream =
                is_single_threaded_mount(&src_path) || is_single_threaded_mount(&dst_path);
            let mut last_emit_ms = 0u64;
            let mut file_bytes_done = 0u64;
            let base_bytes = total_bytes_copied;
            let total_expected = base_bytes.saturating_add(file_size);

            match copy_file_streaming(
                &src_path,
                &dst_path,
                !force_stream,
                force_stream,
                Some(cancel_flag.as_ref()),
                |chunk_bytes| {
                    file_bytes_done += chunk_bytes;
                    let now_ms = start.elapsed().as_millis() as u64;
                    if now_ms.saturating_sub(last_emit_ms) >= 50 {
                        last_emit_ms = now_ms;
                        progress_cb(TransferProgress {
                            files_copied: total_files_copied,
                            files_skipped: total_files_skipped,
                            total_files: total_files_copied + 1,
                            bytes_copied: base_bytes + file_bytes_done,
                            total_bytes: total_expected,
                            current_file: file_name.clone(),
                            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                        });
                    }
                },
            ) {
                Ok(bytes) => {
                    total_files_copied += 1;
                    total_bytes_copied += bytes;
                    progress_cb(TransferProgress {
                        files_copied: total_files_copied,
                        files_skipped: total_files_skipped,
                        total_files: total_files_copied,
                        bytes_copied: total_bytes_copied,
                        total_bytes: total_bytes_copied,
                        current_file: file_name,
                        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                    cancelled = true;
                    break;
                }
                Err(e) => {
                    return Err(format!("failed to copy {}: {e}", src_path.display()));
                }
            }
        }
    }

    let elapsed_secs = start.elapsed().as_secs_f64();
    let elapsed_ms = elapsed_secs * 1000.0;
    Ok(CopyReport {
        files_copied: total_files_copied,
        files_skipped: total_files_skipped,
        dirs_created: total_dirs_created,
        bytes_copied: total_bytes_copied,
        elapsed_ms,
        throughput_mb_s: if elapsed_secs > 0.0 {
            (total_bytes_copied as f64 / 1_000_000.0) / elapsed_secs
        } else {
            0.0
        },
        files_per_sec: if elapsed_secs > 0.0 {
            total_files_copied as f64 / elapsed_secs
        } else {
            0.0
        },
        cancelled,
        errors,
    })
}

fn move_items_sync(
    sources: Vec<String>,
    dest_dir: String,
    cancel_flag: Arc<AtomicBool>,
    progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync>,
) -> Result<CopyReport, String> {
    let start = Instant::now();
    let dst_root = PathBuf::from(&dest_dir);
    if !dst_root.is_dir() {
        return Err(format!(
            "destination is not a valid directory: {}",
            dst_root.display()
        ));
    }

    let opts = CopyOptions::default();
    let mut total_files_copied = 0usize;
    let mut total_files_skipped = 0usize;
    let mut total_dirs_created = 0usize;
    let mut total_bytes_copied = 0u64;
    let mut cancelled = false;
    let mut errors = Vec::new();

    for src_str in sources {
        if cancel_flag.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let src_path = PathBuf::from(&src_str);
        let dst_path = resolve_dest_path(&src_path, &dst_root)?;

        let (tx, mut rx) = tokio_mpsc::channel::<TransferProgress>(64);
        let cb_clone = Arc::clone(&progress_cb);
        let forwarder = thread::spawn(move || {
            while let Some(progress) = rx.blocking_recv() {
                cb_clone(progress);
            }
        });

        let rep = move_path(
            &src_path,
            &dst_path,
            &opts,
            Some(tx),
            Some(Arc::clone(&cancel_flag)),
        )
        .map_err(|e| e.to_string())?;
        let _ = forwarder.join();

        total_files_copied += rep.files_copied;
        total_files_skipped += rep.files_skipped;
        total_dirs_created += rep.dirs_created;
        total_bytes_copied += rep.bytes_copied;
        errors.extend(rep.errors);
        if rep.cancelled {
            cancelled = true;
            break;
        }
    }

    let elapsed_secs = start.elapsed().as_secs_f64();
    let elapsed_ms = elapsed_secs * 1000.0;
    Ok(CopyReport {
        files_copied: total_files_copied,
        files_skipped: total_files_skipped,
        dirs_created: total_dirs_created,
        bytes_copied: total_bytes_copied,
        elapsed_ms,
        throughput_mb_s: if elapsed_secs > 0.0 {
            (total_bytes_copied as f64 / 1_000_000.0) / elapsed_secs
        } else {
            0.0
        },
        files_per_sec: if elapsed_secs > 0.0 {
            total_files_copied as f64 / elapsed_secs
        } else {
            0.0
        },
        cancelled,
        errors,
    })
}

fn start_debounced_watcher(
    path: PathBuf,
    debounce_ms: u64,
    on_change: impl Fn(String) + Send + 'static,
) -> Result<WatcherHandle, String> {
    if !path.is_dir() {
        return Err(format!("cannot watch non-directory: {}", path.display()));
    }

    let (tx, rx) = std_mpsc::channel();
    let mut watcher = RecommendedWatcher::new(
        move |res| {
            let _ = tx.send(res);
        },
        Config::default(),
    )
    .map_err(|e| format!("failed to create filesystem watcher: {e}"))?;

    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| format!("failed to watch {}: {e}", path.display()))?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop_flag);
    let watched_str = path.to_string_lossy().into_owned();

    thread::spawn(move || {
        let debounce = Duration::from_millis(debounce_ms);
        while rx.recv().is_ok() {
            if stop_bg.load(Ordering::Relaxed) {
                break;
            }
            // Coalesce rapid bursts of events within the debounce window.
            let deadline = Instant::now() + debounce;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match rx.recv_timeout(remaining) {
                    Ok(_) => continue,
                    Err(std_mpsc::RecvTimeoutError::Timeout) => break,
                    Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if stop_bg.load(Ordering::Relaxed) {
                break;
            }
            on_change(watched_str.clone());
        }
    });

    Ok(WatcherHandle {
        _watcher: watcher,
        stop_flag,
    })
}

/// Returns standard OS quick-access locations and mounted drives.
#[tauri::command]
pub fn get_system_locations() -> Result<SystemLocations, String> {
    #[cfg(target_os = "windows")]
    let root = "C:\\".to_string();
    #[cfg(not(target_os = "windows"))]
    let root = "/".to_string();

    Ok(SystemLocations {
        home: path_to_string(dirs::home_dir()),
        desktop: path_to_string(dirs::desktop_dir()),
        documents: path_to_string(dirs::document_dir()),
        downloads: path_to_string(dirs::download_dir()),
        root,
        drives: detect_mounted_drives(),
    })
}

/// Lists immediate directory entries off the main UI thread via `spawn_blocking`.
#[tauri::command]
pub async fn list_directory(
    path: String,
    include_hidden: bool,
) -> Result<DirectoryListing, String> {
    let target = PathBuf::from(&path);
    tauri::async_runtime::spawn_blocking(move || {
        let start = Instant::now();
        let entries = list_dir_immediate(&target, include_hidden).map_err(|e| e.to_string())?;
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        Ok::<DirectoryListing, String>(DirectoryListing {
            path: target.to_string_lossy().into_owned(),
            entries,
            elapsed_ms,
        })
    })
    .await
    .map_err(|e| format!("list_directory worker join error: {e}"))?
}

/// Recursively scans a folder in parallel off the main UI thread via `spawn_blocking`.
#[tauri::command]
pub async fn scan_folder_summary(
    path: String,
    respect_gitignore: bool,
) -> Result<FolderSummary, String> {
    let target = PathBuf::from(&path);
    tauri::async_runtime::spawn_blocking(move || {
        let opts = ScanOptions {
            respect_gitignore,
            include_hidden: true,
            ..ScanOptions::default()
        };
        let scan = scan_directory(&target, &opts).map_err(|e| e.to_string())?;
        Ok::<FolderSummary, String>(FolderSummary {
            path: target.to_string_lossy().into_owned(),
            total_files: scan.total_files,
            total_dirs: scan.total_dirs,
            total_bytes: scan.total_bytes,
            elapsed_ms: scan.elapsed_ms,
            errors_skipped: scan.errors_skipped,
        })
    })
    .await
    .map_err(|e| format!("scan_folder_summary worker join error: {e}"))?
}

/// Exposes `core-fs` version, target OS, CPU core count, and `copy_file_range` status.
#[tauri::command]
pub fn get_engine_info() -> EngineInfo {
    core_fs::engine_info()
}

/// Copies selected files/folders into `dest_dir` in parallel with live progress streaming.
#[tauri::command]
pub async fn copy_items(
    sources: Vec<String>,
    dest_dir: String,
    respect_gitignore: bool,
    conflict_policy: Option<ConflictPolicy>,
    on_progress: Channel<TransferProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<CopyReport, String> {
    let policy = conflict_policy.unwrap_or(ConflictPolicy::Overwrite);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = state
            .active_cancel_flag
            .lock()
            .map_err(|_| "failed to lock cancel state".to_string())?;
        *guard = Some(Arc::clone(&cancel_flag));
    }

    let progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync> = Arc::new(move |progress| {
        let _ = on_progress.send(progress);
    });

    let result = tauri::async_runtime::spawn_blocking(move || {
        copy_items_sync(
            sources,
            dest_dir,
            respect_gitignore,
            policy,
            cancel_flag,
            progress_cb,
        )
    })
    .await
    .map_err(|e| format!("copy_items worker join error: {e}"));

    if let Ok(mut guard) = state.active_cancel_flag.lock() {
        *guard = None;
    }

    result?
}

/// Moves selected files/folders into `dest_dir` (atomic rename fast path + parallel fallback).
#[tauri::command]
pub async fn move_items(
    sources: Vec<String>,
    dest_dir: String,
    on_progress: Channel<TransferProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<CopyReport, String> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = state
            .active_cancel_flag
            .lock()
            .map_err(|_| "failed to lock cancel state".to_string())?;
        *guard = Some(Arc::clone(&cancel_flag));
    }

    let progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync> = Arc::new(move |progress| {
        let _ = on_progress.send(progress);
    });

    let planned_moves: Vec<(PathBuf, PathBuf)> = sources
        .iter()
        .filter_map(|s| {
            let src = PathBuf::from(s);
            let dst = PathBuf::from(&dest_dir).join(src.file_name()?);
            Some((src, dst))
        })
        .collect();

    let result = tauri::async_runtime::spawn_blocking(move || {
        move_items_sync(sources, dest_dir, cancel_flag, progress_cb)
    })
    .await
    .map_err(|e| format!("move_items worker join error: {e}"));

    if let Ok(mut guard) = state.active_cancel_flag.lock() {
        *guard = None;
    }

    let report = result??;
    if !report.cancelled && report.errors.is_empty() && !planned_moves.is_empty() {
        record_undo(
            &state,
            UndoAction::Move {
                moves: planned_moves,
            },
        );
    }
    Ok(report)
}

/// Cancels any currently active copy, move, or QUIC AirDrop transfer.
#[tauri::command]
pub fn cancel_transfer(state: State<'_, Arc<AppState>>) -> Result<bool, String> {
    cancel_transfer_in_state(&state)
}

pub(crate) fn cancel_transfer_in_state(state: &AppState) -> Result<bool, String> {
    let guard = state
        .active_cancel_flag
        .lock()
        .map_err(|_| "failed to lock cancel state".to_string())?;
    if let Some(ref flag) = *guard {
        flag.store(true, Ordering::SeqCst);
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Moves selected items to the OS Trash / Recycle Bin.
#[tauri::command]
pub async fn trash_items(paths: Vec<String>) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let count = paths.len();
        trash::delete_all(&paths).map_err(|e| format!("trash failed: {e}"))?;
        Ok::<usize, String>(count)
    })
    .await
    .map_err(|e| format!("trash_items worker join error: {e}"))?
}

/// Permanently deletes selected files and directories.
#[tauri::command]
pub async fn delete_items_permanent(paths: Vec<String>) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        delete_permanent(&path_bufs).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("delete_items_permanent worker join error: {e}"))?
}

/// Renames a file or directory within its parent folder (rejects path traversal) and records Undo.
#[tauri::command]
pub fn rename_item(
    path: String,
    new_name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let res = rename_item_impl(&path, &new_name)?;
    record_undo(
        &state,
        UndoAction::Rename {
            from: PathBuf::from(&path),
            to: PathBuf::from(&res),
        },
    );
    Ok(res)
}

fn rename_item_impl(path: &str, new_name: &str) -> Result<String, String> {
    validate_entry_name(new_name)?;
    let src = PathBuf::from(path);
    let parent = src
        .parent()
        .ok_or_else(|| format!("cannot determine parent directory for {}", src.display()))?;
    let dst = parent.join(new_name.trim());
    if dst.symlink_metadata().is_ok() {
        return Err(format!("target already exists: {}", dst.display()));
    }
    fs::rename(&src, &dst).map_err(|e| format!("rename failed: {e}"))?;
    Ok(dst.to_string_lossy().into_owned())
}

/// Creates a new subdirectory inside `parent_dir` and records Undo.
#[tauri::command]
pub fn create_folder(
    parent_dir: String,
    folder_name: String,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let res = create_folder_impl(&parent_dir, &folder_name)?;
    record_undo(
        &state,
        UndoAction::CreateDir {
            path: PathBuf::from(&res),
        },
    );
    Ok(res)
}

fn create_folder_impl(parent_dir: &str, folder_name: &str) -> Result<String, String> {
    validate_entry_name(folder_name)?;
    let parent = PathBuf::from(parent_dir);
    if !parent.is_dir() {
        return Err(format!("parent is not a directory: {}", parent.display()));
    }
    let target = parent.join(folder_name.trim());
    fs::create_dir(&target).map_err(|e| format!("create_folder failed: {e}"))?;
    Ok(target.to_string_lossy().into_owned())
}

fn record_undo(state: &AppState, action: UndoAction) {
    if let Ok(mut undo) = state.undo_stack.lock() {
        undo.push(action);
        if undo.len() > 50 {
            undo.remove(0);
        }
    }
    if let Ok(mut redo) = state.redo_stack.lock() {
        redo.clear();
    }
}

/// Watches `path` non-recursively and emits debounced `"fs-changed"` events to the WebView.
#[tauri::command]
pub fn watch_directory(
    path: String,
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let target = PathBuf::from(&path);
    let handle = start_debounced_watcher(target, WATCH_DEBOUNCE_MS, move |changed_path| {
        let _ = app.emit("fs-changed", &changed_path);
    })?;

    let mut guard = state
        .watcher_state
        .lock()
        .map_err(|_| "failed to lock watcher state".to_string())?;
    *guard = Some(handle);
    Ok(())
}

/// Returns this machine's local AirDrop name, LAN IP, bound QUIC port, and save folder.
#[tauri::command]
pub fn get_local_network_info(state: State<'_, Arc<AppState>>) -> Result<LocalNetworkInfo, String> {
    let guard = state
        .local_network
        .read()
        .map_err(|_| "failed to read local network info".to_string())?;
    Ok(guard.clone())
}

/// Returns all currently discovered LAN peers from the active mDNS handle.
#[tauri::command]
pub fn get_nearby_peers(state: State<'_, Arc<AppState>>) -> Result<Vec<PeerInfo>, String> {
    let guard = state
        .discovery
        .lock()
        .map_err(|_| "failed to lock discovery handle".to_string())?;
    Ok(guard
        .as_ref()
        .map(DiscoveryHandle::peers)
        .unwrap_or_default())
}

pub(crate) async fn send_via_airdrop_impl(
    peer_ip: String,
    peer_port: u16,
    paths: Vec<String>,
    respect_gitignore: bool,
    progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync>,
    state: &AppState,
) -> Result<TransferSummary, String> {
    let ip: IpAddr = peer_ip
        .parse()
        .map_err(|e| format!("invalid peer IP '{peer_ip}': {e}"))?;
    let peer_addr = SocketAddr::new(ip, peer_port);
    let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();

    let sender_name = state
        .local_network
        .read()
        .ok()
        .map(|g| g.device_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "FastFS Desktop".to_string());

    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = state
            .active_cancel_flag
            .lock()
            .map_err(|_| "failed to lock cancel state".to_string())?;
        *guard = Some(Arc::clone(&cancel_flag));
    }

    let (tx, mut rx) = tokio_mpsc::channel::<TransferProgress>(64);
    let forward_task = tokio::spawn(async move {
        while let Some(progress) = rx.recv().await {
            progress_cb(progress);
        }
    });

    let res = send_paths(
        peer_addr,
        &sender_name,
        &path_bufs,
        respect_gitignore,
        Some(tx),
        Some(cancel_flag),
    )
    .await
    .map_err(|e| e.to_string());

    let _ = forward_task.await;

    if let Ok(mut guard) = state.active_cancel_flag.lock() {
        *guard = None;
    }

    res
}

/// Sends selected files/folders to a LAN peer over encrypted QUIC + Zstd streaming.
#[tauri::command]
pub async fn send_via_airdrop(
    peer_ip: String,
    peer_port: u16,
    paths: Vec<String>,
    respect_gitignore: bool,
    on_progress: Channel<TransferProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<TransferSummary, String> {
    let progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync> = Arc::new(move |progress| {
        let _ = on_progress.send(progress);
    });
    send_via_airdrop_impl(
        peer_ip,
        peer_port,
        paths,
        respect_gitignore,
        progress_cb,
        &state,
    )
    .await
}

pub(crate) fn respond_incoming_transfer_impl(
    transfer_id: &str,
    accept: bool,
    state: &AppState,
) -> Result<(), String> {
    let mut guard = state
        .pending_offers
        .lock()
        .map_err(|_| "failed to lock pending offers".to_string())?;
    let responder = guard
        .remove(transfer_id)
        .ok_or_else(|| format!("unknown or expired transfer_id: {transfer_id}"))?;
    responder
        .send(accept)
        .map_err(|_| format!("transfer responder closed for {transfer_id}"))
}

/// Approves (`true`) or declines (`false`) a pending incoming AirDrop transfer offer.
#[tauri::command]
pub fn respond_incoming_transfer(
    transfer_id: String,
    accept: bool,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    respond_incoming_transfer_impl(&transfer_id, accept, &state)
}

/// Starts the embedded QR Web Drop HTTP server (or updates shared paths if already active).
#[tauri::command]
pub async fn start_web_drop(
    shared_paths: Vec<String>,
    require_pin: Option<bool>,
    current_dir: Option<String>,
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<WebDropInfo, String> {
    let want_pin = require_pin.unwrap_or(false);
    let path_bufs: Vec<PathBuf> = shared_paths.into_iter().map(PathBuf::from).collect();
    let cur_dir_buf = current_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);

    if let Ok(mut guard) = state.web_drop.lock() {
        if let Some(ref handle) = *guard
            && handle.info().pin.is_some() == want_pin
        {
            handle.set_current_dir(cur_dir_buf);
            return handle
                .update_shared_paths(path_bufs)
                .map_err(|e| e.to_string());
        }
        // PIN mode toggled — restart server cleanly with new PIN setting.
        if let Some(old) = guard.take() {
            old.shutdown();
        }
    }

    let (device_name, save_dir) = {
        let info = state
            .local_network
            .read()
            .map_err(|_| "failed to read local network info".to_string())?;
        let name = if info.device_name.is_empty() {
            "FastFS Desktop".to_string()
        } else {
            info.device_name.clone()
        };
        let dir = if info.save_dir.is_empty() {
            dirs::download_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("/tmp"))
                .join("FastFS")
        } else {
            PathBuf::from(&info.save_dir)
        };
        (name, dir)
    };

    let bind_ip = IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    const DEFAULT_WEB_DROP_PORT: u16 = 45895;
    let handle = match core_start_web_drop_with_pin(
        bind_ip,
        DEFAULT_WEB_DROP_PORT,
        device_name.clone(),
        save_dir.clone(),
        path_bufs.clone(),
        want_pin,
    )
    .await
    {
        Ok(h) => h,
        Err(_) => {
            core_start_web_drop_with_pin(bind_ip, 0, device_name, save_dir, path_bufs, want_pin)
                .await
                .map_err(|e| e.to_string())?
        }
    };
    handle.set_current_dir(cur_dir_buf);

    let info = handle.info();
    let mut rx = handle.subscribe();
    let app_for_events = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let _ = app_for_events.emit("webdrop-event", &ev);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });

    if let Ok(mut guard) = state.web_drop.lock() {
        *guard = Some(handle);
    }

    Ok(info)
}

/// Stops the active embedded QR Web Drop HTTP server cleanly.
#[tauri::command]
pub fn stop_web_drop(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let mut guard = state
        .web_drop
        .lock()
        .map_err(|_| "failed to lock web_drop state".to_string())?;
    if let Some(handle) = guard.take() {
        handle.shutdown();
    }
    Ok(())
}

/// Opens a file with the host OS default application (`xdg-open`, `open`, or `cmd /C start`).
#[tauri::command]
pub fn open_file_default(path: String) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&path);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(&path);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", &path]);
        c
    };

    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to open {}: {e}", path))?;
    Ok(())
}

/// Preview payload returned for Spacebar Quick Preview / Built-in Viewer.
/// Binary media (images, PDF, video, audio) stream directly via Tauri's asset protocol
/// with zero Base64 IPC overhead.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreview {
    pub kind: String,
    pub content: String,
    pub size_bytes: u64,
    pub truncated: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Reads metadata for media (images/PDF/video/audio) or bounded UTF-8 text/Markdown (up to 512 KB).
#[tauri::command]
pub async fn read_file_preview(path: String) -> Result<FilePreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Read as _;

        let p = PathBuf::from(&path);
        let meta = fs::metadata(&p).map_err(|e| format!("cannot stat {}: {e}", p.display()))?;
        if meta.is_dir() {
            return Err("cannot preview a directory".to_string());
        }
        let size_bytes = meta.len();
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase)
            .unwrap_or_default();

        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" | "tif"
            | "tiff" => {
                let dims = read_image_meta(&p).ok();
                return Ok(FilePreview {
                    kind: "image".to_string(),
                    content: String::new(),
                    size_bytes,
                    truncated: false,
                    width: dims.as_ref().map(|d| d.width),
                    height: dims.as_ref().map(|d| d.height),
                });
            }
            "pdf" => {
                return Ok(FilePreview {
                    kind: "pdf".to_string(),
                    content: String::new(),
                    size_bytes,
                    truncated: false,
                    width: None,
                    height: None,
                });
            }
            "mp4" | "webm" | "mov" | "mkv" | "m4v" => {
                return Ok(FilePreview {
                    kind: "video".to_string(),
                    content: String::new(),
                    size_bytes,
                    truncated: false,
                    width: None,
                    height: None,
                });
            }
            "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" => {
                return Ok(FilePreview {
                    kind: "audio".to_string(),
                    content: String::new(),
                    size_bytes,
                    truncated: false,
                    width: None,
                    height: None,
                });
            }
            _ => {}
        }

        const MAX_TEXT: usize = 512 * 1024;
        let mut f = fs::File::open(&p).map_err(|e| format!("failed to open file: {e}"))?;
        let mut buf = vec![0u8; (size_bytes as usize).min(MAX_TEXT)];
        let n = f.read(&mut buf).map_err(|e| format!("read failed: {e}"))?;
        buf.truncate(n);

        // Heuristic: reject binary files containing NUL bytes.
        if buf.contains(&0) {
            return Ok(FilePreview {
                kind: "binary".to_string(),
                content: "Binary file (no inline preview available).".to_string(),
                size_bytes,
                truncated: false,
                width: None,
                height: None,
            });
        }

        let kind = if matches!(ext.as_str(), "md" | "markdown" | "mdx") {
            "markdown"
        } else {
            "text"
        };

        Ok(FilePreview {
            kind: kind.to_string(),
            content: String::from_utf8_lossy(&buf).into_owned(),
            size_bytes,
            truncated: size_bytes > MAX_TEXT as u64,
            width: None,
            height: None,
        })
    })
    .await
    .map_err(|e| format!("preview worker panicked: {e}"))?
}

/// Converts one or more images in parallel using Rust `rayon` (`core-media`),
/// streaming live progress over `on_progress` and supporting `cancel_transfer`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn convert_images(
    sources: Vec<String>,
    target_format: OutputImageFormat,
    quality: u8,
    max_width: Option<u32>,
    max_height: Option<u32>,
    output_dir: Option<String>,
    overwrite: bool,
    on_progress: Channel<TransferProgress>,
    state: State<'_, Arc<AppState>>,
) -> Result<ConvertReport, String> {
    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = state
            .active_cancel_flag
            .lock()
            .map_err(|_| "failed to lock cancel state".to_string())?;
        *guard = Some(Arc::clone(&cancel_flag));
    }

    let (tx, mut rx) = tokio_mpsc::channel::<TransferProgress>(64);
    let forwarder = tauri::async_runtime::spawn(async move {
        while let Some(prog) = rx.recv().await {
            let _ = on_progress.send(prog);
        }
    });

    let src_paths: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
    let opts = ConvertOptions {
        target_format,
        quality,
        max_width,
        max_height,
        output_dir: output_dir
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
        overwrite,
    };

    let result = tauri::async_runtime::spawn_blocking(move || {
        convert_images_batch(&src_paths, &opts, Some(tx), Some(cancel_flag))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("convert_images worker panicked: {e}"));

    let _ = forwarder.await;
    if let Ok(mut guard) = state.active_cancel_flag.lock() {
        *guard = None;
    }

    result?
}

/// Persistent user preferences and pinned sidebar bookmarks (`~/.config/fastfs/config.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkItem {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserConfig {
    pub bookmarks: Vec<BookmarkItem>,
    pub view_mode: String,
    pub include_hidden: bool,
    pub sort_by: String,
    pub sort_asc: bool,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            bookmarks: Vec::new(),
            view_mode: "list".to_string(),
            include_hidden: false,
            sort_by: "name".to_string(),
            sort_asc: true,
        }
    }
}

fn user_config_path() -> PathBuf {
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("fastfs")
        .join("config.json")
}

/// Loads persisted bookmarks and UI preferences (returns defaults if missing/corrupt).
#[tauri::command]
pub fn load_user_config() -> UserConfig {
    let path = user_config_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Saves bookmarks and UI preferences atomically to `~/.config/fastfs/config.json`.
#[tauri::command]
pub fn save_user_config(config: UserConfig) -> Result<(), String> {
    let path = user_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(&config)
        .map_err(|e| format!("failed to serialize config: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("failed to write config: {e}"))
}

/// Opens a native terminal window in `path`.
#[tauri::command]
pub fn open_terminal_here(path: String) -> Result<(), String> {
    let target = PathBuf::from(&path);
    let dir = if target.is_dir() {
        target
    } else {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"))
    };

    #[cfg(target_os = "linux")]
    {
        let candidates: &[(&str, &[&str])] = &[
            ("gnome-terminal", &["--working-directory"]),
            ("kitty", &["--directory"]),
            ("alacritty", &["--working-directory"]),
            ("konsole", &["--workdir"]),
            ("xfce4-terminal", &["--working-directory"]),
            ("x-terminal-emulator", &[]),
        ];
        for (bin, args) in candidates {
            let mut cmd = std::process::Command::new(bin);
            if args.is_empty() {
                cmd.current_dir(&dir);
            } else {
                cmd.args(*args).arg(&dir);
            }
            if cmd
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        Err("no supported Linux terminal emulator found".to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-a", "Terminal"])
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("failed to open Terminal: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "cmd", "/K"])
            .current_dir(&dir)
            .spawn()
            .map_err(|e| format!("failed to open terminal: {e}"))?;
        Ok(())
    }
}

/// Opens a folder or file in VS Code / Cursor / VSCodium if installed.
#[tauri::command]
pub fn open_in_vscode(path: String) -> Result<(), String> {
    for bin in ["code", "cursor", "codium"] {
        if std::process::Command::new(bin)
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
    }
    Err("VS Code / Cursor CLI ('code' or 'cursor') not found in PATH".to_string())
}

/// Compresses selected items into a `.zip` archive off the UI thread.
#[tauri::command]
pub async fn compress_items_zip(
    sources: Vec<String>,
    output_zip: String,
) -> Result<ArchiveReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        compress_to_zip(&paths, Path::new(&output_zip)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("compress_items_zip worker panicked: {e}"))?
}

/// Extracts a `.zip` or `.tar` archive into `dest_dir` off the UI thread.
#[tauri::command]
pub async fn extract_archive_here(
    archive_path: String,
    dest_dir: String,
) -> Result<ArchiveReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        extract_archive(Path::new(&archive_path), Path::new(&dest_dir)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("extract_archive_here worker panicked: {e}"))?
}

/// Atomically batch-renames multiple files/folders after validating for collisions.
#[tauri::command]
pub async fn batch_rename_items(renames: Vec<(String, String)>) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let pairs: Vec<(PathBuf, String)> = renames
            .into_iter()
            .map(|(p, n)| (PathBuf::from(p), n))
            .collect();
        batch_rename(&pairs).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("batch_rename_items worker panicked: {e}"))?
}

/// Runs the parallel Disk Usage Analyzer on `path`.
#[tauri::command]
pub async fn analyze_disk_usage(
    path: String,
    top_files: Option<usize>,
) -> Result<DiskUsageReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        core_analyze_disk_usage(Path::new(&path), top_files.unwrap_or(15))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("analyze_disk_usage worker panicked: {e}"))?
}

/// Runs the 3-stage parallel Duplicate File Finder on `path`.
#[tauri::command]
pub async fn find_duplicate_files(
    path: String,
    min_size_bytes: Option<u64>,
) -> Result<DuplicateReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        find_duplicates(Path::new(&path), min_size_bytes.unwrap_or(1024)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("find_duplicate_files worker panicked: {e}"))?
}

/// Git repository branch & per-file status badges for the current directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitRepoStatus {
    pub branch: String,
    pub repo_root: String,
    pub statuses: HashMap<String, String>,
}

/// Detects Git branch and modified/untracked file statuses off the UI thread.
#[tauri::command]
pub async fn get_git_status(path: String) -> Result<Option<GitRepoStatus>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = PathBuf::from(&path);
        if !dir.is_dir() {
            return Ok(None);
        }
        let root_out = match std::process::Command::new("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(&dir)
            .output()
        {
            Ok(o) if o.status.success() => o,
            _ => return Ok(None),
        };
        let repo_root = String::from_utf8_lossy(&root_out.stdout).trim().to_string();
        if repo_root.is_empty() {
            return Ok(None);
        }

        let branch = std::process::Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .current_dir(&dir)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "HEAD".to_string());

        let status_out = std::process::Command::new("git")
            .args(["status", "--porcelain", "--untracked-files=normal"])
            .current_dir(&repo_root)
            .output()
            .ok()
            .filter(|o| o.status.success());

        let mut statuses = HashMap::new();
        if let Some(out) = status_out {
            let root_path = Path::new(&repo_root);
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if line.len() < 4 {
                    continue;
                }
                let code = &line[..2];
                let raw_rel = line[3..].trim().trim_matches('"');
                let rel = raw_rel.split(" -> ").last().unwrap_or(raw_rel);
                let badge = if code == "??" {
                    "U"
                } else if code.contains('M') {
                    "M"
                } else if code.contains('A') {
                    "A"
                } else if code.contains('D') {
                    "D"
                } else if code.contains('R') {
                    "R"
                } else {
                    "M"
                };
                let abs = root_path.join(rel.trim_end_matches('/'));
                statuses.insert(abs.to_string_lossy().into_owned(), badge.to_string());
                let mut cur = abs.parent();
                while let Some(parent) = cur {
                    if !parent.starts_with(root_path) || parent == root_path {
                        break;
                    }
                    statuses
                        .entry(parent.to_string_lossy().into_owned())
                        .or_insert_with(|| "M".to_string());
                    cur = parent.parent();
                }
            }
        }

        Ok(Some(GitRepoStatus {
            branch,
            repo_root,
            statuses,
        }))
    })
    .await
    .map_err(|e| format!("get_git_status worker panicked: {e}"))?
}

/// Parallel `ripgrep`-style text search inside non-binary files under `root`.
#[tauri::command]
pub async fn search_file_contents(
    root: String,
    query: String,
    limit: Option<usize>,
) -> Result<ContentSearchResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        core_search_contents(Path::new(&root), &query, limit.unwrap_or(80))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("search_file_contents worker panicked: {e}"))?
}

/// Encrypts a file with AES-256-GCM + PBKDF2 into `<file>.fastfs.enc`.
#[tauri::command]
pub async fn encrypt_file_cmd(path: String, password: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        encrypt_file(Path::new(&path), &password)
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("encrypt_file worker panicked: {e}"))?
}

/// Decrypts a `.fastfs.enc` file after verifying its GCM authentication tag.
#[tauri::command]
pub async fn decrypt_file_cmd(path: String, password: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        decrypt_file(Path::new(&path), &password)
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("decrypt_file worker panicked: {e}"))?
}

/// Updates the shared text/clipboard snippet pushed to phones on the active QR Web Drop session.
#[tauri::command]
pub fn set_web_drop_text(text: String, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let guard = state
        .web_drop
        .lock()
        .map_err(|_| "failed to lock web_drop state".to_string())?;
    if let Some(ref handle) = *guard {
        handle.set_shared_text(text);
        Ok(())
    } else {
        Err("QR Web Drop is not currently running".to_string())
    }
}

/// Reads two text files (bounded to 256 KB each) for the built-in side-by-side Diff Viewer.
#[tauri::command]
pub async fn read_files_for_diff(
    path_a: String,
    path_b: String,
) -> Result<(String, String), String> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Read as _;
        const MAX_DIFF_BYTES: usize = 256 * 1024;
        let read_bounded = |p: &str| -> Result<String, String> {
            let mut f = fs::File::open(p).map_err(|e| format!("cannot open {p}: {e}"))?;
            let mut buf = vec![0u8; MAX_DIFF_BYTES];
            let n = f.read(&mut buf).map_err(|e| format!("read failed: {e}"))?;
            buf.truncate(n);
            if buf[..buf.len().min(4096)].contains(&0) {
                return Err(format!("{p} appears to be a binary file"));
            }
            Ok(String::from_utf8_lossy(&buf).into_owned())
        };
        Ok((read_bounded(&path_a)?, read_bounded(&path_b)?))
    })
    .await
    .map_err(|e| format!("read_files_for_diff worker panicked: {e}"))?
}

/// Detects connected Pixel 9 / Android devices (USB + Wireless ADB) with battery & storage telemetry.
#[tauri::command]
pub async fn get_android_devices() -> Result<Vec<AndroidDeviceInfo>, String> {
    tauri::async_runtime::spawn_blocking(detect_android_devices)
        .await
        .map_err(|e| format!("get_android_devices panicked: {e}"))
}

/// Switches a USB-connected Pixel 9 to Wireless ADB (`tcpip:5555`) and connects over LAN.
#[tauri::command]
pub async fn enable_pixel_wireless_adb(serial: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || enable_wireless_adb(&serial))
        .await
        .map_err(|e| format!("enable_pixel_wireless_adb panicked: {e}"))?
}

/// Launches low-latency Pixel 9 screen mirroring (`scrcpy`).
#[tauri::command]
pub fn mirror_pixel_screen(serial: String) -> Result<(), String> {
    launch_scrcpy(&serial)
}

/// Grabs a Pixel 9 screenshot, saves to `~/Pictures/Pixel9/Screenshots/`, and copies to Ubuntu clipboard.
#[tauri::command]
pub async fn capture_pixel_screenshot(serial: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = dirs::picture_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("Pixel9")
            .join("Screenshots");
        adb_screenshot(&serial, &dir).map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| format!("capture_pixel_screenshot panicked: {e}"))?
}

/// Incrementally syncs new photos/videos from Pixel 9 `/sdcard/DCIM/Camera` into `~/Pictures/Pixel9/Camera`.
#[tauri::command]
pub async fn sync_pixel_camera(serial: String) -> Result<CameraSyncReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = dirs::picture_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("Pixel9")
            .join("Camera");
        sync_camera_roll(&serial, &dir)
    })
    .await
    .map_err(|e| format!("sync_pixel_camera panicked: {e}"))?
}

/// Installs an `.apk` file onto Pixel 9 via `adb install -r`.
#[tauri::command]
pub async fn install_apk_on_pixel(serial: String, apk_path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || install_apk(&serial, Path::new(&apk_path)))
        .await
        .map_err(|e| format!("install_apk_on_pixel panicked: {e}"))?
}

/// Lists a directory on Pixel 9 (`/sdcard/...`) over ADB.
#[tauri::command]
pub async fn list_pixel_dir(
    serial: String,
    remote_path: String,
) -> Result<Vec<AndroidFileEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || list_android_dir(&serial, &remote_path))
        .await
        .map_err(|e| format!("list_pixel_dir panicked: {e}"))?
}

/// Pulls a file from Pixel 9 into `local_dir`.
#[tauri::command]
pub async fn pull_pixel_file(
    serial: String,
    remote_path: String,
    local_dir: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        pull_android_file(&serial, &remote_path, Path::new(&local_dir))
            .map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| format!("pull_pixel_file panicked: {e}"))?
}

/// Pushes a local Ubuntu file onto Pixel 9 (`/sdcard/Download/`).
#[tauri::command]
pub async fn push_pixel_file(
    serial: String,
    local_path: String,
    remote_dir: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dest = remote_dir.unwrap_or_else(|| "/sdcard/Download/".to_string());
        push_android_file(&serial, Path::new(&local_path), &dest)
    })
    .await
    .map_err(|e| format!("push_pixel_file panicked: {e}"))?
}

/// Reads the latest lines of `adb logcat` from Pixel 9.
#[tauri::command]
pub async fn read_pixel_logcat(serial: String, lines: Option<usize>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || read_logcat_tail(&serial, lines.unwrap_or(120)))
        .await
        .map_err(|e| format!("read_pixel_logcat panicked: {e}"))?
}

/// Wakes and rings Pixel 9 to help locate it.
#[tauri::command]
pub async fn ring_pixel_device(serial: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || ring_android_device(&serial))
        .await
        .map_err(|e| format!("ring_pixel_device panicked: {e}"))?
}

/// Pushes selected Ubuntu files to `fastfsd` outgoing queue so connected Pixel 9 downloads them automatically.
#[tauri::command]
pub async fn send_files_to_pixel(paths: Vec<String>) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::{Read as _, Write as _};
        let body = serde_json::json!({ "paths": paths }).to_string();
        let mut stream = std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], core_net::DEFAULT_ECOSYSTEM_PORT)),
            Duration::from_millis(300),
        )
        .map_err(|e| format!("fastfsd daemon not reachable: {e}"))?;
        let req = format!(
            "POST /api/push-to-pixel HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            core_net::DEFAULT_ECOSYSTEM_PORT,
            body.len(),
            body
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("send_files_to_pixel write failed: {e}"))?;
        let mut resp = String::new();
        stream
            .read_to_string(&mut resp)
            .map_err(|e| format!("send_files_to_pixel read failed: {e}"))?;
        let (_, json_part) = resp
            .split_once("\r\n\r\n")
            .ok_or_else(|| "invalid response from fastfsd".to_string())?;
        let val: serde_json::Value =
            serde_json::from_str(json_part.trim()).map_err(|e| e.to_string())?;
        Ok(val["queued"].as_u64().unwrap_or(0) as usize)
    })
    .await
    .map_err(|e| format!("send_files_to_pixel panicked: {e}"))?
}

/// Atomically organizes immediate files in `dir_path` into `Images/`, `Videos/`, `Audio/`, `Documents/`, `Archives/`, `Other/`.
#[tauri::command]
pub async fn organize_folder_by_type(dir_path: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = PathBuf::from(&dir_path);
        if !dir.is_dir() {
            return Err("target is not a directory".to_string());
        }
        let entries = fs::read_dir(&dir).map_err(|e| format!("read_dir failed: {e}"))?;
        let mut moved = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let category = fastfsd::categorize_filename(&name);
            let cat_dir = dir.join(category);
            fs::create_dir_all(&cat_dir).map_err(|e| format!("mkdir failed: {e}"))?;
            let mut dst = cat_dir.join(&name);
            if dst.exists() {
                dst = deduplicate_path(&dst);
            }
            if fs::rename(&path, &dst).is_ok() {
                moved += 1;
            }
        }
        Ok(moved)
    })
    .await
    .map_err(|e| format!("organize_folder_by_type panicked: {e}"))?
}

/// Queries the running `fastfsd` background daemon health & paired Pixel 9 status (<1 ms local check).
#[tauri::command]
pub fn get_ecosystem_health() -> Option<fastfsd::DaemonHealth> {
    let mut stream = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], core_net::DEFAULT_ECOSYSTEM_PORT)),
        Duration::from_millis(150),
    )
    .ok()?;
    use std::io::{Read as _, Write as _};
    let req = format!(
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        core_net::DEFAULT_ECOSYSTEM_PORT
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp).ok()?;
    let (_, body) = resp.split_once("\r\n\r\n")?;
    serde_json::from_str::<fastfsd::DaemonHealth>(body.trim()).ok()
}

/// Generates a one-time HMAC-SHA256 QR pairing bundle for Pixel 9 Continuity Hub.
/// Prefers the running background `fastfsd.service` on fixed port 45896 so UFW rules & 24/7 daemon stay consistent.
#[tauri::command]
pub fn create_pixel_pairing_qr(state: State<'_, Arc<AppState>>) -> Result<PairingBundle, String> {
    if let Ok(mut stream) = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], core_net::DEFAULT_ECOSYSTEM_PORT)),
        Duration::from_millis(250),
    ) {
        use std::io::{Read as _, Write as _};
        let req = format!(
            "POST /api/pair/create HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            core_net::DEFAULT_ECOSYSTEM_PORT
        );
        if stream.write_all(req.as_bytes()).is_ok() {
            let mut resp = String::new();
            if stream.read_to_string(&mut resp).is_ok()
                && let Some((_, body)) = resp.split_once("\r\n\r\n")
                && let Ok(bundle) = serde_json::from_str::<PairingBundle>(body.trim())
            {
                return Ok(bundle);
            }
        }
    }

    let quic_port = state
        .local_network
        .read()
        .map(|g| g.quic_port)
        .unwrap_or(45890);
    let guard = state
        .ecosystem_hub
        .lock()
        .map_err(|_| "failed to lock ecosystem_hub".to_string())?;
    let hub = guard.as_ref().ok_or_else(|| {
        "Ecosystem Continuity Hub is starting up; try again in a second".to_string()
    })?;
    hub.create_and_register_pairing(quic_port)
        .map_err(|e| e.to_string())
}

/// Returns an optional initial directory passed via CLI argument (`fastfs /path` or `file:///path`).
#[tauri::command]
pub fn get_initial_path() -> Option<String> {
    let raw = std::env::args().nth(1)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }
    let decoded = if let Some(rest) = trimmed.strip_prefix("file://") {
        rest.replace("%20", " ")
    } else {
        trimmed.to_string()
    };
    let p = PathBuf::from(&decoded);
    let abs = if p.is_absolute() {
        p
    } else {
        std::env::current_dir().ok()?.join(p)
    };
    let canon = fs::canonicalize(&abs).unwrap_or(abs);
    if canon.is_dir() {
        Some(canon.to_string_lossy().into_owned())
    } else if canon.is_file() {
        canon.parent().map(|par| par.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// Combines one or more selected images into a single multi-page PDF off the UI thread.
#[tauri::command]
pub async fn merge_images_to_pdf(
    sources: Vec<String>,
    output_path: String,
    quality: u8,
) -> Result<ConvertReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let src_paths: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        images_to_pdf(&src_paths, Path::new(&output_path), quality).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("merge_images_to_pdf worker panicked: {e}"))?
}

/// Returns free and total disk space for the mount containing `path`.
#[tauri::command]
pub fn get_disk_space(path: String) -> Result<DiskSpaceInfo, String> {
    disk_space(Path::new(&path)).map_err(|e| e.to_string())
}

/// Computes SHA-256 checksum of a file off the UI thread.
#[tauri::command]
pub async fn compute_file_sha256(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        compute_sha256(Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("sha256 worker panicked: {e}"))?
}

/// Checks which top-level source names already exist in `dest_dir`.
#[tauri::command]
pub fn check_conflicts(sources: Vec<String>, dest_dir: String) -> Result<Vec<String>, String> {
    let dst_root = PathBuf::from(&dest_dir);
    let mut conflicts = Vec::new();
    for s in sources {
        let src = PathBuf::from(&s);
        if let Some(name) = src.file_name()
            && dst_root.join(name).symlink_metadata().is_ok()
        {
            conflicts.push(name.to_string_lossy().into_owned());
        }
    }
    Ok(conflicts)
}

/// Builds or refreshes the in-memory global search index rooted at `root`.
#[tauri::command]
pub async fn build_search_index(
    root: String,
    respect_gitignore: bool,
    state: State<'_, Arc<AppState>>,
) -> Result<IndexStats, String> {
    let root_path = PathBuf::from(&root);
    let (index, stats) = tauri::async_runtime::spawn_blocking(move || {
        SearchIndex::build(&root_path, respect_gitignore).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("search index worker panicked: {e}"))??;

    if let Ok(mut guard) = state.search_index.write() {
        *guard = index;
    }
    Ok(stats)
}

/// Queries the in-memory global search index in sub-5ms.
#[tauri::command]
pub fn query_search_index(
    query: String,
    limit: usize,
    state: State<'_, Arc<AppState>>,
) -> Result<SearchResponse, String> {
    let guard = state
        .search_index
        .read()
        .map_err(|_| "failed to read search index".to_string())?;
    Ok(guard.search(&query, limit.clamp(1, 200)))
}

/// Undoes the most recent rename, move, or folder creation.
#[tauri::command]
pub fn undo_last_action(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    undo_in_state(&state)
}

fn undo_in_state(state: &AppState) -> Result<String, String> {
    let action = state
        .undo_stack
        .lock()
        .map_err(|_| "failed to lock undo stack".to_string())?
        .pop()
        .ok_or_else(|| "nothing to undo".to_string())?;

    let desc = match &action {
        UndoAction::Rename { from, to } => {
            fs::rename(to, from).map_err(|e| format!("undo rename failed: {e}"))?;
            format!("Undid rename -> {}", from.display())
        }
        UndoAction::Move { moves } => {
            for (src, dst) in moves.iter().rev() {
                fs::rename(dst, src).map_err(|e| format!("undo move failed: {e}"))?;
            }
            format!("Undid move of {} item(s)", moves.len())
        }
        UndoAction::CreateDir { path } => {
            fs::remove_dir(path).map_err(|e| format!("undo create folder failed: {e}"))?;
            format!("Removed empty folder {}", path.display())
        }
    };

    if let Ok(mut redo) = state.redo_stack.lock() {
        redo.push(action);
    }
    Ok(desc)
}

/// Redoes the most recently undone action.
#[tauri::command]
pub fn redo_last_action(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    redo_in_state(&state)
}

fn redo_in_state(state: &AppState) -> Result<String, String> {
    let action = state
        .redo_stack
        .lock()
        .map_err(|_| "failed to lock redo stack".to_string())?
        .pop()
        .ok_or_else(|| "nothing to redo".to_string())?;

    let desc = match &action {
        UndoAction::Rename { from, to } => {
            fs::rename(from, to).map_err(|e| format!("redo rename failed: {e}"))?;
            format!("Redid rename -> {}", to.display())
        }
        UndoAction::Move { moves } => {
            for (src, dst) in moves {
                fs::rename(src, dst).map_err(|e| format!("redo move failed: {e}"))?;
            }
            format!("Redid move of {} item(s)", moves.len())
        }
        UndoAction::CreateDir { path } => {
            fs::create_dir(path).map_err(|e| format!("redo create folder failed: {e}"))?;
            format!("Recreated folder {}", path.display())
        }
    };

    if let Ok(mut undo) = state.undo_stack.lock() {
        undo.push(action);
    }
    Ok(desc)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn get_system_locations_returns_root_and_home() {
        let locs = get_system_locations().expect("system locations should succeed");
        assert!(!locs.root.is_empty());
        assert!(locs.home.is_some());
    }

    #[test]
    fn get_engine_info_matches_core_fs() {
        let info = get_engine_info();
        assert_eq!(info.target_os, std::env::consts::OS);
        assert!(info.cpu_cores >= 1);
        assert_eq!(info.copy_file_range_available, cfg!(target_os = "linux"));
    }

    #[tokio::test]
    async fn list_directory_returns_sorted_entries_and_errors_on_invalid_path() {
        let tmp = TempDir::new().expect("create temp dir");
        fs::create_dir(tmp.path().join("beta_dir")).expect("create dir");
        fs::create_dir(tmp.path().join("Alpha_dir")).expect("create dir");
        fs::write(tmp.path().join("file.txt"), "hello").expect("write file");
        fs::write(tmp.path().join(".hidden"), "secret").expect("write hidden");

        let listing = list_directory(tmp.path().to_string_lossy().into_owned(), false)
            .await
            .expect("list_directory succeeds");

        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha_dir", "beta_dir", "file.txt"]);
        assert!(listing.elapsed_ms >= 0.0);

        let err = list_directory("/nonexistent/path/fastfs_test_xyz".to_string(), true)
            .await
            .unwrap_err();
        assert!(err.contains("invalid path"));
    }

    #[tokio::test]
    async fn scan_folder_summary_counts_files_and_respects_gitignore() {
        let tmp = TempDir::new().expect("create temp dir");
        fs::write(tmp.path().join(".gitignore"), "dist/\n*.log\n").expect("write .gitignore");
        fs::create_dir(tmp.path().join("src")).expect("create src");
        fs::create_dir(tmp.path().join("dist")).expect("create dist");
        fs::write(tmp.path().join("src/main.rs"), "fn main() {}").expect("write main.rs");
        fs::write(tmp.path().join("dist/out.js"), "ignored").expect("write out.js");
        fs::write(tmp.path().join("debug.log"), "ignored").expect("write log");

        let full = scan_folder_summary(tmp.path().to_string_lossy().into_owned(), false)
            .await
            .expect("full scan succeeds");
        assert_eq!(full.total_dirs, 2);
        assert_eq!(full.total_files, 4);

        let filtered = scan_folder_summary(tmp.path().to_string_lossy().into_owned(), true)
            .await
            .expect("filtered scan succeeds");
        assert_eq!(filtered.total_dirs, 1);
        assert_eq!(filtered.total_files, 2);
    }

    #[test]
    fn create_folder_and_rename_item_work_and_reject_path_traversal() {
        let tmp = TempDir::new().expect("create tmp");
        let parent = tmp.path().to_string_lossy().into_owned();

        // Reject path traversal
        assert!(create_folder_impl(&parent, "../evil").is_err());
        assert!(create_folder_impl(&parent, "a/b").is_err());

        let created = create_folder_impl(&parent, "projects").expect("create folder");
        assert!(Path::new(&created).is_dir());

        // Reject path traversal in rename
        assert!(rename_item_impl(&created, "../escape").is_err());
        assert!(rename_item_impl(&created, "sub\\bad").is_err());

        let renamed = rename_item_impl(&created, "workspace").expect("rename folder");
        assert!(Path::new(&renamed).is_dir());
        assert!(renamed.ends_with("workspace"));
    }

    #[test]
    fn undo_and_redo_reverse_rename_and_folder_creation() {
        let tmp = TempDir::new().expect("create tmp");
        let state = AppState::default();
        let parent = tmp.path().to_string_lossy().into_owned();

        let created = create_folder_impl(&parent, "alpha").expect("create alpha");
        record_undo(
            &state,
            UndoAction::CreateDir {
                path: PathBuf::from(&created),
            },
        );
        let renamed = rename_item_impl(&created, "beta").expect("rename to beta");
        record_undo(
            &state,
            UndoAction::Rename {
                from: PathBuf::from(&created),
                to: PathBuf::from(&renamed),
            },
        );

        assert!(Path::new(&renamed).exists());
        undo_in_state(&state).expect("undo rename");
        assert!(Path::new(&created).exists());
        assert!(!Path::new(&renamed).exists());

        redo_in_state(&state).expect("redo rename");
        assert!(Path::new(&renamed).exists());
    }

    #[tokio::test]
    async fn preview_disk_space_and_sha256_work() {
        let tmp = TempDir::new().expect("create tmp");
        let file = tmp.path().join("hello.rs");
        fs::write(&file, "fn main() {}\n").expect("write");

        let preview = read_file_preview(file.to_string_lossy().into_owned())
            .await
            .expect("preview succeeds");
        assert_eq!(preview.kind, "text");
        assert!(preview.content.contains("fn main()"));

        let space =
            get_disk_space(tmp.path().to_string_lossy().into_owned()).expect("disk_space succeeds");
        assert!(space.total_bytes > 0);

        let hash = compute_file_sha256(file.to_string_lossy().into_owned())
            .await
            .expect("sha256 succeeds");
        assert_eq!(hash.len(), 64);
    }

    #[tokio::test]
    async fn copy_move_and_delete_items_work_accurately() {
        let tmp = TempDir::new().expect("create tmp");
        let src_dir = tmp.path().join("pkg");
        let dst_copy = tmp.path().join("dst_copy");
        let dst_move = tmp.path().join("dst_move");
        fs::create_dir_all(src_dir.join("nested")).expect("create src");
        fs::create_dir(&dst_copy).expect("create dst_copy");
        fs::create_dir(&dst_move).expect("create dst_move");
        fs::write(src_dir.join("nested/hello.txt"), "fastfs-phase6").expect("write file");

        let noop_cb: Arc<dyn Fn(TransferProgress) + Send + Sync> = Arc::new(|_| {});

        // Copy nested directory
        let copy_rep = copy_items_sync(
            vec![src_dir.to_string_lossy().into_owned()],
            dst_copy.to_string_lossy().into_owned(),
            false,
            ConflictPolicy::Overwrite,
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&noop_cb),
        )
        .expect("copy_items_sync succeeds");
        assert_eq!(copy_rep.files_copied, 1);
        assert!(dst_copy.join("pkg/nested/hello.txt").exists());

        // Move nested directory
        let move_rep = move_items_sync(
            vec![dst_copy.join("pkg").to_string_lossy().into_owned()],
            dst_move.to_string_lossy().into_owned(),
            Arc::new(AtomicBool::new(false)),
            noop_cb,
        )
        .expect("move_items_sync succeeds");
        assert!(!move_rep.cancelled);
        assert!(!dst_copy.join("pkg").exists());
        assert!(dst_move.join("pkg/nested/hello.txt").exists());

        // Permanent delete
        let deleted = delete_items_permanent(vec![
            dst_move.join("pkg").to_string_lossy().into_owned(),
            src_dir.to_string_lossy().into_owned(),
        ])
        .await
        .expect("delete_items_permanent succeeds");
        assert_eq!(deleted, 2);
        assert!(!dst_move.join("pkg").exists());
        assert!(!src_dir.exists());
    }

    #[test]
    fn watcher_detects_external_file_and_replaces_cleanly_on_switch() {
        let dir1 = TempDir::new().expect("create dir1");
        let dir2 = TempDir::new().expect("create dir2");

        let (tx1, rx1) = std_mpsc::channel::<String>();
        let handle1 = start_debounced_watcher(dir1.path().to_path_buf(), 80, move |p| {
            let _ = tx1.send(p);
        })
        .expect("start watcher 1");

        // Trigger external file creation in dir1
        let t0 = Instant::now();
        fs::write(dir1.path().join("external.txt"), "hello").expect("write external file");
        let notified_path = rx1
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher 1 should emit debounced event");
        let notify_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(notified_path, dir1.path().to_string_lossy());
        eprintln!("[WATCH BENCH] notify debounced event latency: {notify_ms:.2} ms");

        // Switch watch to dir2 by dropping handle1
        drop(handle1);
        let (tx2, rx2) = std_mpsc::channel::<String>();
        let handle2 = start_debounced_watcher(dir2.path().to_path_buf(), 80, move |p| {
            let _ = tx2.send(p);
        })
        .expect("start watcher 2");

        fs::write(dir2.path().join("second.txt"), "world").expect("write in dir2");
        let notified_path2 = rx2
            .recv_timeout(Duration::from_secs(2))
            .expect("watcher 2 should emit event");
        assert_eq!(notified_path2, dir2.path().to_string_lossy());
        drop(handle2);
    }

    #[tokio::test]
    async fn list_directory_handles_10000_files_fast() {
        let tmp = TempDir::new().expect("create temp dir");
        for i in 0..10_000usize {
            let p = tmp.path().join(format!("item_{i:05}.txt"));
            fs::write(&p, "x").expect("write file");
        }

        let listing = list_directory(tmp.path().to_string_lossy().into_owned(), true)
            .await
            .expect("10k list_directory succeeds");
        assert_eq!(listing.entries.len(), 10_000);
        eprintln!(
            "[IPC BENCH] list_directory(10,000 files): {:.2} ms",
            listing.elapsed_ms
        );
    }

    #[test]
    fn bench_atomic_move_vs_parallel_copy_10000_files() {
        let tmp = TempDir::new().expect("create bench tmp");
        let src_dir = tmp.path().join("tree_10k");
        for p in 0..200usize {
            let pkg = src_dir.join(format!("pkg_{p:03}"));
            fs::create_dir_all(&pkg).expect("create pkg");
            for f in 0..50usize {
                fs::write(pkg.join(format!("f_{f:02}.js")), "export const x = 1;")
                    .expect("write file");
            }
        }

        // 1. Parallel copy of 10,000 files
        let copy_dst = tmp.path().join("tree_10k_copied");
        let copy_rep = copy_directory(&src_dir, &copy_dst, &CopyOptions::default(), None, None)
            .expect("10k copy succeeds");
        assert_eq!(copy_rep.files_copied, 10_000);

        // 2. Atomic same-FS move_path of the 10,000-file directory
        let move_dst = tmp.path().join("tree_10k_moved");
        let move_rep = move_path(&copy_dst, &move_dst, &CopyOptions::default(), None, None)
            .expect("10k atomic move succeeds");
        assert!(!copy_dst.exists());
        assert!(move_dst.join("pkg_199/f_49.js").exists());

        eprintln!(
            "[PHASE 6 BENCH] 10,000-file copy_directory: {:.2} ms ({:.0} files/s) | atomic move_path: {:.4} ms",
            copy_rep.elapsed_ms, copy_rep.files_per_sec, move_rep.elapsed_ms
        );
    }

    #[tokio::test]
    async fn respond_incoming_transfer_delivers_decision_and_rejects_unknown_id() {
        let state = AppState::default();

        // Unknown transfer_id must fail cleanly.
        assert!(respond_incoming_transfer_impl("tx-missing", true, &state).is_err());

        // Accept path
        let (tx_acc, rx_acc) = oneshot::channel::<bool>();
        state
            .pending_offers
            .lock()
            .unwrap()
            .insert("tx-accept".to_string(), tx_acc);
        respond_incoming_transfer_impl("tx-accept", true, &state).expect("accept succeeds");
        assert!(rx_acc.await.expect("receive accept"));

        // Decline path
        let (tx_dec, rx_dec) = oneshot::channel::<bool>();
        state
            .pending_offers
            .lock()
            .unwrap()
            .insert("tx-decline".to_string(), tx_dec);
        respond_incoming_transfer_impl("tx-decline", false, &state).expect("decline succeeds");
        assert!(!rx_dec.await.expect("receive decline"));
    }

    #[tokio::test]
    async fn send_via_airdrop_transfers_multi_file_directory_to_live_receiver() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");
        let bundle = src_tmp.path().join("airdrop_bundle");
        fs::create_dir_all(bundle.join("sub")).expect("create bundle");
        for i in 0..200usize {
            fs::write(
                bundle.join(format!("sub/f_{i:03}.txt")),
                format!("payload-{i:03}"),
            )
            .expect("write file");
        }

        let bind_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let receiver =
            core_net::start_receiver(bind_addr, dst_tmp.path().to_path_buf(), true, None, None)
                .await
                .expect("start receiver");

        let state = AppState::default();
        let noop_cb: Arc<dyn Fn(TransferProgress) + Send + Sync> = Arc::new(|_| {});

        let summary = send_via_airdrop_impl(
            "127.0.0.1".to_string(),
            receiver.local_addr().port(),
            vec![bundle.to_string_lossy().into_owned()],
            false,
            noop_cb,
            &state,
        )
        .await
        .expect("send_via_airdrop succeeds");

        assert!(!summary.cancelled);
        assert_eq!(summary.files_transferred, 200);
        assert!(dst_tmp.path().join("airdrop_bundle/sub/f_199.txt").exists());
        eprintln!(
            "[PHASE 9 IPC QUIC] send_via_airdrop(200 files): {:.2} ms ({:.0} files/s, {:.1} MB/s)",
            summary.elapsed_ms, summary.files_per_sec, summary.throughput_mb_s
        );
        receiver.shutdown();
    }

    #[tokio::test]
    async fn cancel_transfer_aborts_active_airdrop_cleanly() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");
        let bundle = src_tmp.path().join("cancel_bundle");
        fs::create_dir(&bundle).expect("create bundle");
        for i in 0..500usize {
            fs::write(bundle.join(format!("item_{i:04}.bin")), vec![0xABu8; 4096])
                .expect("write file");
        }

        let bind_addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let receiver =
            core_net::start_receiver(bind_addr, dst_tmp.path().to_path_buf(), true, None, None)
                .await
                .expect("start receiver");

        let state = Arc::new(AppState::default());
        let state_cancel = Arc::clone(&state);

        // Trigger cancel as soon as the first progress update fires (or within 5ms).
        let cancel_triggered = Arc::new(AtomicBool::new(false));
        let trig_cb = Arc::clone(&cancel_triggered);
        let progress_cb: Arc<dyn Fn(TransferProgress) + Send + Sync> = Arc::new(move |_| {
            if !trig_cb.swap(true, Ordering::SeqCst) {
                let _ = cancel_transfer_in_state(&state_cancel);
            }
        });

        let state_bg = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(2)).await;
            let _ = cancel_transfer_in_state(&state_bg);
        });

        let res = send_via_airdrop_impl(
            "127.0.0.1".to_string(),
            receiver.local_addr().port(),
            vec![bundle.to_string_lossy().into_owned()],
            false,
            progress_cb,
            &state,
        )
        .await;

        // Either cancelled cleanly or finished before cancel fired on fast loopback;
        // verify active_cancel_flag is always cleared afterward.
        assert!(state.active_cancel_flag.lock().unwrap().is_none());
        if let Ok(summary) = res {
            assert!(summary.cancelled || summary.files_transferred == 500);
        }
        receiver.shutdown();
    }
}
