//! Fast 3-stage parallel duplicate file finder:
//! 1) Group by exact byte size (0 disk reads)
//! 2) Parallel partial SHA-256 (first 4 KB + last 4 KB)
//! 3) Parallel full SHA-256 verification for 100% bit-exact matches

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{FsError, Result, ScanOptions, compute_sha256, scan_directory};

/// A group of bit-identical files sharing the same SHA-256 hash.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub size_bytes: u64,
    pub wasted_bytes: u64,
    pub paths: Vec<PathBuf>,
}

/// Summary report of duplicate files discovered under `root`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub root: PathBuf,
    pub scanned_files: usize,
    pub duplicate_groups: Vec<DuplicateGroup>,
    pub total_duplicate_files: usize,
    pub total_wasted_bytes: u64,
    pub elapsed_ms: f64,
}

fn partial_hash(path: &Path, size_bytes: u64) -> Option<[u8; 32]> {
    const SAMPLE: usize = 4096;
    let mut f = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; SAMPLE];

    let n1 = f.read(&mut buf).ok()?;
    hasher.update(&buf[..n1]);

    if size_bytes > SAMPLE as u64 {
        let tail_offset = size_bytes.saturating_sub(SAMPLE as u64);
        if f.seek(SeekFrom::Start(tail_offset)).is_ok()
            && let Ok(n2) = f.read(&mut buf)
        {
            hasher.update(&buf[..n2]);
        }
    }
    Some(hasher.finalize().into())
}

/// Finds exact duplicate files inside `root` (skipping files smaller than `min_size_bytes`).
pub fn find_duplicates(root: &Path, min_size_bytes: u64) -> Result<DuplicateReport> {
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
            include_hidden: false,
            follow_symlinks: false,
            threads: 0,
        },
    )?;

    // Stage 1: Group by exact file size
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut scanned_files = 0usize;
    for entry in &scan.entries {
        if entry.is_dir || entry.is_symlink || entry.size_bytes < min_size_bytes.max(1) {
            continue;
        }
        scanned_files += 1;
        by_size
            .entry(entry.size_bytes)
            .or_default()
            .push(entry.path.clone());
    }

    let size_candidates: Vec<(u64, PathBuf)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .flat_map(|(sz, paths)| paths.into_iter().map(move |p| (sz, p)))
        .collect();

    // Stage 2: Parallel 8 KB head+tail partial hash
    let partial_results: Vec<(u64, [u8; 32], PathBuf)> = size_candidates
        .into_par_iter()
        .filter_map(|(sz, path)| partial_hash(&path, sz).map(|h| (sz, h, path)))
        .collect();

    let mut by_partial: HashMap<(u64, [u8; 32]), Vec<PathBuf>> = HashMap::new();
    for (sz, h, path) in partial_results {
        by_partial.entry((sz, h)).or_default().push(path);
    }

    let full_candidates: Vec<(u64, PathBuf)> = by_partial
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .flat_map(|((sz, _), paths)| paths.into_iter().map(move |p| (sz, p)))
        .collect();

    // Stage 3: Parallel full SHA-256 verification
    let full_results: Vec<(u64, String, PathBuf)> = full_candidates
        .into_par_iter()
        .filter_map(|(sz, path)| compute_sha256(&path).ok().map(|h| (sz, h, path)))
        .collect();

    let mut by_full: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
    for (sz, h, path) in full_results {
        by_full.entry((sz, h)).or_default().push(path);
    }

    let mut duplicate_groups: Vec<DuplicateGroup> = by_full
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|((size_bytes, sha256), mut paths)| {
            paths.sort();
            let extra = (paths.len().saturating_sub(1)) as u64;
            let wasted_bytes = size_bytes.saturating_mul(extra);
            DuplicateGroup {
                sha256,
                size_bytes,
                wasted_bytes,
                paths,
            }
        })
        .collect();

    duplicate_groups.sort_by_key(|a| std::cmp::Reverse(a.wasted_bytes));

    let total_duplicate_files: usize = duplicate_groups
        .iter()
        .map(|g| g.paths.len().saturating_sub(1))
        .sum();
    let total_wasted_bytes: u64 = duplicate_groups.iter().map(|g| g.wasted_bytes).sum();

    Ok(DuplicateReport {
        root: root.to_path_buf(),
        scanned_files,
        duplicate_groups,
        total_duplicate_files,
        total_wasted_bytes,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn finds_exact_duplicates_and_ignores_same_size_different_content() {
        let dir = tempdir().expect("tempdir");
        let payload = vec![42u8; 16_384];
        let mut diff_middle = payload.clone();
        diff_middle[8192] = 99; // Same size AND same first/last 4KB, different middle!

        fs::write(dir.path().join("orig.bin"), &payload).expect("write");
        fs::write(dir.path().join("copy1.bin"), &payload).expect("write");
        fs::write(dir.path().join("not_dup.bin"), &diff_middle).expect("write");
        fs::write(dir.path().join("unique.txt"), b"hello world").expect("write");

        let report = find_duplicates(dir.path(), 1).expect("find_duplicates");
        assert_eq!(report.duplicate_groups.len(), 1);
        assert_eq!(report.duplicate_groups[0].paths.len(), 2);
        assert_eq!(report.total_duplicate_files, 1);
        assert_eq!(report.total_wasted_bytes, 16_384);
    }
}
