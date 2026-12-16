//! Parallel `ripgrep`-style text search inside files (respects `.gitignore`, skips binaries).

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{FsError, Result, ScanOptions, scan_directory};

/// A single matching line found inside a file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentMatch {
    pub path: PathBuf,
    pub file_name: String,
    pub line_number: usize,
    pub line_text: String,
}

/// Summary response for parallel content search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentSearchResponse {
    pub query: String,
    pub matches: Vec<ContentMatch>,
    pub files_searched: usize,
    pub elapsed_ms: f64,
}

/// Searches text inside all non-binary files under `root` in parallel (respecting `.gitignore`).
pub fn search_file_contents(
    root: &Path,
    query: &str,
    max_matches: usize,
) -> Result<ContentSearchResponse> {
    if !root.is_dir() {
        return Err(FsError::InvalidPath {
            path: root.to_path_buf(),
        });
    }

    let start = Instant::now();
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(ContentSearchResponse {
            query: query.to_string(),
            matches: Vec::new(),
            files_searched: 0,
            elapsed_ms: 0.0,
        });
    }

    const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
    let scan = scan_directory(
        root,
        &ScanOptions {
            respect_gitignore: true,
            include_hidden: false,
            follow_symlinks: false,
            threads: 0,
        },
    )?;

    let files: Vec<&crate::FileEntry> = scan
        .entries
        .iter()
        .filter(|e| {
            !e.is_dir && !e.is_symlink && e.size_bytes > 0 && e.size_bytes <= MAX_FILE_BYTES
        })
        .collect();

    let files_searched = AtomicUsize::new(0);
    let total_found = AtomicUsize::new(0);
    let results: Mutex<Vec<ContentMatch>> = Mutex::new(Vec::with_capacity(max_matches.min(256)));
    let limit = max_matches.max(1);

    files.par_iter().for_each(|entry| {
        if total_found.load(Ordering::Relaxed) >= limit {
            return;
        }
        let Ok(mut f) = File::open(&entry.path) else {
            return;
        };
        let mut buf = Vec::with_capacity((entry.size_bytes as usize).min(64 * 1024));
        if f.read_to_end(&mut buf).is_err() {
            return;
        }
        // Skip binary files quickly by checking first 4 KB for NUL bytes.
        let sample = &buf[..buf.len().min(4096)];
        if sample.contains(&0) {
            return;
        }
        files_searched.fetch_add(1, Ordering::Relaxed);

        let text = String::from_utf8_lossy(&buf);
        let mut local_hits = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            if line.to_lowercase().contains(&needle) {
                let preview: String = line.trim().chars().take(180).collect();
                local_hits.push(ContentMatch {
                    path: entry.path.clone(),
                    file_name: entry.name.clone(),
                    line_number: idx + 1,
                    line_text: preview,
                });
                if local_hits.len() >= 5 {
                    break;
                }
            }
        }

        if !local_hits.is_empty()
            && let Ok(mut guard) = results.lock()
        {
            for hit in local_hits {
                if guard.len() >= limit {
                    total_found.store(limit, Ordering::Relaxed);
                    break;
                }
                guard.push(hit);
                total_found.fetch_add(1, Ordering::Relaxed);
            }
        }
    });

    let mut matches = results.into_inner().unwrap_or_default();
    matches.sort_by(|a, b| a.path.cmp(&b.path).then(a.line_number.cmp(&b.line_number)));

    Ok(ContentSearchResponse {
        query: query.to_string(),
        matches,
        files_searched: files_searched.load(Ordering::Relaxed),
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn finds_text_across_files_and_skips_binaries() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("alpha.rs"),
            "fn main() {\n    println!(\"FastFS rocks\");\n}\n",
        )
        .expect("write");
        fs::write(
            dir.path().join("notes.md"),
            "No match here\nfastfs content search\n",
        )
        .expect("write");
        fs::write(dir.path().join("binary.bin"), b"\0\x01\x02fastfs\0\x03").expect("write");

        let res = search_file_contents(dir.path(), "fastfs", 50).expect("search");
        assert_eq!(res.files_searched, 2);
        assert_eq!(res.matches.len(), 2);
        assert_eq!(res.matches[0].line_number, 2);
    }
}
