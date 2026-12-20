//! Parallel directory scanner and immediate directory listing (`core-fs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, UNIX_EPOCH};

use ignore::{WalkBuilder, WalkState};
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::{FsError, Result};

/// Metadata for a single filesystem entry discovered during a scan or listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Full path to the entry.
    pub path: PathBuf,
    /// File or directory name (final path component).
    pub name: String,
    /// True if the entry is a directory.
    pub is_dir: bool,
    /// True if the entry is a symbolic link.
    pub is_symlink: bool,
    /// File size in bytes (`0` for directories).
    pub size_bytes: u64,
    /// Last modification timestamp as seconds since the Unix epoch, if available.
    pub modified_unix_secs: Option<u64>,
    /// True if the entry is considered hidden (dot-prefixed on Unix).
    pub is_hidden: bool,
}

/// Configuration options for [`scan_directory`].
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Respect `.gitignore`, `.ignore`, and global git exclude rules.
    pub respect_gitignore: bool,
    /// Include hidden files and directories (dot-prefixed).
    pub include_hidden: bool,
    /// Follow symbolic links during traversal.
    pub follow_symlinks: bool,
    /// Number of worker threads (`0` = auto-detect available CPU cores).
    pub threads: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            respect_gitignore: false,
            include_hidden: true,
            follow_symlinks: false,
            threads: 0,
        }
    }
}

/// Aggregate result returned by [`scan_directory`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanResult {
    /// All discovered file and directory entries (excluding the root directory itself).
    pub entries: Vec<FileEntry>,
    /// Count of non-directory entries discovered.
    pub total_files: usize,
    /// Count of directory entries discovered.
    pub total_dirs: usize,
    /// Sum of file sizes in bytes across all discovered files.
    pub total_bytes: u64,
    /// Wall-clock duration of the scan in milliseconds.
    pub elapsed_ms: f64,
    /// Count of unreadable or permission-denied entries skipped gracefully.
    pub errors_skipped: usize,
}

#[derive(Default)]
struct SharedAccumulator {
    entries: Vec<FileEntry>,
    total_files: usize,
    total_dirs: usize,
    total_bytes: u64,
    errors_skipped: usize,
}

struct ThreadLocalCollector {
    entries: Vec<FileEntry>,
    total_files: usize,
    total_dirs: usize,
    total_bytes: u64,
    errors_skipped: usize,
    shared: Arc<Mutex<SharedAccumulator>>,
}

impl ThreadLocalCollector {
    fn new(shared: Arc<Mutex<SharedAccumulator>>) -> Self {
        Self {
            entries: Vec::with_capacity(256),
            total_files: 0,
            total_dirs: 0,
            total_bytes: 0,
            errors_skipped: 0,
            shared,
        }
    }
}

impl Drop for ThreadLocalCollector {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shared.lock() {
            guard.entries.append(&mut self.entries);
            guard.total_files += self.total_files;
            guard.total_dirs += self.total_dirs;
            guard.total_bytes += self.total_bytes;
            guard.errors_skipped += self.errors_skipped;
        }
    }
}

#[inline]
fn is_hidden_name(name: &str) -> bool {
    name.starts_with('.') && name != "." && name != ".."
}

#[inline]
fn modified_secs(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn validate_directory(path: &Path) -> Result<()> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        _ => Err(FsError::InvalidPath {
            path: path.to_path_buf(),
        }),
    }
}

/// Recursively scans `root` in parallel using `ignore::WalkBuilder::build_parallel()`.
///
/// Entries are accumulated in per-thread buffers and merged once per worker thread
/// on drop, avoiding per-file lock contention.
pub fn scan_directory(root: &Path, opts: &ScanOptions) -> Result<ScanResult> {
    validate_directory(root)?;

    let start = Instant::now();
    let threads = if crate::copier::is_single_threaded_mount(root) {
        1
    } else if opts.threads == 0 {
        std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(1)
    } else {
        opts.threads
    };

    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(!opts.include_hidden)
        .git_ignore(opts.respect_gitignore)
        .git_global(opts.respect_gitignore)
        .git_exclude(opts.respect_gitignore)
        .ignore(opts.respect_gitignore)
        .parents(opts.respect_gitignore)
        .require_git(false)
        .follow_links(opts.follow_symlinks)
        .threads(threads);

    let shared = Arc::new(Mutex::new(SharedAccumulator::default()));
    let walker = builder.build_parallel();

    walker.run(|| {
        let mut local = ThreadLocalCollector::new(Arc::clone(&shared));

        Box::new(move |entry_res| {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => {
                    local.errors_skipped += 1;
                    return WalkState::Continue;
                }
            };

            // Skip the root directory itself so counts reflect descendants only.
            if entry.depth() == 0 {
                return WalkState::Continue;
            }

            let path = entry.path().to_path_buf();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_hidden = is_hidden_name(&name);

            let file_type = entry.file_type();
            let is_symlink = file_type.is_some_and(|ft| ft.is_symlink());
            let is_dir = file_type.is_some_and(|ft| ft.is_dir());

            let (size_bytes, modified_unix_secs) = match entry.metadata() {
                Ok(meta) => {
                    let size = if is_dir { 0 } else { meta.len() };
                    (size, modified_secs(&meta))
                }
                Err(_) => {
                    local.errors_skipped += 1;
                    (0, None)
                }
            };

            if is_dir {
                local.total_dirs += 1;
            } else {
                local.total_files += 1;
                local.total_bytes += size_bytes;
            }

            local.entries.push(FileEntry {
                path,
                name,
                is_dir,
                is_symlink,
                size_bytes,
                modified_unix_secs,
                is_hidden,
            });

            WalkState::Continue
        })
    });

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let accum = match Arc::try_unwrap(shared) {
        Ok(mutex) => mutex.into_inner().unwrap_or_default(),
        Err(arc) => {
            let mut guard = arc.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        }
    };

    debug!(
        root = %root.display(),
        threads,
        total_files = accum.total_files,
        total_dirs = accum.total_dirs,
        errors_skipped = accum.errors_skipped,
        elapsed_ms,
        "parallel directory scan completed"
    );

    Ok(ScanResult {
        entries: accum.entries,
        total_files: accum.total_files,
        total_dirs: accum.total_dirs,
        total_bytes: accum.total_bytes,
        elapsed_ms,
        errors_skipped: accum.errors_skipped,
    })
}

/// Fast, non-recursive single-level directory listing for UI views.
///
/// Results are sorted with **directories first**, then **case-insensitive alphabetical**
/// by `name` (with exact byte-order tie-breaking for determinism).
pub fn list_dir_immediate(dir: &Path, include_hidden: bool) -> Result<Vec<FileEntry>> {
    validate_directory(dir)?;

    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        let dir_entry = match item {
            Ok(e) => e,
            Err(_) => continue,
        };

        let name = dir_entry.file_name().to_string_lossy().into_owned();
        let is_hidden = is_hidden_name(&name);
        if !include_hidden && is_hidden {
            continue;
        }

        let path = dir_entry.path();
        let file_type = dir_entry.file_type().ok();
        let is_symlink = file_type.as_ref().is_some_and(fs::FileType::is_symlink);
        let is_dir = file_type.as_ref().is_some_and(fs::FileType::is_dir);

        let (size_bytes, modified_unix_secs) = match dir_entry.metadata() {
            Ok(meta) => {
                let size = if is_dir { 0 } else { meta.len() };
                (size, modified_secs(&meta))
            }
            Err(_) => (0, None),
        };

        entries.push(FileEntry {
            path,
            name,
            is_dir,
            is_symlink,
            size_bytes,
            modified_unix_secs,
            is_hidden,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::Write;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn parallel_scan_counts_5000_nested_files_accurately() {
        let tmp = TempDir::new().expect("create temp dir");
        let packages = 100usize;
        let files_per_pkg = 50usize;
        let payload = b"hello world\n";

        for p in 0..packages {
            let pkg_dir = tmp.path().join(format!("pkg_{p:03}"));
            fs::create_dir(&pkg_dir).expect("create pkg dir");
            for f in 0..files_per_pkg {
                let file_path = pkg_dir.join(format!("file_{f:02}.js"));
                let mut file = File::create(&file_path).expect("create file");
                file.write_all(payload).expect("write payload");
            }
        }

        let result = scan_directory(tmp.path(), &ScanOptions::default()).expect("scan succeeds");
        assert_eq!(result.total_dirs, packages);
        assert_eq!(result.total_files, packages * files_per_pkg);
        assert_eq!(result.entries.len(), packages + packages * files_per_pkg);
        assert_eq!(
            result.total_bytes,
            (packages * files_per_pkg * payload.len()) as u64
        );
        assert_eq!(result.errors_skipped, 0);
    }

    #[test]
    fn respect_gitignore_skips_ignored_dirs_and_files() {
        let tmp = TempDir::new().expect("create temp dir");

        fs::write(tmp.path().join(".gitignore"), "dist/\n*.log\n").expect("write .gitignore");
        fs::create_dir(tmp.path().join("src")).expect("create src");
        fs::create_dir(tmp.path().join("dist")).expect("create dist");

        fs::write(tmp.path().join("src/main.rs"), "fn main() {}").expect("write main.rs");
        fs::write(tmp.path().join("src/debug.log"), "trace").expect("write debug.log");
        fs::write(tmp.path().join("dist/bundle.js"), "console.log(1)").expect("write bundle.js");
        fs::write(tmp.path().join("root.log"), "err").expect("write root.log");

        // Without respecting .gitignore, all files & dirs are visible.
        let full = scan_directory(
            tmp.path(),
            &ScanOptions {
                respect_gitignore: false,
                include_hidden: true,
                ..ScanOptions::default()
            },
        )
        .expect("full scan");
        assert_eq!(full.total_dirs, 2); // src, dist
        assert_eq!(full.total_files, 5); // .gitignore, main.rs, debug.log, bundle.js, root.log

        // With respecting .gitignore, dist/, bundle.js, debug.log, and root.log are skipped.
        let filtered = scan_directory(
            tmp.path(),
            &ScanOptions {
                respect_gitignore: true,
                include_hidden: true,
                ..ScanOptions::default()
            },
        )
        .expect("filtered scan");
        assert_eq!(filtered.total_dirs, 1); // src only
        assert_eq!(filtered.total_files, 2); // .gitignore, src/main.rs

        let names: Vec<&str> = filtered.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"main.rs"));
        assert!(!names.contains(&"dist"));
        assert!(!names.contains(&"bundle.js"));
        assert!(!names.contains(&"debug.log"));
        assert!(!names.contains(&"root.log"));
    }

    #[test]
    fn list_dir_immediate_sorts_dirs_first_case_insensitive_and_filters_hidden() {
        let tmp = TempDir::new().expect("create temp dir");

        fs::create_dir(tmp.path().join("zeta_dir")).expect("create dir");
        fs::create_dir(tmp.path().join("Alpha_dir")).expect("create dir");
        fs::create_dir(tmp.path().join(".hidden_dir")).expect("create hidden dir");
        fs::write(tmp.path().join("beta.txt"), "b").expect("create file");
        fs::write(tmp.path().join("Apple.txt"), "a").expect("create file");
        fs::write(tmp.path().join(".env"), "SECRET=1").expect("create hidden file");

        // Include hidden entries
        let all = list_dir_immediate(tmp.path(), true).expect("list with hidden");
        let all_names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            all_names,
            vec![
                ".hidden_dir",
                "Alpha_dir",
                "zeta_dir",
                ".env",
                "Apple.txt",
                "beta.txt"
            ]
        );
        assert!(all[0].is_dir && all[0].is_hidden);
        assert!(all[3].is_hidden && !all[3].is_dir);

        // Exclude hidden entries
        let visible = list_dir_immediate(tmp.path(), false).expect("list without hidden");
        let visible_names: Vec<&str> = visible.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            visible_names,
            vec!["Alpha_dir", "zeta_dir", "Apple.txt", "beta.txt"]
        );
    }

    #[test]
    fn non_existent_and_file_paths_return_invalid_path_error() {
        let tmp = TempDir::new().expect("create temp dir");
        let missing = tmp.path().join("does_not_exist");

        let err_scan = scan_directory(&missing, &ScanOptions::default()).unwrap_err();
        assert!(matches!(err_scan, FsError::InvalidPath { .. }));

        let err_list = list_dir_immediate(&missing, true).unwrap_err();
        assert!(matches!(err_list, FsError::InvalidPath { .. }));

        // A regular file is also not a directory
        let file_path = tmp.path().join("regular.txt");
        fs::write(&file_path, "data").expect("write file");
        let err_file = scan_directory(&file_path, &ScanOptions::default()).unwrap_err();
        assert!(matches!(err_file, FsError::InvalidPath { .. }));
    }
}
