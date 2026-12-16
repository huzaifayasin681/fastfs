//! Parallel Disk Usage Analyzer powered by `scan_directory`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::{FsError, Result, ScanOptions, scan_directory};

/// Aggregated recursive size for an immediate child of the analyzed directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageItem {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub file_count: usize,
    pub percent: f64,
}

/// A single large file discovered anywhere beneath the analyzed root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeFileItem {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
}

/// Complete disk usage breakdown for a directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskUsageReport {
    pub root: PathBuf,
    pub total_bytes: u64,
    pub total_files: usize,
    pub total_dirs: usize,
    pub elapsed_ms: f64,
    pub children: Vec<UsageItem>,
    pub largest_files: Vec<LargeFileItem>,
}

/// Computes recursive disk usage per immediate child + top N largest files in parallel.
pub fn analyze_disk_usage(root: &Path, top_files: usize) -> Result<DiskUsageReport> {
    if !root.is_dir() {
        return Err(FsError::InvalidPath {
            path: root.to_path_buf(),
        });
    }

    let start = Instant::now();
    let scan = scan_directory(
        root,
        &ScanOptions {
            respect_gitignore: false,
            include_hidden: true,
            follow_symlinks: false,
            threads: 0,
        },
    )?;

    // Map immediate child path -> (is_dir, bytes, file_count)
    let mut buckets: HashMap<PathBuf, (bool, u64, usize)> = HashMap::new();
    let mut largest: Vec<LargeFileItem> = Vec::new();

    for entry in &scan.entries {
        let Ok(rel) = entry.path.strip_prefix(root) else {
            continue;
        };
        let Some(first_comp) = rel.components().next() else {
            continue;
        };
        let top_path = root.join(first_comp.as_os_str());
        let is_top_dir = rel.components().count() > 1 || entry.is_dir;

        let slot = buckets.entry(top_path).or_insert((is_top_dir, 0, 0));
        if is_top_dir {
            slot.0 = true;
        }
        if !entry.is_dir {
            slot.1 = slot.1.saturating_add(entry.size_bytes);
            slot.2 += 1;
            largest.push(LargeFileItem {
                name: entry.name.clone(),
                path: entry.path.clone(),
                size_bytes: entry.size_bytes,
            });
        }
    }

    let total_bytes = scan.total_bytes;
    let mut children: Vec<UsageItem> = buckets
        .into_iter()
        .map(|(path, (is_dir, size_bytes, file_count))| {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let percent = if total_bytes > 0 {
                (size_bytes as f64 / total_bytes as f64) * 100.0
            } else {
                0.0
            };
            UsageItem {
                name,
                path,
                is_dir,
                size_bytes,
                file_count,
                percent,
            }
        })
        .collect();

    children.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    largest.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    largest.truncate(top_files);

    Ok(DiskUsageReport {
        root: root.to_path_buf(),
        total_bytes,
        total_files: scan.total_files,
        total_dirs: scan.total_dirs,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        children,
        largest_files: largest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn analyzes_subfolder_sizes_and_ranks_largest_first() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("big/nested")).expect("mkdir");
        fs::create_dir_all(dir.path().join("small")).expect("mkdir");
        fs::write(dir.path().join("big/nested/a.bin"), vec![1u8; 20_000]).expect("write");
        fs::write(dir.path().join("big/b.bin"), vec![2u8; 5_000]).expect("write");
        fs::write(dir.path().join("small/c.txt"), vec![3u8; 1_000]).expect("write");
        fs::write(dir.path().join("root.txt"), vec![4u8; 500]).expect("write");

        let report = analyze_disk_usage(dir.path(), 5).expect("analyze");
        assert_eq!(report.total_bytes, 26_500);
        assert_eq!(report.total_files, 4);
        assert_eq!(report.children[0].name, "big");
        assert_eq!(report.children[0].size_bytes, 25_000);
        assert_eq!(report.largest_files[0].name, "a.bin");
        assert_eq!(report.largest_files[0].size_bytes, 20_000);
    }
}
