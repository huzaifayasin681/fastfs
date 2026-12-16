//! High-speed in-memory search index for sub-5ms global file lookup (`core-fs`).

use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::scanner::{FileEntry, ScanOptions, scan_directory};

/// Summary returned after building or refreshing a [`SearchIndex`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexStats {
    pub root: String,
    pub total_entries: usize,
    pub build_ms: f64,
}

/// Query result returned by [`SearchIndex::search`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub query: String,
    pub matches: Vec<FileEntry>,
    pub total_indexed: usize,
    pub elapsed_ms: f64,
}

struct IndexedRow {
    name_lower: String,
    path_lower: String,
    entry: FileEntry,
}

/// In-memory case-insensitive search index populated via parallel `scan_directory`.
#[derive(Default)]
pub struct SearchIndex {
    root: String,
    rows: Vec<IndexedRow>,
}

impl SearchIndex {
    /// Builds a new search index rooted at `root` using parallel scanning.
    pub fn build(root: &Path, respect_gitignore: bool) -> Result<(Self, IndexStats)> {
        let start = Instant::now();
        let scan = scan_directory(
            root,
            &ScanOptions {
                respect_gitignore,
                include_hidden: false,
                follow_symlinks: false,
                threads: 0,
            },
        )?;

        let mut rows = Vec::with_capacity(scan.entries.len());
        for entry in scan.entries {
            let name_lower = entry.name.to_lowercase();
            let path_lower = entry.path.to_string_lossy().to_lowercase();
            rows.push(IndexedRow {
                name_lower,
                path_lower,
                entry,
            });
        }

        let build_ms = start.elapsed().as_secs_f64() * 1000.0;
        let root_str = root.to_string_lossy().into_owned();
        let stats = IndexStats {
            root: root_str.clone(),
            total_entries: rows.len(),
            build_ms,
        };
        Ok((
            Self {
                root: root_str,
                rows,
            },
            stats,
        ))
    }

    /// Returns the indexed root path.
    #[must_use]
    pub fn root(&self) -> &str {
        &self.root
    }

    /// Returns the number of indexed entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Returns true if no entries are indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Searches indexed entries using multi-token case-insensitive matching.
    ///
    /// Prioritizes filename prefix matches, then filename substring matches, then full-path matches.
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> SearchResponse {
        let start = Instant::now();
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(str::to_lowercase)
            .filter(|t| !t.is_empty())
            .collect();

        if tokens.is_empty() || limit == 0 {
            return SearchResponse {
                query: query.to_string(),
                matches: Vec::new(),
                total_indexed: self.rows.len(),
                elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            };
        }

        let mut scored: Vec<(u8, &FileEntry)> = Vec::new();
        for row in &self.rows {
            if tokens.iter().all(|t| row.name_lower.contains(t.as_str())) {
                let rank = if row.name_lower.starts_with(tokens[0].as_str()) {
                    0
                } else {
                    1
                };
                scored.push((rank, &row.entry));
            } else if tokens.iter().all(|t| row.path_lower.contains(t.as_str())) {
                scored.push((2, &row.entry));
            }
        }

        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
        });
        scored.truncate(limit);

        SearchResponse {
            query: query.to_string(),
            matches: scored.into_iter().map(|(_, e)| e.clone()).collect(),
            total_indexed: self.rows.len(),
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn search_index_finds_matches_in_milliseconds() {
        let tmp = TempDir::new().expect("create tmp");
        fs::create_dir_all(tmp.path().join("src/components")).expect("create dirs");
        fs::write(tmp.path().join("src/components/FileTable.tsx"), "export {}").expect("write");
        fs::write(tmp.path().join("src/main.rs"), "fn main() {}").expect("write");
        fs::write(tmp.path().join("README.md"), "# FastFS").expect("write");

        let (index, stats) = SearchIndex::build(tmp.path(), false).expect("build index");
        assert!(stats.total_entries >= 4);

        let res = index.search("filetable", 20);
        assert_eq!(res.matches.len(), 1);
        assert_eq!(res.matches[0].name, "FileTable.tsx");

        let multi = index.search("components tsx", 20);
        assert_eq!(multi.matches.len(), 1);
        assert_eq!(multi.matches[0].name, "FileTable.tsx");
    }
}
