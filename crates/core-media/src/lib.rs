use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use core_fs::TransferProgress;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Image processing error: {0}")]
    Image(#[from] image::ImageError),
    #[error("Unsupported format: {0}")]
    UnsupportedFormat(String),
    #[error("Invalid path: {0}")]
    InvalidPath(String),
}

pub type Result<T> = std::result::Result<T, MediaError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputImageFormat {
    Png,
    Jpg,
    Webp,
    Bmp,
    Ico,
    Gif,
    Tiff,
}

impl OutputImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
            Self::Ico => "ico",
            Self::Gif => "gif",
            Self::Tiff => "tiff",
        }
    }

    pub fn to_image_format(self) -> ImageFormat {
        match self {
            Self::Png => ImageFormat::Png,
            Self::Jpg => ImageFormat::Jpeg,
            Self::Webp => ImageFormat::WebP,
            Self::Bmp => ImageFormat::Bmp,
            Self::Ico => ImageFormat::Ico,
            Self::Gif => ImageFormat::Gif,
            Self::Tiff => ImageFormat::Tiff,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageMeta {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertOptions {
    pub target_format: OutputImageFormat,
    /// JPEG quality (1..=100). Ignored for lossless formats.
    pub quality: u8,
    /// Optional maximum width (preserves aspect ratio, never upscales).
    pub max_width: Option<u32>,
    /// Optional maximum height (preserves aspect ratio, never upscales).
    pub max_height: Option<u32>,
    /// Optional output directory. When `None`, writes alongside the source file.
    pub output_dir: Option<PathBuf>,
    /// Overwrite existing files if true; otherwise auto-suffix `_1`, `_2`, etc.
    pub overwrite: bool,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            target_format: OutputImageFormat::Webp,
            quality: 88,
            max_width: None,
            max_height: None,
            output_dir: None,
            overwrite: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertReport {
    pub converted: usize,
    pub failed: usize,
    pub total_input_bytes: u64,
    pub total_output_bytes: u64,
    pub elapsed_ms: f64,
    pub cancelled: bool,
    pub output_paths: Vec<String>,
    pub errors: Vec<String>,
}

/// Fast header-only image dimension & format lookup (does NOT decode pixels).
pub fn read_image_meta(path: &Path) -> Result<ImageMeta> {
    if !path.is_file() {
        return Err(MediaError::InvalidPath(path.display().to_string()));
    }
    let size_bytes = fs::metadata(path)?.len();
    let (width, height) = image::image_dimensions(path)?;
    let format = ImageFormat::from_path(path)
        .map(|f| format!("{f:?}").to_uppercase())
        .unwrap_or_else(|_| "IMAGE".to_string());
    Ok(ImageMeta {
        width,
        height,
        format,
        size_bytes,
    })
}

fn resolve_unique_output_path(
    src: &Path,
    output_dir: Option<&Path>,
    ext: &str,
    overwrite: bool,
) -> Result<PathBuf> {
    let dir = match output_dir {
        Some(d) => d,
        None => src
            .parent()
            .ok_or_else(|| MediaError::InvalidPath(src.display().to_string()))?,
    };
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| MediaError::InvalidPath(src.display().to_string()))?;

    let initial = dir.join(format!("{stem}.{ext}"));
    if overwrite && initial != src {
        return Ok(initial);
    }
    if !initial.exists() {
        return Ok(initial);
    }

    for idx in 1..10_000u32 {
        let candidate = dir.join(format!("{stem}_{idx}.{ext}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(MediaError::InvalidPath(format!(
        "Could not allocate unique output filename for {}",
        src.display()
    )))
}

fn convert_single_image(src: &Path, opts: &ConvertOptions) -> Result<(PathBuf, u64, u64)> {
    let input_bytes = fs::metadata(src)?.len();
    let mut img = image::open(src)?;

    // Optional aspect-ratio-preserving downscale (never upscale).
    if opts.max_width.is_some() || opts.max_height.is_some() {
        let max_w = opts.max_width.unwrap_or(u32::MAX).max(1);
        let max_h = opts.max_height.unwrap_or(u32::MAX).max(1);
        if img.width() > max_w || img.height() > max_h {
            img = img.resize(max_w, max_h, FilterType::Lanczos3);
        }
    }

    // ICO format requires <= 256x256 dimensions.
    if opts.target_format == OutputImageFormat::Ico && (img.width() > 256 || img.height() > 256) {
        img = img.resize(256, 256, FilterType::Lanczos3);
    }

    let out_path = resolve_unique_output_path(
        src,
        opts.output_dir.as_deref(),
        opts.target_format.extension(),
        opts.overwrite,
    )?;

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let file = File::create(&out_path)?;
    let mut writer = BufWriter::with_capacity(256 * 1024, file);

    match opts.target_format {
        OutputImageFormat::Jpg => {
            let quality = opts.quality.clamp(1, 100);
            let rgb = img.to_rgb8();
            let mut encoder = JpegEncoder::new_with_quality(&mut writer, quality);
            encoder.encode_image(&DynamicImage::ImageRgb8(rgb))?;
        }
        OutputImageFormat::Bmp => {
            let rgb = img.to_rgb8();
            DynamicImage::ImageRgb8(rgb).write_to(&mut writer, ImageFormat::Bmp)?;
        }
        other => {
            img.write_to(&mut writer, other.to_image_format())?;
        }
    }

    drop(writer);
    let output_bytes = fs::metadata(&out_path)?.len();
    Ok((out_path, input_bytes, output_bytes))
}

/// Converts a batch of image files in parallel across all CPU cores using `rayon`.
pub fn convert_images_batch(
    sources: &[PathBuf],
    opts: &ConvertOptions,
    progress_tx: Option<tokio::sync::mpsc::Sender<TransferProgress>>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<ConvertReport> {
    let start = Instant::now();
    if let Some(dir) = &opts.output_dir {
        fs::create_dir_all(dir)?;
    }

    let total_files = sources.len();
    let total_bytes: u64 = sources
        .iter()
        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
        .sum();

    let converted = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let bytes_done = AtomicU64::new(0);
    let total_in = AtomicU64::new(0);
    let total_out = AtomicU64::new(0);
    let cancelled = AtomicBool::new(false);
    let output_paths: Mutex<Vec<String>> = Mutex::new(Vec::with_capacity(total_files));
    let errors: Mutex<Vec<String>> = Mutex::new(Vec::new());

    sources.par_iter().for_each(|src| {
        if let Some(flag) = &cancel_flag
            && flag.load(Ordering::Relaxed)
        {
            cancelled.store(true, Ordering::Relaxed);
            return;
        }

        let name = src
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();

        match convert_single_image(src, opts) {
            Ok((out_path, in_b, out_b)) => {
                let done = converted.fetch_add(1, Ordering::Relaxed) + 1;
                let b = bytes_done.fetch_add(in_b, Ordering::Relaxed) + in_b;
                total_in.fetch_add(in_b, Ordering::Relaxed);
                total_out.fetch_add(out_b, Ordering::Relaxed);
                if let Ok(mut guard) = output_paths.lock() {
                    guard.push(out_path.to_string_lossy().to_string());
                }
                if let Some(tx) = &progress_tx {
                    let _ = tx.try_send(TransferProgress {
                        files_copied: done,
                        files_skipped: failed.load(Ordering::Relaxed),
                        total_files,
                        bytes_copied: b,
                        total_bytes,
                        current_file: name,
                        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
                    });
                }
            }
            Err(err) => {
                failed.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut guard) = errors.lock() {
                    guard.push(format!("{name}: {err}"));
                }
            }
        }
    });

    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let done_count = converted.load(Ordering::Relaxed);
    let fail_count = failed.load(Ordering::Relaxed);
    let done_bytes = bytes_done.load(Ordering::Relaxed);

    if let Some(tx) = &progress_tx {
        let _ = tx.try_send(TransferProgress {
            files_copied: done_count,
            files_skipped: fail_count,
            total_files,
            bytes_copied: done_bytes,
            total_bytes,
            current_file: String::new(),
            elapsed_ms,
        });
    }

    Ok(ConvertReport {
        converted: done_count,
        failed: fail_count,
        total_input_bytes: total_in.load(Ordering::Relaxed),
        total_output_bytes: total_out.load(Ordering::Relaxed),
        elapsed_ms,
        cancelled: cancelled.load(Ordering::Relaxed),
        output_paths: output_paths.into_inner().unwrap_or_default(),
        errors: errors.into_inner().unwrap_or_default(),
    })
}

/// Combines one or more images into a single multi-page PDF 1.4 document with zero extra
/// PDF crate overhead. Images are decoded & JPEG-encoded in parallel via `rayon`, stripping
/// EXIF/GPS metadata automatically.
pub fn images_to_pdf(
    sources: &[PathBuf],
    output_path: &Path,
    quality: u8,
) -> Result<ConvertReport> {
    let start = Instant::now();
    if sources.is_empty() {
        return Err(MediaError::InvalidPath("no input images provided".into()));
    }

    struct EncodedPdfPage {
        width: u32,
        height: u32,
        jpeg_bytes: Vec<u8>,
        input_bytes: u64,
    }

    let q = quality.clamp(20, 100);
    let encoded: Vec<std::result::Result<EncodedPdfPage, String>> = sources
        .par_iter()
        .map(|src| {
            let name = src
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let input_bytes = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
            let img = image::open(src).map_err(|e| format!("{name}: {e}"))?;
            let (width, height) = (img.width(), img.height());
            let rgb = img.to_rgb8();
            let mut jpeg_bytes = Vec::new();
            let mut enc = JpegEncoder::new_with_quality(&mut jpeg_bytes, q);
            enc.encode_image(&DynamicImage::ImageRgb8(rgb))
                .map_err(|e| format!("{name}: {e}"))?;
            Ok(EncodedPdfPage {
                width,
                height,
                jpeg_bytes,
                input_bytes,
            })
        })
        .collect();

    let mut pages: Vec<EncodedPdfPage> = Vec::with_capacity(encoded.len());
    let mut errors = Vec::new();
    let mut total_in = 0u64;

    for item in encoded {
        match item {
            Ok(page) => {
                total_in += page.input_bytes;
                pages.push(page);
            }
            Err(e) => errors.push(e),
        }
    }

    if pages.is_empty() {
        return Err(MediaError::UnsupportedFormat(errors.join("; ")));
    }

    // Resolve unique output path so we never clobber an existing PDF unexpectedly.
    let final_out = if output_path.exists() {
        let dir = output_path
            .parent()
            .ok_or_else(|| MediaError::InvalidPath(output_path.display().to_string()))?;
        let stem = output_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("merged");
        let mut chosen = output_path.to_path_buf();
        for idx in 1..10_000u32 {
            let cand = dir.join(format!("{stem}_{idx}.pdf"));
            if !cand.exists() {
                chosen = cand;
                break;
            }
        }
        chosen
    } else {
        output_path.to_path_buf()
    };

    if let Some(parent) = final_out.parent() {
        fs::create_dir_all(parent)?;
    }

    // Build PDF 1.4:
    // Object 1 = Catalog, Object 2 = Pages
    // For page i (0..N):
    //   page_obj    = 3 + i*3
    //   content_obj = 4 + i*3
    //   image_obj   = 5 + i*3
    let mut pdf = Vec::with_capacity(pages.iter().map(|p| p.jpeg_bytes.len() + 512).sum());
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets: Vec<usize> = Vec::with_capacity(2 + pages.len() * 3);

    // 1 0 obj (Catalog)
    offsets.push(pdf.len());
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2 0 obj (Pages)
    offsets.push(pdf.len());
    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + i * 3))
        .collect::<Vec<_>>()
        .join(" ");
    let pages_obj = format!(
        "2 0 obj\n<< /Type /Pages /Kids [ {kids} ] /Count {} >>\nendobj\n",
        pages.len()
    );
    pdf.extend_from_slice(pages_obj.as_bytes());

    for (i, page) in pages.iter().enumerate() {
        let (w, h, jpeg_bytes) = (page.width, page.height, &page.jpeg_bytes);
        let page_id = 3 + i * 3;
        let content_id = 4 + i * 3;
        let img_id = 5 + i * 3;

        // Scale page points cleanly
        let (pw, ph) = (w as f64, h as f64);

        // Page object
        offsets.push(pdf.len());
        let page_str = format!(
            "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /XObject << /Im0 {img_id} 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
        );
        pdf.extend_from_slice(page_str.as_bytes());

        // Content stream drawing the image full-bleed on the page
        let draw_cmd = format!("q\n{pw:.2} 0 0 {ph:.2} 0 0 cm\n/Im0 Do\nQ\n");
        offsets.push(pdf.len());
        let content_str = format!(
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n{draw_cmd}endstream\nendobj\n",
            draw_cmd.len()
        );
        pdf.extend_from_slice(content_str.as_bytes());

        // Image XObject (raw JPEG stream via DCTDecode)
        offsets.push(pdf.len());
        let img_header = format!(
            "{img_id} 0 obj\n<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            jpeg_bytes.len()
        );
        pdf.extend_from_slice(img_header.as_bytes());
        pdf.extend_from_slice(jpeg_bytes);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    }

    // Xref table
    let xref_offset = pdf.len();
    let total_objs = offsets.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {total_objs}\n0000000000 65535 f \n").as_bytes());
    for off in &offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }

    let trailer =
        format!("trailer\n<< /Size {total_objs} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n");
    pdf.extend_from_slice(trailer.as_bytes());

    let mut f = BufWriter::new(File::create(&final_out)?);
    f.write_all(&pdf)?;
    f.flush()?;

    let out_bytes = pdf.len() as u64;
    Ok(ConvertReport {
        converted: pages.len(),
        failed: errors.len(),
        total_input_bytes: total_in,
        total_output_bytes: out_bytes,
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        cancelled: false,
        output_paths: vec![final_out.to_string_lossy().to_string()],
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use tempfile::tempdir;

    fn make_sample_png(path: &Path, w: u32, h: u32) {
        let mut img = RgbaImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255]);
        }
        img.save(path).expect("save sample png");
    }

    #[test]
    fn converts_png_to_all_supported_formats_and_reads_meta() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("sample.png");
        make_sample_png(&src, 320, 200);

        let meta = read_image_meta(&src).expect("meta");
        assert_eq!(meta.width, 320);
        assert_eq!(meta.height, 200);
        assert_eq!(meta.format, "PNG");

        let formats = [
            OutputImageFormat::Jpg,
            OutputImageFormat::Webp,
            OutputImageFormat::Bmp,
            OutputImageFormat::Ico,
            OutputImageFormat::Gif,
            OutputImageFormat::Tiff,
            OutputImageFormat::Png,
        ];

        for fmt in formats {
            let out_dir = dir.path().join(fmt.extension());
            let opts = ConvertOptions {
                target_format: fmt,
                quality: 85,
                max_width: None,
                max_height: None,
                output_dir: Some(out_dir),
                overwrite: true,
            };
            let report = convert_images_batch(std::slice::from_ref(&src), &opts, None, None)
                .expect("convert");
            assert_eq!(report.converted, 1, "format {:?}", fmt);
            assert_eq!(report.failed, 0);
            assert_eq!(report.output_paths.len(), 1);

            let out_meta = read_image_meta(Path::new(&report.output_paths[0])).expect("out meta");
            if fmt == OutputImageFormat::Ico {
                assert!(out_meta.width <= 256 && out_meta.height <= 256);
            } else {
                assert_eq!(out_meta.width, 320);
                assert_eq!(out_meta.height, 200);
            }
        }
    }

    #[test]
    fn batch_parallel_resize_and_cancel() {
        let dir = tempdir().expect("tempdir");
        let mut sources = Vec::new();
        for i in 0..8 {
            let p = dir.path().join(format!("img_{i}.png"));
            make_sample_png(&p, 400, 200);
            sources.push(p);
        }

        let out_dir = dir.path().join("resized");
        let opts = ConvertOptions {
            target_format: OutputImageFormat::Jpg,
            quality: 80,
            max_width: Some(100),
            max_height: Some(100),
            output_dir: Some(out_dir),
            overwrite: false,
        };
        let report = convert_images_batch(&sources, &opts, None, None).expect("batch");
        assert_eq!(report.converted, 8);
        assert_eq!(report.failed, 0);
        for out in &report.output_paths {
            let meta = read_image_meta(Path::new(out)).expect("meta");
            assert_eq!(meta.width, 100);
            assert_eq!(meta.height, 50);
        }

        // Verify cancellation flag stops immediately
        let cancel = Arc::new(AtomicBool::new(true));
        let cancelled_report =
            convert_images_batch(&sources, &opts, None, Some(cancel)).expect("cancel");
        assert!(cancelled_report.cancelled);
        assert_eq!(cancelled_report.converted, 0);
    }

    #[test]
    fn images_to_pdf_creates_valid_multipage_pdf() {
        let dir = tempdir().expect("tempdir");
        let img1 = dir.path().join("page1.png");
        let img2 = dir.path().join("page2.png");
        make_sample_png(&img1, 200, 300);
        make_sample_png(&img2, 300, 200);

        let pdf_out = dir.path().join("combined.pdf");
        let report = images_to_pdf(&[img1, img2], &pdf_out, 85).expect("pdf");
        assert_eq!(report.converted, 2);
        assert_eq!(report.failed, 0);
        assert_eq!(report.output_paths.len(), 1);

        let raw = fs::read(&pdf_out).expect("read pdf");
        assert!(raw.starts_with(b"%PDF-1.4\n"));
        assert!(raw.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&raw);
        assert!(text.contains("/Count 2"));
    }
}
