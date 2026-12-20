//! High-speed parallel directory copy engine (`core-fs`).
//!
//! Combines Phase 2's parallel directory scanner, depth-ordered directory
//! pre-creation, a `rayon` work-stealing copy pool, Linux `copy_file_range`
//! zero-copy (via `std::fs::copy`), atomic cancellation, and throttled
//! monotonic progress reporting.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing::debug;

use crate::scanner::{FileEntry, ScanOptions, scan_directory};
use crate::{FsError, Result};

/// Minimum interval (in ms) between time-throttled progress updates.
const PROGRESS_INTERVAL_MS: u64 = 50;
/// File-count cadence for progress updates on fast small-file batches.
const PROGRESS_FILE_BATCH: usize = 256;
/// Files at or above this size (16 MiB) use chunked streaming so multi-GB transfers
/// report smooth live progress and honor cancellation mid-file.
const LARGE_FILE_STREAM_THRESHOLD: u64 = 16 * 1024 * 1024;
/// Buffer size (4 MiB) for chunked large-file and FUSE/MTP streaming copies.
const STREAM_COPY_BUF_SIZE: usize = 4 * 1024 * 1024;
/// Maximum number of per-file error strings stored in [`CopyReport::errors`] to prevent
/// unbounded memory / IPC payload blowups on 100k+ file batches.
const MAX_RECORDED_ERRORS: usize = 100;
/// Abort a batch cleanly if this many consecutive I/O errors occur (e.g. USB/MTP disconnect).
const CONSECUTIVE_IO_ABORT_LIMIT: usize = 32;

/// Returns `true` if `path` resides on a FUSE/GVFS/MTP/PTP/network mount that does not
/// tolerate concurrent multi-threaded I/O (e.g. Android USB MTP via `gvfsd-mtp`).
#[must_use]
pub fn is_single_threaded_mount(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.contains("/gvfs/")
        || s.contains("mtp:")
        || s.contains("gphoto2:")
        || s.contains("smb-share:")
        || s.contains("sftp:")
}

/// How [`copy_directory`] and [`move_path`] handle pre-existing destination files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Overwrite existing files at the destination.
    #[default]
    Overwrite,
    /// Skip files that already exist at the destination.
    Skip,
    /// Keep both files by auto-renaming the incoming file (`name (1).ext`).
    KeepBoth,
}

/// Configuration options for [`copy_directory`].
#[derive(Debug, Clone)]
pub struct CopyOptions {
    /// Overwrite existing files at the destination (default: `true`; overridden by `conflict_policy` when set to `KeepBoth`).
    pub overwrite: bool,
    /// Conflict resolution policy when destination files already exist.
    pub conflict_policy: ConflictPolicy,
    /// Respect `.gitignore` / `.ignore` rules while scanning `src` (default: `false`).
    pub respect_gitignore: bool,
    /// Include hidden (dot-prefixed) files and directories (default: `true`).
    pub include_hidden: bool,
    /// Preserve file permissions on copied files (default: `true`).
    pub preserve_permissions: bool,
    /// Number of worker threads (`0` = auto-detect available CPU cores).
    pub threads: usize,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            overwrite: true,
            conflict_policy: ConflictPolicy::Overwrite,
            respect_gitignore: false,
            include_hidden: true,
            preserve_permissions: true,
            threads: 0,
        }
    }
}

/// Returns a collision-free path by appending ` (1)`, ` (2)`, etc. before the extension.
#[must_use]
pub fn deduplicate_path(target: &Path) -> PathBuf {
    if target.symlink_metadata().is_err() {
        return target.to_path_buf();
    }
    let parent = target.parent().unwrap_or(Path::new(""));
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string());
    let ext = target
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for idx in 1..10_000usize {
        let candidate = parent.join(format!("{stem} ({idx}){ext}"));
        if candidate.symlink_metadata().is_err() {
            return candidate;
        }
    }
    parent.join(format!("{stem}_copy{ext}"))
}

/// Incremental progress snapshot emitted during [`copy_directory`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferProgress {
    /// Number of files successfully copied so far.
    pub files_copied: usize,
    /// Number of files skipped so far (e.g. `overwrite == false`).
    pub files_skipped: usize,
    /// Total number of files scheduled for the operation.
    pub total_files: usize,
    /// Total bytes copied so far.
    pub bytes_copied: u64,
    /// Total bytes scheduled across all files.
    pub total_bytes: u64,
    /// Relative or file name of the most recently processed file.
    pub current_file: String,
    /// Elapsed wall-clock time since the operation started, in milliseconds.
    pub elapsed_ms: f64,
}

/// Final summary returned by [`copy_directory`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopyReport {
    /// Total number of files (and symlinks) copied.
    pub files_copied: usize,
    /// Total number of files skipped because they already existed and `overwrite == false`.
    pub files_skipped: usize,
    /// Total number of directories created at the destination.
    pub dirs_created: usize,
    /// Total bytes copied across all regular files.
    pub bytes_copied: u64,
    /// Total wall-clock elapsed time in milliseconds.
    pub elapsed_ms: f64,
    /// Aggregate copy throughput in megabytes per second (MB/s, 10^6 bytes/s).
    pub throughput_mb_s: f64,
    /// Aggregate file copy rate in files per second.
    pub files_per_sec: f64,
    /// True if the copy was stopped early via `cancel_flag`.
    pub cancelled: bool,
    /// Non-fatal per-file errors encountered during the batch.
    pub errors: Vec<String>,
}

struct CopyState<'a> {
    src: &'a Path,
    dst: &'a Path,
    opts: &'a CopyOptions,
    force_streaming: bool,
    start: Instant,
    total_files: usize,
    total_bytes: u64,
    files_copied: AtomicUsize,
    files_skipped: AtomicUsize,
    bytes_copied: AtomicU64,
    cancelled: AtomicBool,
    aborted_io: AtomicBool,
    consecutive_errors: AtomicUsize,
    total_errors: AtomicUsize,
    cancel_flag: Option<Arc<AtomicBool>>,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
    progress_gate: Mutex<u64>,
    errors: Mutex<Vec<String>>,
}

impl<'a> CopyState<'a> {
    fn is_cancelled(&self) -> bool {
        if self.aborted_io.load(Ordering::Relaxed) {
            return true;
        }
        if let Some(ref flag) = self.cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            self.cancelled.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }

    fn maybe_emit_progress(&self, processed: usize, current_file: &str, force: bool) {
        let Some(ref tx) = self.progress_tx else {
            return;
        };

        let elapsed = self.start.elapsed();
        let elapsed_u64 = elapsed.as_millis() as u64;

        let Ok(mut last_emit_ms) = self.progress_gate.lock() else {
            return;
        };

        let time_due = elapsed_u64.saturating_sub(*last_emit_ms) >= PROGRESS_INTERVAL_MS;
        let batch_due = processed > 0 && processed.is_multiple_of(PROGRESS_FILE_BATCH);

        if force || time_due || batch_due {
            *last_emit_ms = elapsed_u64;
            let snapshot = TransferProgress {
                files_copied: self.files_copied.load(Ordering::Relaxed),
                files_skipped: self.files_skipped.load(Ordering::Relaxed),
                total_files: self.total_files,
                bytes_copied: self.bytes_copied.load(Ordering::Relaxed),
                total_bytes: self.total_bytes,
                current_file: current_file.to_string(),
                elapsed_ms: elapsed.as_secs_f64() * 1000.0,
            };
            let _ = tx.try_send(snapshot);
        }
    }

    fn record_error(&self, path: &Path, err: impl std::fmt::Display) {
        let count = self.total_errors.fetch_add(1, Ordering::Relaxed) + 1;
        let streak = self.consecutive_errors.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut guard) = self.errors.lock()
            && guard.len() < MAX_RECORDED_ERRORS
        {
            guard.push(format!("{}: {err}", path.display()));
        }
        if streak >= CONSECUTIVE_IO_ABORT_LIMIT
            && !self.aborted_io.swap(true, Ordering::Relaxed)
            && let Ok(mut guard) = self.errors.lock()
        {
            guard.push(format!(
                "Aborted after {streak} consecutive I/O errors (device or mount disconnected; {count} total errors)."
            ));
        }
    }

    fn copy_entry(&self, entry: &FileEntry) {
        if self.is_cancelled() {
            return;
        }

        let rel = match entry.path.strip_prefix(self.src) {
            Ok(r) => r,
            Err(e) => {
                self.record_error(&entry.path, e);
                return;
            }
        };
        let mut dest_path = self.dst.join(rel);

        let effective_policy = if !self.opts.overwrite {
            ConflictPolicy::Skip
        } else {
            self.opts.conflict_policy
        };

        if dest_path.symlink_metadata().is_ok() {
            match effective_policy {
                ConflictPolicy::Skip => {
                    let skipped = self.files_skipped.fetch_add(1, Ordering::Relaxed) + 1;
                    let processed = skipped + self.files_copied.load(Ordering::Relaxed);
                    self.maybe_emit_progress(processed, &entry.name, false);
                    return;
                }
                ConflictPolicy::KeepBoth => {
                    dest_path = deduplicate_path(&dest_path);
                }
                ConflictPolicy::Overwrite => {}
            }
        }

        if entry.is_symlink {
            match copy_symlink(&entry.path, &dest_path, self.opts.overwrite) {
                Ok(()) => {
                    self.consecutive_errors.store(0, Ordering::Relaxed);
                    let copied = self.files_copied.fetch_add(1, Ordering::Relaxed) + 1;
                    let processed = copied + self.files_skipped.load(Ordering::Relaxed);
                    self.maybe_emit_progress(processed, &entry.name, false);
                }
                Err(e) => self.record_error(&entry.path, e),
            }
            return;
        }

        let use_streaming = self.force_streaming || entry.size_bytes >= LARGE_FILE_STREAM_THRESHOLD;
        let res = if use_streaming {
            copy_file_streaming(
                &entry.path,
                &dest_path,
                self.opts.preserve_permissions && !self.force_streaming,
                true,
                self.cancel_flag.as_deref(),
                |chunk_bytes| {
                    self.bytes_copied.fetch_add(chunk_bytes, Ordering::Relaxed);
                    let processed = self.files_copied.load(Ordering::Relaxed)
                        + self.files_skipped.load(Ordering::Relaxed);
                    self.maybe_emit_progress(processed, &entry.name, false);
                },
            )
        } else {
            copy_regular_file(&entry.path, &dest_path, self.opts.preserve_permissions).inspect(
                |&bytes| {
                    self.bytes_copied.fetch_add(bytes, Ordering::Relaxed);
                },
            )
        };

        match res {
            Ok(_) => {
                self.consecutive_errors.store(0, Ordering::Relaxed);
                let copied = self.files_copied.fetch_add(1, Ordering::Relaxed) + 1;
                let processed = copied + self.files_skipped.load(Ordering::Relaxed);
                self.maybe_emit_progress(processed, &entry.name, false);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                self.cancelled.store(true, Ordering::Relaxed);
            }
            Err(e) => self.record_error(&entry.path, e),
        }
    }
}

/// Copies a single file with chunked streaming (4 MiB buffer) when the file is large
/// (`>= 16 MiB`) or when `force_streaming` is `true` (e.g., GVFS/MTP mounts).
///
/// Emits `on_chunk(bytes_written)` after each chunk so multi-gigabyte copies report
/// smooth live progress and respond immediately to `cancel_flag`.
pub fn copy_file_streaming<F>(
    src: &Path,
    dst: &Path,
    preserve_permissions: bool,
    force_streaming: bool,
    cancel_flag: Option<&AtomicBool>,
    mut on_chunk: F,
) -> std::io::Result<u64>
where
    F: FnMut(u64),
{
    let size = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    if !force_streaming && size < LARGE_FILE_STREAM_THRESHOLD {
        let bytes = copy_regular_file(src, dst, preserve_permissions)?;
        if bytes > 0 {
            on_chunk(bytes);
        }
        return Ok(bytes);
    }

    let mut reader = File::open(src)?;
    let mut writer = File::create(dst)?;
    let mut buf = vec![0u8; STREAM_COPY_BUF_SIZE];
    let mut total: u64 = 0;

    loop {
        if let Some(flag) = cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            drop(writer);
            let _ = fs::remove_file(dst);
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "transfer cancelled",
            ));
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        total += n as u64;
        on_chunk(n as u64);
    }

    writer.flush()?;

    if preserve_permissions
        && !is_single_threaded_mount(dst)
        && let Ok(meta) = reader.metadata()
    {
        let _ = fs::set_permissions(dst, meta.permissions());
    }

    Ok(total)
}

fn copy_symlink(src: &Path, dst: &Path, overwrite: bool) -> std::io::Result<()> {
    let target = fs::read_link(src)?;
    if overwrite && dst.symlink_metadata().is_ok() {
        let _ = fs::remove_file(dst);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, dst)?;
    }
    #[cfg(not(unix))]
    {
        fs::copy(src, dst)?;
    }
    Ok(())
}

fn copy_regular_file(src: &Path, dst: &Path, preserve_permissions: bool) -> std::io::Result<u64> {
    // On Linux 5.3+, `std::fs::copy` automatically delegates to kernel-space
    // zero-copy `copy_file_range(2)` (with CoW/reflink support on Btrfs/XFS)
    // and copies file mode bits using the already-open source fd, avoiding
    // redundant `stat` + `chmod` syscalls per file.
    let bytes = fs::copy(src, dst)?;

    #[cfg(not(target_os = "linux"))]
    if preserve_permissions && let Ok(meta) = fs::metadata(src) {
        let _ = fs::set_permissions(dst, meta.permissions());
    }
    #[cfg(target_os = "linux")]
    let _ = preserve_permissions;

    Ok(bytes)
}

/// Copies directory `src` into `dst` in parallel using `rayon` and Linux zero-copy.
///
/// 1. Scans `src` in parallel via [`scan_directory`].
/// 2. Pre-creates the destination directory tree in depth order so worker threads
///    never race on missing parent directories.
/// 3. Copies files and symlinks in parallel across worker threads, honoring
///    `cancel_flag` and emitting throttled, monotonic [`TransferProgress`] updates.
pub fn copy_directory(
    src: &Path,
    dst: &Path,
    opts: &CopyOptions,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<CopyReport> {
    let start = Instant::now();

    let single_threaded = is_single_threaded_mount(src) || is_single_threaded_mount(dst);

    // Step 1: Fast parallel scan of source tree (serialized on MTP/GVFS mounts).
    let scan_opts = ScanOptions {
        respect_gitignore: opts.respect_gitignore,
        include_hidden: opts.include_hidden,
        follow_symlinks: false,
        threads: if single_threaded { 1 } else { opts.threads },
    };
    let scan = scan_directory(src, &scan_opts)?;

    // Check cancellation immediately before mutating destination.
    if let Some(ref flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        return Ok(CopyReport {
            files_copied: 0,
            files_skipped: 0,
            dirs_created: 0,
            bytes_copied: 0,
            elapsed_ms,
            throughput_mb_s: 0.0,
            files_per_sec: 0.0,
            cancelled: true,
            errors: Vec::new(),
        });
    }

    // Partition entries into directories and files/symlinks.
    let mut dirs: Vec<PathBuf> = Vec::with_capacity(scan.total_dirs);
    let mut files: Vec<FileEntry> = Vec::with_capacity(scan.total_files);
    for entry in scan.entries {
        if entry.is_dir && !entry.is_symlink {
            dirs.push(entry.path);
        } else {
            files.push(entry);
        }
    }

    // Step 2: Pre-create destination directory tree sorted by depth (shallowest first).
    fs::create_dir_all(dst)?;
    dirs.sort_by_key(|p| p.components().count());

    let mut dirs_created = 0usize;
    let mut dir_errors = Vec::new();
    for dir_path in &dirs {
        if let Ok(rel) = dir_path.strip_prefix(src) {
            let dest_dir = dst.join(rel);
            if !dest_dir.exists() {
                match fs::create_dir_all(&dest_dir) {
                    Ok(()) => dirs_created += 1,
                    Err(e) => dir_errors.push(format!("{}: {e}", dest_dir.display())),
                }
            }
        }
    }

    // Step 3: Parallel file copy via `rayon` (strictly serialized on MTP/GVFS mounts).
    let initial_err_count = dir_errors.len();
    dir_errors.truncate(MAX_RECORDED_ERRORS);
    let state = CopyState {
        src,
        dst,
        opts,
        force_streaming: single_threaded,
        start,
        total_files: files.len(),
        total_bytes: scan.total_bytes,
        files_copied: AtomicUsize::new(0),
        files_skipped: AtomicUsize::new(0),
        bytes_copied: AtomicU64::new(0),
        cancelled: AtomicBool::new(false),
        aborted_io: AtomicBool::new(false),
        consecutive_errors: AtomicUsize::new(0),
        total_errors: AtomicUsize::new(initial_err_count),
        cancel_flag,
        progress_tx,
        progress_gate: Mutex::new(0),
        errors: Mutex::new(dir_errors),
    };

    if single_threaded {
        for entry in &files {
            if state.is_cancelled() {
                break;
            }
            state.copy_entry(entry);
        }
    } else if opts.threads > 0 {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(opts.threads)
            .build()
            .map_err(|e| FsError::Unsupported(format!("failed to build rayon thread pool: {e}")))?;
        pool.install(|| {
            files.par_iter().for_each(|entry| state.copy_entry(entry));
        });
    } else {
        files.par_iter().for_each(|entry| state.copy_entry(entry));
    }

    // Guaranteed final progress update on completion.
    let files_copied = state.files_copied.load(Ordering::Relaxed);
    let files_skipped = state.files_skipped.load(Ordering::Relaxed);
    let bytes_copied = state.bytes_copied.load(Ordering::Relaxed);
    let cancelled = state.cancelled.load(Ordering::Relaxed);
    state.maybe_emit_progress(files_copied + files_skipped, "", true);

    let elapsed_secs = start.elapsed().as_secs_f64();
    let elapsed_ms = elapsed_secs * 1000.0;
    let throughput_mb_s = if elapsed_secs > 0.0 {
        (bytes_copied as f64 / 1_000_000.0) / elapsed_secs
    } else {
        0.0
    };
    let files_per_sec = if elapsed_secs > 0.0 {
        (files_copied as f64) / elapsed_secs
    } else {
        0.0
    };

    let total_errors = state.total_errors.load(Ordering::Relaxed);
    let mut errors = state.errors.into_inner().unwrap_or_default();
    if total_errors > MAX_RECORDED_ERRORS {
        errors.push(format!(
            "...and {} more errors omitted",
            total_errors - MAX_RECORDED_ERRORS
        ));
    }

    debug!(
        src = %src.display(),
        dst = %dst.display(),
        files_copied,
        files_skipped,
        dirs_created,
        bytes_copied,
        elapsed_ms,
        throughput_mb_s,
        cancelled,
        errors = errors.len(),
        "parallel directory copy completed"
    );

    Ok(CopyReport {
        files_copied,
        files_skipped,
        dirs_created,
        bytes_copied,
        elapsed_ms,
        throughput_mb_s,
        files_per_sec,
        cancelled,
        errors,
    })
}

fn is_cross_device_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::CrossesDevices {
        return true;
    }
    #[cfg(unix)]
    if err.raw_os_error() == Some(18) {
        return true;
    }
    false
}

/// Moves a file or directory from `src` to `dst`.
///
/// Attempts an atomic `std::fs::rename` fast path first (microsecond latency on the
/// same filesystem). If `src` and `dst` reside on different mount points (`EXDEV` /
/// `CrossesDevices`), falls back to parallel [`copy_directory`] (or single-file copy)
/// and removes `src` only when the copy completes without cancellation or errors.
pub fn move_path(
    src: &Path,
    dst: &Path,
    opts: &CopyOptions,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<CopyReport> {
    let start = Instant::now();

    let src_meta = fs::symlink_metadata(src).map_err(|_| FsError::NotFound {
        path: src.to_path_buf(),
    })?;

    if let Some(ref flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        return Ok(CopyReport {
            files_copied: 0,
            files_skipped: 0,
            dirs_created: 0,
            bytes_copied: 0,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            throughput_mb_s: 0.0,
            files_per_sec: 0.0,
            cancelled: true,
            errors: Vec::new(),
        });
    }

    if !opts.overwrite && dst.symlink_metadata().is_ok() {
        return Ok(CopyReport {
            files_copied: 0,
            files_skipped: 1,
            dirs_created: 0,
            bytes_copied: 0,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            throughput_mb_s: 0.0,
            files_per_sec: 0.0,
            cancelled: false,
            errors: Vec::new(),
        });
    }

    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }

    // Fast path: atomic rename on the same filesystem.
    match fs::rename(src, dst) {
        Ok(()) => {
            let elapsed_secs = start.elapsed().as_secs_f64();
            let elapsed_ms = elapsed_secs * 1000.0;
            let bytes = if src_meta.is_file() {
                src_meta.len()
            } else {
                0
            };
            if let Some(ref tx) = progress_tx {
                let _ = tx.try_send(TransferProgress {
                    files_copied: 1,
                    files_skipped: 0,
                    total_files: 1,
                    bytes_copied: bytes,
                    total_bytes: bytes,
                    current_file: src
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    elapsed_ms,
                });
            }
            let throughput_mb_s = if elapsed_secs > 0.0 {
                (bytes as f64 / 1_000_000.0) / elapsed_secs
            } else {
                0.0
            };
            let files_per_sec = if elapsed_secs > 0.0 {
                1.0 / elapsed_secs
            } else {
                0.0
            };
            return Ok(CopyReport {
                files_copied: 1,
                files_skipped: 0,
                dirs_created: 0,
                bytes_copied: bytes,
                elapsed_ms,
                throughput_mb_s,
                files_per_sec,
                cancelled: false,
                errors: Vec::new(),
            });
        }
        Err(err) if is_cross_device_error(&err) => {
            // Fall through to cross-device copy + remove.
        }
        Err(err) => return Err(FsError::Io(err)),
    }

    // Cross-device fallback: copy first, remove source only on clean completion.
    if src_meta.is_dir() && !src_meta.file_type().is_symlink() {
        let report = copy_directory(src, dst, opts, progress_tx, cancel_flag)?;
        if !report.cancelled && report.errors.is_empty() {
            fs::remove_dir_all(src)?;
        }
        Ok(report)
    } else {
        let bytes = if src_meta.file_type().is_symlink() {
            copy_symlink(src, dst, opts.overwrite)?;
            0
        } else {
            copy_regular_file(src, dst, opts.preserve_permissions)?
        };
        fs::remove_file(src)?;
        let elapsed_secs = start.elapsed().as_secs_f64();
        let elapsed_ms = elapsed_secs * 1000.0;
        if let Some(ref tx) = progress_tx {
            let _ = tx.try_send(TransferProgress {
                files_copied: 1,
                files_skipped: 0,
                total_files: 1,
                bytes_copied: bytes,
                total_bytes: bytes,
                current_file: src
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                elapsed_ms,
            });
        }
        Ok(CopyReport {
            files_copied: 1,
            files_skipped: 0,
            dirs_created: 0,
            bytes_copied: bytes,
            elapsed_ms,
            throughput_mb_s: if elapsed_secs > 0.0 {
                (bytes as f64 / 1_000_000.0) / elapsed_secs
            } else {
                0.0
            },
            files_per_sec: if elapsed_secs > 0.0 {
                1.0 / elapsed_secs
            } else {
                0.0
            },
            cancelled: false,
            errors: Vec::new(),
        })
    }
}

/// Permanently deletes all given files, symlinks, and directories.
///
/// Returns the number of top-level items removed.
pub fn delete_permanent(paths: &[PathBuf]) -> Result<usize> {
    let mut removed = 0usize;
    for path in paths {
        let meta =
            fs::symlink_metadata(path).map_err(|_| FsError::NotFound { path: path.clone() })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            fs::remove_file(path)?;
        } else {
            fs::remove_dir_all(path)?;
        }
        removed += 1;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use sha2::{Digest, Sha256};
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use super::*;

    fn sha256_file(path: &Path) -> [u8; 32] {
        let mut file = File::open(path).expect("open file for sha256");
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf).expect("read file for sha256");
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        hasher.finalize().into()
    }

    #[test]
    fn copy_2000_tiny_files_and_2_large_files_matches_sha256() {
        let src_tmp = TempDir::new().expect("create src dir");
        let dst_tmp = TempDir::new().expect("create dst dir");

        let mut expected_rel_paths = Vec::with_capacity(2002);

        // 2,000 tiny files (1 KB each) across 40 packages
        for pkg in 0..40usize {
            let pkg_dir = src_tmp.path().join(format!("pkg_{pkg:02}"));
            fs::create_dir(&pkg_dir).expect("create pkg dir");
            for f in 0..50usize {
                let rel = PathBuf::from(format!("pkg_{pkg:02}/file_{f:02}.dat"));
                let full = src_tmp.path().join(&rel);
                let mut data = vec![0u8; 1024];
                for (idx, b) in data.iter_mut().enumerate() {
                    *b = ((pkg * 31 + f * 17 + idx) & 0xff) as u8;
                }
                fs::write(&full, &data).expect("write tiny file");
                expected_rel_paths.push((rel, 1024u64));
            }
        }

        // 2 larger files (10 MB each)
        let bundles_dir = src_tmp.path().join("bundles");
        fs::create_dir(&bundles_dir).expect("create bundles dir");
        let ten_mb = 10 * 1024 * 1024usize;
        for b_idx in 0..2usize {
            let rel = PathBuf::from(format!("bundles/archive_{b_idx}.bin"));
            let full = src_tmp.path().join(&rel);
            let mut file = File::create(&full).expect("create large file");
            let chunk = vec![(0xA5u8).wrapping_add(b_idx as u8); 1024 * 1024];
            for _ in 0..10 {
                file.write_all(&chunk).expect("write 1MB chunk");
            }
            expected_rel_paths.push((rel, ten_mb as u64));
        }

        let report = copy_directory(
            src_tmp.path(),
            dst_tmp.path(),
            &CopyOptions::default(),
            None,
            None,
        )
        .expect("copy succeeds");

        assert!(!report.cancelled);
        assert!(
            report.errors.is_empty(),
            "unexpected errors: {:?}",
            report.errors
        );
        assert_eq!(report.files_copied, 2002);
        assert_eq!(report.files_skipped, 0);
        assert_eq!(report.dirs_created, 41); // 40 pkg dirs + bundles
        assert_eq!(report.bytes_copied, (2000 * 1024 + 2 * ten_mb) as u64);

        // Verify exact size and SHA-256 hash on every single copied file (in parallel!)
        expected_rel_paths
            .par_iter()
            .for_each(|(rel, expected_size)| {
                let src_file = src_tmp.path().join(rel);
                let dst_file = dst_tmp.path().join(rel);
                let dst_meta = fs::metadata(&dst_file).expect("dst file exists");
                assert_eq!(dst_meta.len(), *expected_size, "size mismatch for {rel:?}");
                assert_eq!(
                    sha256_file(&src_file),
                    sha256_file(&dst_file),
                    "SHA-256 mismatch for {rel:?}"
                );
            });
    }

    #[test]
    fn copy_respects_gitignore_when_enabled() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");

        fs::write(src_tmp.path().join(".gitignore"), "dist/\n*.log\n").expect("write .gitignore");
        fs::create_dir(src_tmp.path().join("src")).expect("create src");
        fs::create_dir(src_tmp.path().join("dist")).expect("create dist");
        fs::write(src_tmp.path().join("src/app.rs"), "fn main() {}").expect("write app.rs");
        fs::write(src_tmp.path().join("src/trace.log"), "ignored").expect("write trace.log");
        fs::write(src_tmp.path().join("dist/out.js"), "ignored").expect("write out.js");

        let opts = CopyOptions {
            respect_gitignore: true,
            ..CopyOptions::default()
        };
        let report = copy_directory(src_tmp.path(), dst_tmp.path(), &opts, None, None)
            .expect("copy with gitignore");

        assert_eq!(report.files_copied, 2); // .gitignore and src/app.rs
        assert!(dst_tmp.path().join("src/app.rs").exists());
        assert!(!dst_tmp.path().join("dist").exists());
        assert!(!dst_tmp.path().join("dist/out.js").exists());
        assert!(!dst_tmp.path().join("src/trace.log").exists());
    }

    #[test]
    fn copy_with_overwrite_false_skips_existing_files() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");

        fs::write(src_tmp.path().join("keep.txt"), "new-version").expect("write src keep");
        fs::write(src_tmp.path().join("fresh.txt"), "brand-new").expect("write src fresh");
        fs::write(dst_tmp.path().join("keep.txt"), "original-content").expect("write dst keep");

        let opts = CopyOptions {
            overwrite: false,
            ..CopyOptions::default()
        };
        let report = copy_directory(src_tmp.path(), dst_tmp.path(), &opts, None, None)
            .expect("copy no-overwrite");

        assert_eq!(report.files_copied, 1);
        assert_eq!(report.files_skipped, 1);
        assert_eq!(
            fs::read_to_string(dst_tmp.path().join("keep.txt")).expect("read keep"),
            "original-content"
        );
        assert_eq!(
            fs::read_to_string(dst_tmp.path().join("fresh.txt")).expect("read fresh"),
            "brand-new"
        );
    }

    #[test]
    fn copy_honors_cancel_flag() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");

        for i in 0..100 {
            fs::write(src_tmp.path().join(format!("f_{i:03}.txt")), "payload").expect("write file");
        }

        let cancel = Arc::new(AtomicBool::new(true));
        let report = copy_directory(
            src_tmp.path(),
            dst_tmp.path(),
            &CopyOptions::default(),
            None,
            Some(Arc::clone(&cancel)),
        )
        .expect("cancelled copy returns Ok report");

        assert!(report.cancelled);
        assert_eq!(report.files_copied, 0);
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn copy_emits_monotonic_progress_updates() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");

        for i in 0..600 {
            fs::write(src_tmp.path().join(format!("item_{i:04}.txt")), "abc123")
                .expect("write item");
        }

        let (tx, mut rx) = mpsc::channel::<TransferProgress>(128);
        let report = copy_directory(
            src_tmp.path(),
            dst_tmp.path(),
            &CopyOptions::default(),
            Some(tx),
            None,
        )
        .expect("copy with progress");

        assert_eq!(report.files_copied, 600);

        let mut updates = Vec::new();
        while let Ok(p) = rx.try_recv() {
            updates.push(p);
        }

        assert!(!updates.is_empty(), "expected at least one progress update");
        let mut prev_copied = 0usize;
        for u in &updates {
            assert!(
                u.files_copied >= prev_copied,
                "files_copied regressed: {} < {}",
                u.files_copied,
                prev_copied
            );
            assert_eq!(u.total_files, 600);
            prev_copied = u.files_copied;
        }
        assert_eq!(updates.last().expect("final update").files_copied, 600);
    }

    #[cfg(unix)]
    #[test]
    fn copy_preserves_executable_mode_bits_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");

        let script = src_tmp.path().join("run.sh");
        fs::write(&script, "#!/bin/sh\necho ok\n").expect("write script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod 0755");

        let report = copy_directory(
            src_tmp.path(),
            dst_tmp.path(),
            &CopyOptions::default(),
            None,
            None,
        )
        .expect("copy succeeds");

        assert_eq!(report.files_copied, 1);
        let dst_mode = fs::metadata(dst_tmp.path().join("run.sh"))
            .expect("stat copied script")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dst_mode, 0o755, "expected 0o755 mode bits to be preserved");
    }

    #[test]
    fn move_path_renames_nested_directory_atomically() {
        let tmp = TempDir::new().expect("create tmp");
        let src_dir = tmp.path().join("source_pkg");
        let nested = src_dir.join("sub/deep");
        fs::create_dir_all(&nested).expect("create nested dirs");
        fs::write(nested.join("data.txt"), "atomic-move-ok").expect("write data");

        let dst_dir = tmp.path().join("moved_pkg");
        let report = move_path(&src_dir, &dst_dir, &CopyOptions::default(), None, None)
            .expect("move_path succeeds");

        assert!(!report.cancelled);
        assert!(report.errors.is_empty());
        assert!(!src_dir.exists(), "source should no longer exist");
        assert_eq!(
            fs::read_to_string(dst_dir.join("sub/deep/data.txt")).expect("read moved file"),
            "atomic-move-ok"
        );
    }

    #[test]
    fn delete_permanent_removes_files_and_nested_directories() {
        let tmp = TempDir::new().expect("create tmp");
        let f1 = tmp.path().join("lone.txt");
        let d1 = tmp.path().join("folder");
        fs::write(&f1, "bye").expect("write f1");
        fs::create_dir_all(d1.join("inner")).expect("create inner");
        fs::write(d1.join("inner/nested.txt"), "bye2").expect("write nested");

        let count = delete_permanent(&[f1.clone(), d1.clone()]).expect("delete succeeds");
        assert_eq!(count, 2);
        assert!(!f1.exists());
        assert!(!d1.exists());
    }

    #[test]
    fn single_threaded_mount_detection_identifies_gvfs_mtp() {
        assert!(is_single_threaded_mount(Path::new(
            "/run/user/1000/gvfs/mtp:host=Google_Pixel_9"
        )));
        assert!(is_single_threaded_mount(Path::new(
            "/run/user/1000/gvfs/gphoto2:host=Pixel"
        )));
        assert!(!is_single_threaded_mount(Path::new(
            "/home/huzaifa/Downloads/FastFS"
        )));
    }

    #[test]
    fn copy_file_streaming_emits_chunks_and_honors_mid_file_cancel() {
        let tmp = TempDir::new().expect("create tmp");
        let src = tmp.path().join("big.bin");
        let dst = tmp.path().join("big_copy.bin");
        let data = vec![0xABu8; 5 * 1024 * 1024]; // 5 MiB (> 1 streaming chunk of 4 MiB)
        fs::write(&src, &data).expect("write 5 MiB");

        let mut chunks = 0usize;
        let mut total_reported = 0u64;
        let written = copy_file_streaming(&src, &dst, true, true, None, |n| {
            chunks += 1;
            total_reported += n;
        })
        .expect("streaming copy succeeds");
        assert_eq!(written, data.len() as u64);
        assert_eq!(total_reported, data.len() as u64);
        assert!(chunks >= 2, "expected at least 2 chunks for 5 MiB file");
        assert_eq!(fs::read(&dst).unwrap().len(), data.len());

        // Mid-file cancellation removes partial destination and returns Interrupted
        let dst_cancel = tmp.path().join("cancelled.bin");
        let flag = AtomicBool::new(false);
        let res = copy_file_streaming(&src, &dst_cancel, true, true, Some(&flag), |_| {
            flag.store(true, Ordering::Relaxed);
        });
        assert!(res.is_err());
        assert_eq!(res.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
        assert!(
            !dst_cancel.exists(),
            "partial cancelled file must be cleaned up"
        );
    }
}
