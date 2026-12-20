//! High-speed cross-platform filesystem engine (`core-fs`).

pub mod analyzer;
pub mod archive;
pub mod content_search;
pub mod copier;
pub mod crypto;
pub mod duplicates;
pub mod scanner;
pub mod search;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use analyzer::{DiskUsageReport, LargeFileItem, UsageItem, analyze_disk_usage};
pub use archive::{ArchiveReport, compress_to_zip, extract_archive};
pub use content_search::{ContentMatch, ContentSearchResponse, search_file_contents};
pub use copier::{
    ConflictPolicy, CopyOptions, CopyReport, TransferProgress, copy_directory, copy_file_streaming,
    deduplicate_path, delete_permanent, is_single_threaded_mount, move_path,
};
pub use crypto::{decrypt_file, encrypt_file};
pub use duplicates::{DuplicateGroup, DuplicateReport, find_duplicates};
pub use scanner::{FileEntry, ScanOptions, ScanResult, list_dir_immediate, scan_directory};
pub use search::{IndexStats, SearchIndex, SearchResponse};

/// Unified result type for filesystem operations.
pub type Result<T> = std::result::Result<T, FsError>;

/// Errors produced by `core-fs` operations.
#[derive(Debug, Error)]
pub enum FsError {
    /// Underlying operating system I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Provided path is malformed, empty, or unsupported.
    #[error("invalid path: {path}")]
    InvalidPath { path: PathBuf },

    /// Caller lacks required permissions to access the target path.
    #[error("permission denied for path: {path}")]
    PermissionDenied { path: PathBuf },

    /// Target file or directory was not found.
    #[error("path not found: {path}")]
    NotFound { path: PathBuf },

    /// Operation is not supported on the current platform or filesystem.
    #[error("unsupported operation: {0}")]
    Unsupported(String),

    /// Destination filesystem does not have enough free space.
    #[error("insufficient disk space: need {required} bytes, only {available} bytes available")]
    InsufficientSpace { required: u64, available: u64 },
}

/// Free and total disk space for a filesystem mount point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpaceInfo {
    pub available_bytes: u64,
    pub total_bytes: u64,
}

/// Queries available and total disk space for the filesystem containing `path`.
pub fn disk_space(path: &Path) -> Result<DiskSpaceInfo> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let target = if path.exists() {
            path
        } else {
            path.parent().unwrap_or(Path::new("/"))
        };
        let c_path =
            CString::new(target.as_os_str().as_bytes()).map_err(|_| FsError::InvalidPath {
                path: path.to_path_buf(),
            })?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if rc != 0 {
            return Err(FsError::Io(std::io::Error::last_os_error()));
        }
        let block_size = u64::from(stat.f_frsize as u32);
        let available_bytes = (stat.f_bavail as u64).saturating_mul(block_size);
        let total_bytes = (stat.f_blocks as u64).saturating_mul(block_size);
        Ok(DiskSpaceInfo {
            available_bytes,
            total_bytes,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(FsError::Unsupported(
            "disk_space not implemented on this target".to_string(),
        ))
    }
}

/// Computes the lowercase hexadecimal SHA-256 checksum of a file using streaming 128 KB reads.
pub fn compute_sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Validates and atomically renames a batch of `(source_path, new_filename)` pairs.
/// Rejects path traversal and duplicate destination collisions before mutating any file.
pub fn batch_rename(renames: &[(PathBuf, String)]) -> Result<usize> {
    let mut planned: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(renames.len());
    let mut seen_targets: HashSet<PathBuf> = HashSet::with_capacity(renames.len());

    for (src, new_name) in renames {
        let trimmed = new_name.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains('\0')
        {
            return Err(FsError::InvalidPath {
                path: PathBuf::from(new_name),
            });
        }
        let parent = src
            .parent()
            .ok_or_else(|| FsError::InvalidPath { path: src.clone() })?;
        let dst = parent.join(trimmed);
        if &dst == src {
            continue;
        }
        if !seen_targets.insert(dst.clone()) {
            return Err(FsError::InvalidPath { path: dst });
        }
        if dst.symlink_metadata().is_ok() {
            return Err(FsError::InvalidPath { path: dst });
        }
        planned.push((src.clone(), dst));
    }

    let mut renamed = 0usize;
    for (src, dst) in planned {
        fs::rename(&src, &dst)?;
        renamed += 1;
    }
    Ok(renamed)
}

/// Runtime and compile-time metadata describing the `core-fs` engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    /// Crate semantic version.
    pub version: String,
    /// Target operating system (e.g. `"linux"`, `"windows"`, `"macos"`).
    pub target_os: String,
    /// Available logical CPU cores detected at runtime.
    pub cpu_cores: usize,
    /// Whether Linux zero-copy `copy_file_range` is available at compile time.
    pub copy_file_range_available: bool,
}

/// Returns runtime and compile-time capabilities of the `core-fs` engine.
#[must_use]
pub fn engine_info() -> EngineInfo {
    let cpu_cores = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1);

    EngineInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        target_os: std::env::consts::OS.to_string(),
        cpu_cores,
        copy_file_range_available: cfg!(target_os = "linux"),
    }
}

/// Health-check probe for the `core-fs` crate.
#[must_use]
pub fn ping() -> &'static str {
    "core-fs:ok"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_returns_ok() {
        assert_eq!(ping(), "core-fs:ok");
    }

    #[test]
    fn engine_info_populates_fields() {
        let info = engine_info();
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.target_os, std::env::consts::OS);
        assert!(info.cpu_cores >= 1);
        assert_eq!(info.copy_file_range_available, cfg!(target_os = "linux"));
    }

    #[test]
    fn error_formatting_is_clear() {
        let invalid = FsError::InvalidPath {
            path: PathBuf::from("/bad/\0/path"),
        };
        assert_eq!(invalid.to_string(), "invalid path: /bad/\0/path");

        let denied = FsError::PermissionDenied {
            path: PathBuf::from("/root/secret"),
        };
        assert_eq!(
            denied.to_string(),
            "permission denied for path: /root/secret"
        );

        let not_found = FsError::NotFound {
            path: PathBuf::from("/tmp/missing.txt"),
        };
        assert_eq!(not_found.to_string(), "path not found: /tmp/missing.txt");

        let io_err: FsError =
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe closed").into();
        assert!(io_err.to_string().contains("I/O error:"));
        assert!(io_err.to_string().contains("pipe closed"));

        let unsupported = FsError::Unsupported("reflink".to_string());
        assert_eq!(unsupported.to_string(), "unsupported operation: reflink");
    }
}
