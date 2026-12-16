//! Built-in `.zip` compressor and `.zip`/`.tar` extractor with strict Zip-Slip protection.

use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::{FsError, Result, ScanOptions, deduplicate_path, scan_directory};

/// Result summary for compression or extraction operations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveReport {
    pub output_path: PathBuf,
    pub files_processed: usize,
    pub total_bytes: u64,
    pub elapsed_ms: f64,
}

fn sanitize_archive_rel_path(rel: &Path) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Compresses one or more files/folders into a `.zip` archive (auto-deduplicating output path).
pub fn compress_to_zip(sources: &[PathBuf], output_zip: &Path) -> Result<ArchiveReport> {
    if sources.is_empty() {
        return Err(FsError::InvalidPath {
            path: output_zip.to_path_buf(),
        });
    }
    let start = Instant::now();
    let final_zip = if output_zip.exists() {
        deduplicate_path(output_zip)
    } else {
        output_zip.to_path_buf()
    };

    if let Some(parent) = final_zip.parent() {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(&final_zip)?;
    let writer = BufWriter::with_capacity(512 * 1024, file);
    let mut zip = zip::ZipWriter::new(writer);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut files_processed = 0usize;
    let mut total_bytes = 0u64;

    for src in sources {
        if src.is_file() {
            let name = src
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| FsError::InvalidPath { path: src.clone() })?;
            zip.start_file(name, options)
                .map_err(|e| FsError::Unsupported(format!("zip write error: {e}")))?;
            let mut f = File::open(src)?;
            total_bytes += io::copy(&mut f, &mut zip)?;
            files_processed += 1;
        } else if src.is_dir() {
            let root_name = src
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| FsError::InvalidPath { path: src.clone() })?;
            let scan = scan_directory(
                src,
                &ScanOptions {
                    respect_gitignore: false,
                    include_hidden: true,
                    follow_symlinks: false,
                    threads: 0,
                },
            )?;
            for entry in &scan.entries {
                if entry.is_dir || entry.is_symlink {
                    continue;
                }
                let Ok(rel) = entry.path.strip_prefix(src) else {
                    continue;
                };
                let archive_name = Path::new(root_name)
                    .join(rel)
                    .to_string_lossy()
                    .replace('\\', "/");
                zip.start_file(archive_name, options)
                    .map_err(|e| FsError::Unsupported(format!("zip write error: {e}")))?;
                let mut f = File::open(&entry.path)?;
                total_bytes += io::copy(&mut f, &mut zip)?;
                files_processed += 1;
            }
        }
    }

    zip.finish()
        .map_err(|e| FsError::Unsupported(format!("zip finish error: {e}")))?;

    Ok(ArchiveReport {
        output_path: final_zip,
        files_processed,
        total_bytes,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Extracts a `.zip` or `.tar` archive safely into `dest_dir` (blocking Zip-Slip traversal).
pub fn extract_archive(archive_path: &Path, dest_dir: &Path) -> Result<ArchiveReport> {
    if !archive_path.is_file() {
        return Err(FsError::InvalidPath {
            path: archive_path.to_path_buf(),
        });
    }
    let start = Instant::now();
    fs::create_dir_all(dest_dir)?;

    let ext = archive_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();

    let mut files_processed = 0usize;
    let mut total_bytes = 0u64;

    if ext == "zip" {
        let f = File::open(archive_path)?;
        let mut archive = zip::ZipArchive::new(f)
            .map_err(|e| FsError::Unsupported(format!("invalid zip archive: {e}")))?;

        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| FsError::Unsupported(format!("zip entry error: {e}")))?;
            let raw_path = Path::new(entry.name());
            let Some(clean_rel) = sanitize_archive_rel_path(raw_path) else {
                continue;
            };
            let out_path = dest_dir.join(clean_rel);
            if entry.is_dir() {
                fs::create_dir_all(&out_path)?;
            } else {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out_file = File::create(&out_path)?;
                total_bytes += io::copy(&mut entry, &mut out_file)?;
                files_processed += 1;
            }
        }
    } else if ext == "tar" {
        let f = File::open(archive_path)?;
        let mut archive = tar::Archive::new(f);
        for item in archive.entries()? {
            let mut entry = item?;
            let raw_path = entry.path()?.into_owned();
            let Some(clean_rel) = sanitize_archive_rel_path(&raw_path) else {
                continue;
            };
            let out_path = dest_dir.join(clean_rel);
            if entry.header().entry_type().is_dir() {
                fs::create_dir_all(&out_path)?;
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out_file = File::create(&out_path)?;
                total_bytes += io::copy(&mut entry, &mut out_file)?;
                files_processed += 1;
            }
        }
    } else {
        return Err(FsError::Unsupported(format!(
            "unsupported archive format: .{ext} (supported: .zip, .tar)"
        )));
    }

    Ok(ArchiveReport {
        output_path: dest_dir.to_path_buf(),
        files_processed,
        total_bytes,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn zip_compress_and_extract_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let src_dir = dir.path().join("project");
        fs::create_dir_all(src_dir.join("sub")).expect("mkdir");
        fs::write(src_dir.join("hello.txt"), b"hello fastfs").expect("write");
        fs::write(src_dir.join("sub/data.bin"), vec![7u8; 4096]).expect("write");

        let zip_path = dir.path().join("project.zip");
        let c_rep = compress_to_zip(&[src_dir], &zip_path).expect("compress");
        assert_eq!(c_rep.files_processed, 2);
        assert!(zip_path.is_file());

        let extract_dir = dir.path().join("extracted");
        let e_rep = extract_archive(&zip_path, &extract_dir).expect("extract");
        assert_eq!(e_rep.files_processed, 2);
        assert_eq!(
            fs::read(extract_dir.join("project/hello.txt")).expect("read"),
            b"hello fastfs"
        );
        assert_eq!(
            fs::read(extract_dir.join("project/sub/data.bin")).expect("read"),
            vec![7u8; 4096]
        );
    }

    #[test]
    fn sanitize_blocks_zip_slip_traversal() {
        assert!(sanitize_archive_rel_path(Path::new("../evil.txt")).is_none());
        assert!(sanitize_archive_rel_path(Path::new("/etc/passwd")).is_none());
        assert_eq!(
            sanitize_archive_rel_path(Path::new("safe/dir/file.txt")),
            Some(PathBuf::from("safe/dir/file.txt"))
        );
    }
}
