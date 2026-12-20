//! Zero-install Mobile QR Web Drop server (`axum` + `qrcode`).
//!
//! Starts an embedded LAN HTTP server protected by a random per-session token and
//! renders a crisp SVG QR code so any iOS or Android browser can upload/download
//! files and folders with zero app installation and zero external CDN dependencies.

use std::fs::{self, File as StdFile};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post, put};
use core_fs::{ScanOptions, scan_directory};
use qrcode::QrCode;
use qrcode::render::svg;
use rand::Rng;
use serde::{Deserialize, Serialize};
use tokio::fs::File as TokioFile;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::net::TcpListener;
use tokio::sync::{Notify, broadcast};
use tokio_util::io::ReaderStream;
use tracing::{debug, warn};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::discovery::{detect_local_ips, select_best_ip};
use crate::{NetError, Result};

/// Metadata for a file or folder exposed for one-tap mobile download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedEntry {
    pub id: usize,
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// Real-time upload/download activity events emitted by [`WebDropHandle::subscribe`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WebDropEvent {
    FileUploaded {
        file_name: String,
        saved_path: PathBuf,
        bytes_written: u64,
    },
    FileDownloaded {
        item_name: String,
        bytes_sent: u64,
    },
    TextReceived {
        text: String,
    },
}

/// Public connection details and QR SVG for an active Web Drop session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebDropInfo {
    pub url: String,
    pub qr_svg: String,
    pub port: u16,
    pub token: String,
    pub pin: Option<String>,
    pub shared_items: Vec<SharedEntry>,
}

struct WebDropState {
    token: String,
    pin: Option<String>,
    device_name: String,
    save_dir: PathBuf,
    browse_root: PathBuf,
    current_dir: RwLock<Option<PathBuf>>,
    shared_items: RwLock<Vec<SharedEntry>>,
    shared_text: RwLock<Option<String>>,
    event_tx: broadcast::Sender<WebDropEvent>,
}

/// Handle to a running embedded Axum QR Web Drop server.
pub struct WebDropHandle {
    url: String,
    qr_svg: String,
    port: u16,
    state: Arc<WebDropState>,
    shutdown_notify: Arc<Notify>,
}

impl WebDropHandle {
    /// Returns current session info including URL, QR SVG, and shared items.
    #[must_use]
    pub fn info(&self) -> WebDropInfo {
        let shared_items = self
            .state
            .shared_items
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        WebDropInfo {
            url: self.url.clone(),
            qr_svg: self.qr_svg.clone(),
            port: self.port,
            token: self.state.token.clone(),
            pin: self.state.pin.clone(),
            shared_items,
        }
    }

    /// Replaces the list of shared files/folders live without changing the QR URL.
    pub fn update_shared_paths(&self, paths: Vec<PathBuf>) -> Result<WebDropInfo> {
        let entries = build_shared_entries(&paths);
        if let Ok(mut guard) = self.state.shared_items.write() {
            *guard = entries;
        }
        Ok(self.info())
    }

    /// Updates the desktop's currently open directory so mobile can pick it as a one-tap destination.
    pub fn set_current_dir(&self, dir: Option<PathBuf>) {
        if let Ok(mut guard) = self.state.current_dir.write() {
            *guard = dir;
        }
    }

    /// Updates the text/clipboard snippet visible on connected phones.
    pub fn set_shared_text(&self, text: String) {
        if let Ok(mut guard) = self.state.shared_text.write() {
            *guard = if text.trim().is_empty() {
                None
            } else {
                Some(text)
            };
        }
    }

    /// Subscribes to live [`WebDropEvent`] upload/download notifications.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<WebDropEvent> {
        self.state.event_tx.subscribe()
    }

    /// Triggers graceful shutdown of the embedded Axum HTTP server.
    pub fn shutdown(&self) {
        self.shutdown_notify.notify_waiters();
    }
}

impl Drop for WebDropHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill(&mut bytes);
    let mut hex = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn generate_pin_code() -> String {
    let n: u16 = rand::rng().random_range(1000..=9999);
    format!("{n:04}")
}

fn check_pin(state: &WebDropState, headers: &HeaderMap, query_pin: Option<&str>) -> bool {
    let Some(ref expected) = state.pin else {
        return true;
    };
    if let Some(q) = query_pin
        && q == expected
    {
        return true;
    }
    if let Some(h) = headers.get("x-fastfs-pin").and_then(|v| v.to_str().ok())
        && h == expected
    {
        return true;
    }
    false
}

fn generate_qr_svg(url: &str) -> Result<String> {
    let code = QrCode::new(url.as_bytes()).map_err(|e| NetError::TransferAborted {
        reason: format!("failed to encode QR code: {e}"),
    })?;
    let svg_str = code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#09090b"))
        .light_color(svg::Color("#ffffff"))
        .build();
    // Strip optional XML declaration so `qr_svg` starts cleanly with `<svg` for inline HTML/React.
    if let Some(idx) = svg_str.find("<svg") {
        Ok(svg_str[idx..].to_string())
    } else {
        Ok(svg_str)
    }
}

fn build_shared_entries(paths: &[PathBuf]) -> Vec<SharedEntry> {
    let mut out = Vec::new();
    for path in paths {
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let is_dir = meta.is_dir();
        let size_bytes = if is_dir { 0 } else { meta.len() };
        out.push(SharedEntry {
            id: out.len(),
            name,
            path: path.clone(),
            is_dir,
            size_bytes,
        });
    }
    out
}

/// Strictly sanitizes an uploaded filename against path traversal and control bytes.
#[must_use]
pub fn sanitize_upload_filename(raw: &str) -> String {
    // Take only the final path component across both POSIX `/` and Windows `\`.
    let last_part = raw
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or("upload.bin");

    let cleaned: String = last_part
        .chars()
        .filter(|&c| c != '\0' && !c.is_control() && c != '/' && c != '\\')
        .collect();

    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "upload.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Strictly sanitizes a relative path (e.g., `MyAlbum/day1/pic.jpg`) from a folder upload.
///
/// Rejects any `..` traversal component, absolute root, drive prefix, or control bytes.
/// Returns `Some((parent_rel_dir, clean_filename))` on valid relative paths, or `None` if unsafe/empty.
#[must_use]
pub fn sanitize_relative_path(raw: &str) -> Option<(PathBuf, String)> {
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for seg in raw.split(['/', '\\']) {
        let trimmed = seg.trim();
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        if trimmed == ".." || trimmed.ends_with(':') {
            return None;
        }
        parts.push(trimmed.to_string());
    }
    let file_part = parts.pop()?;
    let clean_file = sanitize_upload_filename(&file_part);
    let mut parent = PathBuf::new();
    for dir in parts {
        let clean_dir = dir.trim_matches('.');
        if clean_dir.is_empty() {
            return None;
        }
        parent.push(clean_dir);
    }
    Some((parent, clean_file))
}

/// Resolves a collision-free destination path inside `save_dir` (e.g., `photo (1).jpg`).
fn deduplicate_save_path(save_dir: &Path, clean_name: &str) -> (PathBuf, String) {
    let candidate = save_dir.join(clean_name);
    if !candidate.exists() {
        return (candidate, clean_name.to_string());
    }

    let path = Path::new(clean_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| clean_name.to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for idx in 1..10_000usize {
        let next_name = format!("{stem} ({idx}){ext}");
        let next_path = save_dir.join(&next_name);
        if !next_path.exists() {
            return (next_path, next_name);
        }
    }

    (
        save_dir.join(format!("{stem}_copy{ext}")),
        format!("{stem}_copy{ext}"),
    )
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Categorizes a filename into a type-based subfolder name (`Images`, `Videos`, `Audio`, `Documents`, `Archives`, `Other`).
fn categorize_filename(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "svg" | "ico"
        | "tiff" | "tif" | "avif" | "raw" | "dng" => "Images",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "3gp" | "flv" | "wmv" => "Videos",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "opus" | "wma" => "Audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "rtf"
        | "odt" | "ods" | "odp" | "epub" | "json" | "xml" | "yaml" | "yml" => "Documents",
        "zip" | "tar" | "gz" | "tgz" | "xz" | "7z" | "rar" | "bz2" | "zst" | "apk" | "deb"
        | "iso" => "Archives",
        _ => "Other",
    }
}

/// Computes the canonicalized safe root directory that mobile clients may browse and upload into.
/// If `save_dir` resides under the user's `$HOME`, `$HOME` is used so Desktop/Documents/Downloads/etc.
/// are reachable; otherwise `save_dir` itself is the root (keeping temp-dir tests strictly sandboxed).
fn compute_browse_root(save_dir: &Path) -> PathBuf {
    let canon_save = fs::canonicalize(save_dir).unwrap_or_else(|_| save_dir.to_path_buf());
    if let Ok(home_str) = std::env::var("HOME")
        && let Ok(canon_home) = fs::canonicalize(Path::new(&home_str))
        && canon_save.starts_with(&canon_home)
    {
        return canon_home;
    }
    canon_save
}

/// Validates and resolves a client-supplied folder path strictly within `state.browse_root`.
fn resolve_safe_folder(state: &WebDropState, requested: Option<&str>) -> Option<PathBuf> {
    let raw = match requested.map(str::trim) {
        Some(s) if !s.is_empty() => s,
        _ => return Some(state.save_dir.clone()),
    };

    if raw.contains('\0') {
        return None;
    }

    let candidate = Path::new(raw);
    for comp in candidate.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return None;
        }
    }

    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        state.browse_root.join(candidate)
    };

    let canon = fs::canonicalize(&joined).ok()?;
    if !canon.starts_with(&state.browse_root) || !canon.is_dir() {
        return None;
    }
    Some(canon)
}

#[derive(Serialize)]
struct PresetLocation {
    label: String,
    path: String,
}

#[derive(Serialize)]
struct DirEntryInfo {
    name: String,
    path: String,
}

#[derive(Serialize)]
struct DirListResponse {
    current: String,
    parent: Option<String>,
    root: String,
    presets: Vec<PresetLocation>,
    dirs: Vec<DirEntryInfo>,
}

fn build_destination_presets(state: &WebDropState) -> Vec<PresetLocation> {
    let mut presets = Vec::new();
    let mut seen = std::collections::HashSet::<PathBuf>::new();

    let mut push_if_valid = |label: String, path: PathBuf| {
        let canon = fs::canonicalize(&path).unwrap_or(path);
        if canon.starts_with(&state.browse_root) && canon.is_dir() && seen.insert(canon.clone()) {
            presets.push(PresetLocation {
                label,
                path: canon.to_string_lossy().into_owned(),
            });
        }
    };

    push_if_valid("FastFS Downloads".to_string(), state.save_dir.clone());

    if let Ok(guard) = state.current_dir.read()
        && let Some(ref cur) = *guard
    {
        let name = cur
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Current".to_string());
        push_if_valid(format!("Open: {name}"), cur.clone());
    }

    for folder in ["Downloads", "Desktop", "Documents", "Pictures", "Videos"] {
        let p = state.browse_root.join(folder);
        if p.is_dir() {
            push_if_valid(folder.to_string(), p);
        }
    }

    presets
}

fn format_bytes_human(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

fn render_mobile_page(state: &WebDropState) -> String {
    let device = escape_html(&state.device_name);
    let token = &state.token;
    let pin_card = if state.pin.is_some() {
        r#"<div style="margin-bottom:12px"><label style="display:block;font-size:12px;color:#a1a1aa;margin-bottom:4px">4-Digit Session PIN</label><input id="pinInput" type="text" inputmode="numeric" maxlength="4" placeholder="Enter 4-digit PIN from desktop" style="width:100%;padding:10px;border-radius:10px;background:#09090b;border:1px solid #3f3f46;color:#fff;font-size:16px;letter-spacing:4px;text-align:center" /></div>"#
    } else {
        ""
    };
    let items = state
        .shared_items
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();

    let mut items_html = String::new();
    if items.is_empty() {
        items_html.push_str(
            r#"<div class="empty">No files shared from computer yet. Select files on desktop and click QR Drop.</div>"#,
        );
    } else {
        for item in &items {
            let escaped_name = escape_html(&item.name);
            let meta = if item.is_dir {
                "Folder (.zip)".to_string()
            } else {
                format_bytes_human(item.size_bytes)
            };
            items_html.push_str(&format!(
                r#"<a class="item" href="/{token}/download/{id}"><div><div class="iname">{escaped_name}</div><div class="imeta">{meta}</div></div><span class="dl">Download</span></a>"#,
                id = item.id
            ));
        }
    }

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1" />
<title>FastFS — {device}</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; background:#1c1c1e; color:#ececee; padding:16px; }}
  .wrap {{ max-width:520px; margin:0 auto; display:flex; flex-direction:column; gap:14px; }}
  .hdr {{ display:flex; align-items:center; justify-content:space-between; background:#252528; border:1px solid #333338; border-radius:10px; padding:12px 14px; }}
  .brand {{ font-weight:600; font-size:15px; }}
  .badge {{ font-size:11px; color:#d4d4d8; background:#2e2e33; border:1px solid #3f3f46; padding:3px 8px; border-radius:6px; }}
  .card {{ background:#252528; border:1px solid #333338; border-radius:10px; padding:14px; }}
  h2 {{ margin:0 0 10px 0; font-size:12px; font-weight:600; color:#a1a1aa; }}
  .drop {{ border:1px dashed #4a4a52; border-radius:8px; padding:22px 14px; text-align:center; cursor:pointer; background:#1e1e21; }}
  .drop.over {{ border-color:#3b82f6; background:#232833; }}
  .btn {{ display:inline-block; margin-top:10px; background:#2563eb; color:#fff; border:none; border-radius:6px; padding:8px 16px; font-weight:500; font-size:13px; cursor:pointer; }}
  .pbar {{ height:6px; background:#333338; border-radius:4px; overflow:hidden; margin-top:12px; display:none; }}
  .pfill {{ height:100%; width:0%; background:#3b82f6; transition:width 80ms linear; }}
  .status {{ font-size:12px; color:#a1a1aa; margin-top:8px; min-height:18px; }}
  .item {{ display:flex; align-items:center; justify-content:space-between; gap:12px; padding:10px 12px; border-radius:8px; background:#1e1e21; border:1px solid #333338; text-decoration:none; color:#ececee; margin-bottom:8px; }}
  .iname {{ font-size:13px; font-weight:500; word-break:break-all; }}
  .imeta {{ font-size:11px; color:#8e8e93; margin-top:2px; }}
  .dl {{ font-size:12px; font-weight:500; color:#60a5fa; white-space:nowrap; }}
  .empty {{ font-size:13px; color:#8e8e93; text-align:center; padding:12px 4px; }}
  .dest-box {{ background:#1e1e21; border:1px solid #333338; border-radius:8px; padding:10px 12px; margin-bottom:10px; }}
  .dest-row {{ display:flex; align-items:center; justify-content:space-between; gap:8px; }}
  .dest-path {{ font-size:12px; color:#ececee; font-weight:500; word-break:break-all; }}
  .dest-sub {{ font-size:11px; color:#8e8e93; margin-top:2px; word-break:break-all; }}
  .btn-sec {{ background:#2e2e33; color:#ececee; border:1px solid #3f3f46; border-radius:6px; padding:5px 10px; font-size:12px; font-weight:500; cursor:pointer; white-space:nowrap; }}
  .chips {{ display:flex; flex-wrap:wrap; gap:6px; margin-top:8px; }}
  .chip {{ background:#2a2a2f; color:#d4d4d8; border:1px solid #3f3f46; border-radius:14px; padding:4px 10px; font-size:11px; cursor:pointer; }}
  .chip.active {{ background:#2563eb; border-color:#3b82f6; color:#fff; }}
  .opt-row {{ display:flex; align-items:center; gap:8px; margin-top:8px; font-size:12px; color:#a1a1aa; cursor:pointer; user-select:none; }}
  .browser {{ margin-top:10px; padding-top:10px; border-top:1px solid #333338; display:none; }}
  .b-bar {{ display:flex; align-items:center; gap:6px; margin-bottom:8px; }}
  .b-cur {{ flex:1; font-size:11px; color:#a1a1aa; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }}
  .b-list {{ max-height:190px; overflow-y:auto; display:flex; flex-direction:column; gap:4px; margin-bottom:8px; }}
  .b-item {{ display:flex; align-items:center; justify-content:space-between; padding:7px 10px; border-radius:6px; background:#252528; border:1px solid #333338; color:#ececee; font-size:12px; cursor:pointer; text-align:left; }}
  .b-new {{ display:flex; gap:6px; margin-bottom:8px; }}
  .b-input {{ flex:1; padding:6px 8px; border-radius:6px; background:#141416; border:1px solid #3f3f46; color:#ececee; font-size:12px; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="hdr">
    <div><div class="brand">FastFS Web Drop</div><div style="font-size:12px;color:#a1a1aa">{device}</div></div>
    <span class="badge">LAN Connected</span>
  </div>
  <div class="card">
    <h2>Send to Computer</h2>
    {pin_card}
    <div class="dest-box">
      <div class="dest-row">
        <div style="min-width:0">
          <div style="font-size:11px;color:#8e8e93">Save location on computer</div>
          <div id="destLabel" class="dest-path">FastFS Downloads</div>
          <div id="destFullPath" class="dest-sub"></div>
        </div>
        <button class="btn-sec" type="button" id="browseBtn">Browse...</button>
      </div>
      <div id="presetChips" class="chips"></div>
      <label class="opt-row">
        <input id="organizeChk" type="checkbox" />
        <span>Auto-organize into Images / Videos / Documents</span>
      </label>
      <div id="folderBrowser" class="browser">
        <div class="b-bar">
          <button class="btn-sec" type="button" id="upDirBtn">&#8593; Up</button>
          <div id="browserCurPath" class="b-cur"></div>
          <button class="btn" type="button" id="selectCurDirBtn" style="margin:0;padding:5px 10px;font-size:12px">Use Here</button>
        </div>
        <div class="b-new">
          <input id="newFolderInput" class="b-input" type="text" placeholder="New folder name..." />
          <button class="btn-sec" type="button" id="createFolderBtn">+ Folder</button>
        </div>
        <div id="browserList" class="b-list"></div>
      </div>
    </div>
    <div id="drop" class="drop">
      <div style="font-size:14px;color:#d4d4d8">Choose files or an entire folder to transfer</div>
      <div style="display:flex;justify-content:center;gap:8px;flex-wrap:wrap;margin-top:10px">
        <button class="btn" type="button" id="pickBtn" style="margin-top:0">Select Files</button>
        <button class="btn-sec" type="button" id="pickFolderBtn" style="padding:8px 14px;font-size:13px">Select Folder</button>
      </div>
      <input id="fileInput" type="file" multiple style="display:none" />
      <input id="folderInput" type="file" webkitdirectory directory multiple style="display:none" />
    </div>
    <div id="pbar" class="pbar"><div id="pfill" class="pfill"></div></div>
    <div id="status" class="status"></div>
  </div>
  <div class="card">
    <h2>Download from Computer</h2>
    {items_html}
  </div>
  <div class="card">
    <h2>Clipboard / Text Share</h2>
    <div id="pcTextBox" style="display:none;margin-bottom:10px;padding:10px;border-radius:8px;background:#1e1e21;border:1px solid #333338;">
      <div style="font-size:11px;color:#8e8e93;margin-bottom:4px">From Computer</div>
      <div id="pcTextVal" style="font-size:13px;word-break:break-word;white-space:pre-wrap;color:#ececee;"></div>
      <button class="btn" type="button" id="copyPcBtn" style="margin-top:8px;padding:5px 12px;font-size:12px">Copy Text</button>
    </div>
    <textarea id="noteInput" rows="2" placeholder="Paste a link or note to send to computer..." style="width:100%;padding:8px 10px;border-radius:8px;background:#1e1e21;border:1px solid #333338;color:#ececee;font-size:13px;font-family:inherit;resize:vertical;"></textarea>
    <div style="display:flex;align-items:center;justify-content:space-between;margin-top:6px;">
      <span id="noteStatus" style="font-size:11px;color:#8e8e93;"></span>
      <button class="btn" type="button" id="sendNoteBtn" style="margin-top:0;padding:6px 14px;font-size:12px">Send Text</button>
    </div>
  </div>
</div>
<script>
  const noteInput = document.getElementById('noteInput');
  const noteStatus = document.getElementById('noteStatus');
  document.getElementById('sendNoteBtn').onclick = async () => {{
    const txt = noteInput.value.trim();
    if (!txt) return;
    const pinEl = document.getElementById('pinInput');
    const headers = {{ 'Content-Type': 'application/json' }};
    if (pinEl && pinEl.value.trim()) headers['X-FastFS-Pin'] = pinEl.value.trim();
    const res = await fetch('/{token}/text', {{ method: 'POST', headers, body: JSON.stringify({{ text: txt }}) }});
    if (res.ok) {{ noteInput.value = ''; noteStatus.textContent = 'Sent to computer!'; }}
    else {{ noteStatus.textContent = 'Failed (' + res.status + ')'; }}
  }};
  async function refreshPcText() {{
    try {{
      const res = await fetch('/{token}/text');
      if (!res.ok) return;
      const data = await res.json();
      const box = document.getElementById('pcTextBox');
      if (data && data.text) {{
        document.getElementById('pcTextVal').textContent = data.text;
        box.style.display = 'block';
        document.getElementById('copyPcBtn').onclick = () => {{
          navigator.clipboard?.writeText(data.text);
          document.getElementById('copyPcBtn').textContent = 'Copied!';
          setTimeout(() => document.getElementById('copyPcBtn').textContent = 'Copy Text', 1500);
        }};
      }}
    }} catch (_) {{}}
  }}
  refreshPcText();
  setInterval(refreshPcText, 3000);
  const input = document.getElementById('fileInput');
  const folderInput = document.getElementById('folderInput');
  const drop = document.getElementById('drop');
  const pbar = document.getElementById('pbar');
  const pfill = document.getElementById('pfill');
  const statusEl = document.getElementById('status');
  const destLabel = document.getElementById('destLabel');
  const destFullPath = document.getElementById('destFullPath');
  const presetChips = document.getElementById('presetChips');
  const organizeChk = document.getElementById('organizeChk');
  const browseBtn = document.getElementById('browseBtn');
  const folderBrowser = document.getElementById('folderBrowser');
  const browserCurPath = document.getElementById('browserCurPath');
  const browserList = document.getElementById('browserList');
  const upDirBtn = document.getElementById('upDirBtn');
  const selectCurDirBtn = document.getElementById('selectCurDirBtn');
  const newFolderInput = document.getElementById('newFolderInput');
  const createFolderBtn = document.getElementById('createFolderBtn');

  let selectedDestPath = '';
  let selectedDestLabel = 'FastFS Downloads';
  let browseCurPath = '';
  let browseParentPath = null;
  let presetsCache = [];

  function pinHeaders() {{
    const pinEl = document.getElementById('pinInput');
    const h = {{}};
    if (pinEl && pinEl.value.trim()) h['X-FastFS-Pin'] = pinEl.value.trim();
    return h;
  }}

  function setDestination(path, label) {{
    selectedDestPath = path || '';
    selectedDestLabel = label || (path ? path.split('/').filter(Boolean).pop() || path : 'FastFS Downloads');
    destLabel.textContent = selectedDestLabel;
    destFullPath.textContent = selectedDestPath;
    renderPresets();
  }}

  function renderPresets() {{
    presetChips.innerHTML = '';
    for (const p of presetsCache) {{
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'chip' + (selectedDestPath === p.path ? ' active' : '');
      btn.textContent = p.label;
      btn.onclick = () => {{
        setDestination(p.path, p.label);
        folderBrowser.style.display = 'none';
      }};
      presetChips.appendChild(btn);
    }}
  }}

  async function loadDirs(targetPath) {{
    const q = targetPath ? '?path=' + encodeURIComponent(targetPath) : '';
    const res = await fetch('/{token}/dirs' + q, {{ headers: pinHeaders() }});
    if (!res.ok) return;
    const data = await res.json();
    presetsCache = data.presets || [];
    if (!selectedDestPath && presetsCache.length) {{
      selectedDestPath = presetsCache[0].path;
      selectedDestLabel = presetsCache[0].label;
      destLabel.textContent = selectedDestLabel;
      destFullPath.textContent = selectedDestPath;
    }}
    renderPresets();
    browseCurPath = data.current;
    browseParentPath = data.parent;
    browserCurPath.textContent = data.current;
    upDirBtn.disabled = !data.parent;
    upDirBtn.style.opacity = data.parent ? '1' : '0.45';
    browserList.innerHTML = '';
    if (!data.dirs || !data.dirs.length) {{
      const empty = document.createElement('div');
      empty.className = 'empty';
      empty.textContent = 'No subfolders here';
      browserList.appendChild(empty);
    }} else {{
      for (const d of data.dirs) {{
        const row = document.createElement('button');
        row.type = 'button';
        row.className = 'b-item';
        row.innerHTML = '<span>&#128193; ' + d.name.replace(/</g, '&lt;') + '</span><span style="color:#8e8e93">&#8250;</span>';
        row.onclick = () => loadDirs(d.path);
        browserList.appendChild(row);
      }}
    }}
  }}

  browseBtn.onclick = () => {{
    const open = folderBrowser.style.display === 'block';
    folderBrowser.style.display = open ? 'none' : 'block';
    if (!open) loadDirs(selectedDestPath || '');
  }};
  upDirBtn.onclick = () => {{ if (browseParentPath) loadDirs(browseParentPath); }};
  selectCurDirBtn.onclick = () => {{
    if (browseCurPath) {{
      setDestination(browseCurPath, browseCurPath.split('/').filter(Boolean).pop() || browseCurPath);
      folderBrowser.style.display = 'none';
    }}
  }};
  createFolderBtn.onclick = async () => {{
    const name = newFolderInput.value.trim();
    if (!name || !browseCurPath) return;
    const headers = Object.assign({{ 'Content-Type': 'application/json' }}, pinHeaders());
    const res = await fetch('/{token}/mkdir', {{
      method: 'POST',
      headers,
      body: JSON.stringify({{ parent: browseCurPath, name }})
    }});
    if (res.ok) {{
      const created = await res.json();
      newFolderInput.value = '';
      setDestination(created.path, created.name);
      loadDirs(created.path);
    }}
  }};
  loadDirs('');

  document.getElementById('pickBtn').onclick = (e) => {{ e.stopPropagation(); input.click(); }};
  document.getElementById('pickFolderBtn').onclick = (e) => {{ e.stopPropagation(); folderInput.click(); }};
  drop.onclick = (e) => {{ if (e.target.id !== 'pickBtn' && e.target.id !== 'pickFolderBtn') input.click(); }};
  drop.ondragover = (e) => {{ e.preventDefault(); drop.classList.add('over'); }};
  drop.ondragleave = () => drop.classList.remove('over');
  drop.ondrop = async (e) => {{
    e.preventDefault();
    drop.classList.remove('over');
    const items = e.dataTransfer.items;
    if (items && items.length && items[0].webkitGetAsEntry) {{
      const collected = [];
      async function walkEntry(entry, prefix) {{
        if (!entry) return;
        if (entry.isFile) {{
          await new Promise((res) => entry.file((f) => {{
            collected.push({{ file: f, relPath: prefix ? prefix + '/' + f.name : f.name }});
            res();
          }}, () => res()));
        }} else if (entry.isDirectory) {{
          const reader = entry.createReader();
          const dirPrefix = prefix ? prefix + '/' + entry.name : entry.name;
          let batch = [];
          do {{
            batch = await new Promise((res) => reader.readEntries(res, () => res([])));
            for (const child of batch) await walkEntry(child, dirPrefix);
          }} while (batch.length > 0);
        }}
      }}
      for (const it of items) {{
        const entry = it.webkitGetAsEntry();
        if (entry) await walkEntry(entry, '');
      }}
      if (collected.length) {{
        uploadEntries(collected);
        return;
      }}
    }}
    uploadFiles(e.dataTransfer.files);
  }};
  input.onchange = () => uploadFiles(input.files);
  folderInput.onchange = () => uploadFiles(folderInput.files);

  function uploadFiles(fileList) {{
    if (!fileList || !fileList.length) return;
    const entries = Array.from(fileList).map((f) => ({{
      file: f,
      relPath: f.webkitRelativePath && f.webkitRelativePath.length ? f.webkitRelativePath : ''
    }}));
    uploadEntries(entries);
  }}

  async function uploadEntries(entries) {{
    if (!entries || !entries.length) return;
    pbar.style.display = 'block';
    pfill.style.width = '0%';
    const totalFiles = entries.length;
    const totalBytes = entries.reduce((sum, e) => sum + (e.file.size || 0), 0);
    const inFlightLoaded = new Array(totalFiles).fill(0);
    let doneFiles = 0;
    let failedFiles = 0;
    const t0 = performance.now();
    const hasFolder = entries.some((e) => e.relPath && e.relPath.includes('/'));

    function updateProgress(activeName) {{
      const loaded = inFlightLoaded.reduce((a, b) => a + b, 0);
      const pct = totalBytes > 0
        ? Math.min(100, Math.round((loaded / totalBytes) * 100))
        : Math.round((doneFiles / totalFiles) * 100);
      const secs = Math.max((performance.now() - t0) / 1000, 0.05);
      const mbps = (loaded / 1000000 / secs).toFixed(1);
      pfill.style.width = pct + '%';
      statusEl.textContent = 'Uploading ' + doneFiles + '/' + totalFiles + ' (' + pct + '% — ' + mbps + ' MB/s) ' + activeName;
    }}

    let nextIdx = 0;
    const CONCURRENCY = hasFolder ? 4 : 2;

    async function worker() {{
      while (nextIdx < totalFiles) {{
        const idx = nextIdx++;
        const {{ file, relPath }} = entries[idx];
        await new Promise((resolve) => {{
          const xhr = new XMLHttpRequest();
          const pinInput = document.getElementById('pinInput');
          const pinParam = pinInput && pinInput.value.trim() ? '&pin=' + encodeURIComponent(pinInput.value.trim()) : '';
          const destParam = selectedDestPath ? '&dest=' + encodeURIComponent(selectedDestPath) : '';
          const orgParam = !relPath && organizeChk && organizeChk.checked ? '&organize=1' : '';
          const relParam = relPath ? '&relpath=' + encodeURIComponent(relPath) : '';
          const url = '/{token}/upload-raw?name=' + encodeURIComponent(file.name) + relParam + destParam + orgParam + pinParam;
          xhr.open('PUT', url);
          if (pinInput && pinInput.value.trim()) xhr.setRequestHeader('X-FastFS-Pin', pinInput.value.trim());
          xhr.upload.onprogress = (ev) => {{
            if (ev.lengthComputable) {{
              inFlightLoaded[idx] = ev.loaded;
              updateProgress(relPath || file.name);
            }}
          }};
          xhr.onload = () => {{
            if (xhr.status >= 200 && xhr.status < 300) {{
              inFlightLoaded[idx] = file.size || 0;
              doneFiles++;
              updateProgress(relPath || file.name);
            }} else {{
              failedFiles++;
            }}
            resolve();
          }};
          xhr.onerror = () => {{
            failedFiles++;
            resolve();
          }};
          xhr.send(file);
        }});
      }}
    }}

    const workers = [];
    for (let i = 0; i < Math.min(CONCURRENCY, totalFiles); i++) workers.push(worker());
    await Promise.all(workers);

    if (failedFiles === 0) {{
      pfill.style.width = '100%';
      const kind = hasFolder ? 'folder (' + totalFiles + ' files)' : totalFiles + ' file(s)';
      statusEl.textContent = 'Uploaded ' + kind + ' to ' + selectedDestLabel + '!';
    }} else {{
      statusEl.textContent = 'Uploaded ' + doneFiles + '/' + totalFiles + ' (' + failedFiles + ' failed).';
    }}
    input.value = '';
    folderInput.value = '';
  }}
</script>
</body>
</html>"#
    )
}

async fn handle_index(
    AxumPath(token): AxumPath<String>,
    State(state): State<Arc<WebDropState>>,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    Html(render_mobile_page(&state)).into_response()
}

#[derive(Serialize)]
struct UploadedFileSummary {
    file_name: String,
    bytes_written: u64,
}

#[derive(Serialize)]
struct UploadResponse {
    uploaded: Vec<UploadedFileSummary>,
}

#[derive(Deserialize)]
struct RawUploadQuery {
    name: Option<String>,
    relpath: Option<String>,
    dest: Option<String>,
    organize: Option<String>,
    pin: Option<String>,
}

/// High-speed raw binary streaming upload (`PUT /{token}/upload-raw?name=...&relpath=...&dest=...`).
///
/// Bypasses `multipart/form-data` boundary scanning completely and buffers writes
/// into a 1 MiB `BufWriter<TokioFile>` to eliminate per-chunk `spawn_blocking` stalls.
/// When `relpath` is provided (folder upload), nested subdirectories are created safely inside `dest`.
async fn handle_upload_raw(
    AxumPath(token): AxumPath<String>,
    Query(query): Query<RawUploadQuery>,
    headers: HeaderMap,
    State(state): State<Arc<WebDropState>>,
    body: Body,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !check_pin(&state, &headers, query.pin.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "invalid PIN").into_response();
    }

    let Some(base_dir) = resolve_safe_folder(&state, query.dest.as_deref()) else {
        return (StatusCode::FORBIDDEN, "invalid destination folder").into_response();
    };

    let (target_dir, clean_name, display_prefix) = if let Some(ref rel_raw) = query.relpath
        && !rel_raw.trim().is_empty()
    {
        let Some((rel_parent, file_name)) = sanitize_relative_path(rel_raw) else {
            return (StatusCode::FORBIDDEN, "invalid relative folder path").into_response();
        };
        let prefix = if rel_parent.as_os_str().is_empty() {
            None
        } else {
            Some(rel_parent.to_string_lossy().replace('\\', "/"))
        };
        (base_dir.join(rel_parent), file_name, prefix)
    } else {
        let raw_name = query.name.unwrap_or_else(|| "upload.bin".to_string());
        let clean = sanitize_upload_filename(&raw_name);
        let organize = matches!(query.organize.as_deref(), Some("1" | "true" | "yes"));
        let dir = if organize {
            base_dir.join(categorize_filename(&clean))
        } else {
            base_dir
        };
        (dir, clean, None)
    };

    if let Err(e) = fs::create_dir_all(&target_dir) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let (dest_path, final_name) = deduplicate_save_path(&target_dir, &clean_name);
    let reported_name = match display_prefix {
        Some(p) => format!("{p}/{final_name}"),
        None => final_name.clone(),
    };

    let file = match TokioFile::create(&dest_path).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let mut writer = BufWriter::with_capacity(1024 * 1024, file);

    let mut body = body;
    let mut bytes_written = 0u64;
    while let Some(chunk_res) = next_body_chunk(&mut body).await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        };
        if chunk.is_empty() {
            continue;
        }
        if let Err(e) = writer.write_all(&chunk).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        bytes_written += chunk.len() as u64;
    }

    if let Err(e) = writer.flush().await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let _ = state.event_tx.send(WebDropEvent::FileUploaded {
        file_name: reported_name.clone(),
        saved_path: dest_path,
        bytes_written,
    });

    Json(UploadResponse {
        uploaded: vec![UploadedFileSummary {
            file_name: reported_name,
            bytes_written,
        }],
    })
    .into_response()
}

async fn next_body_chunk(
    body: &mut Body,
) -> Option<std::result::Result<axum::body::Bytes, axum::Error>> {
    std::future::poll_fn(|cx| {
        let pinned = std::pin::Pin::new(&mut *body);
        axum::body::HttpBody::poll_frame(pinned, cx)
            .map(|opt| opt.map(|res| res.map(|frame| frame.into_data().unwrap_or_default())))
    })
    .await
}

#[derive(Deserialize)]
struct UploadQuery {
    dest: Option<String>,
    organize: Option<String>,
    pin: Option<String>,
}

async fn handle_upload(
    AxumPath(token): AxumPath<String>,
    Query(query): Query<UploadQuery>,
    headers: HeaderMap,
    State(state): State<Arc<WebDropState>>,
    mut multipart: Multipart,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !check_pin(&state, &headers, query.pin.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "invalid PIN").into_response();
    }
    let Some(base_dir) = resolve_safe_folder(&state, query.dest.as_deref()) else {
        return (StatusCode::FORBIDDEN, "invalid destination folder").into_response();
    };
    let organize = matches!(query.organize.as_deref(), Some("1" | "true" | "yes"));
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let mut uploaded = Vec::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let raw_name = field.file_name().unwrap_or("upload.bin").to_string();
        let clean_name = sanitize_upload_filename(&raw_name);
        let target_dir = if organize {
            let sub = base_dir.join(categorize_filename(&clean_name));
            if let Err(e) = fs::create_dir_all(&sub) {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
            sub
        } else {
            base_dir.clone()
        };
        let (dest_path, final_name) = deduplicate_save_path(&target_dir, &clean_name);

        let file = match TokioFile::create(&dest_path).await {
            Ok(f) => f,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        };
        let mut writer = BufWriter::with_capacity(1024 * 1024, file);

        let mut bytes_written = 0u64;
        while let Ok(Some(chunk)) = field.chunk().await {
            if let Err(e) = writer.write_all(&chunk).await {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
            bytes_written += chunk.len() as u64;
        }
        if let Err(e) = writer.flush().await {
            return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }

        let _ = state.event_tx.send(WebDropEvent::FileUploaded {
            file_name: final_name.clone(),
            saved_path: dest_path,
            bytes_written,
        });
        uploaded.push(UploadedFileSummary {
            file_name: final_name,
            bytes_written,
        });
    }

    Json(UploadResponse { uploaded }).into_response()
}

#[derive(Deserialize)]
struct PinQuery {
    pin: Option<String>,
}

#[derive(Deserialize)]
struct DirListQuery {
    path: Option<String>,
    pin: Option<String>,
}

async fn handle_list_dirs(
    AxumPath(token): AxumPath<String>,
    Query(query): Query<DirListQuery>,
    headers: HeaderMap,
    State(state): State<Arc<WebDropState>>,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !check_pin(&state, &headers, query.pin.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "invalid PIN").into_response();
    }

    let current = match query.path.as_deref().map(str::trim) {
        Some(p) if !p.is_empty() => match resolve_safe_folder(&state, Some(p)) {
            Some(valid) => valid,
            None => return (StatusCode::FORBIDDEN, "folder outside allowed root").into_response(),
        },
        _ => state.browse_root.clone(),
    };

    let parent = if current == state.browse_root {
        None
    } else {
        current
            .parent()
            .filter(|p| p.starts_with(&state.browse_root))
            .map(|p| p.to_string_lossy().into_owned())
    };

    let mut dirs = Vec::new();
    if let Ok(entries) = fs::read_dir(&current) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                dirs.push(DirEntryInfo {
                    name,
                    path: path.to_string_lossy().into_owned(),
                });
            }
        }
    }
    dirs.sort_by_key(|d| d.name.to_ascii_lowercase());

    Json(DirListResponse {
        current: current.to_string_lossy().into_owned(),
        parent,
        root: state.browse_root.to_string_lossy().into_owned(),
        presets: build_destination_presets(&state),
        dirs,
    })
    .into_response()
}

#[derive(Deserialize)]
struct MkdirPayload {
    parent: String,
    name: String,
}

async fn handle_mkdir(
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
    State(state): State<Arc<WebDropState>>,
    Json(payload): Json<MkdirPayload>,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !check_pin(&state, &headers, None) {
        return (StatusCode::UNAUTHORIZED, "invalid PIN").into_response();
    }
    let Some(parent) = resolve_safe_folder(&state, Some(&payload.parent)) else {
        return (StatusCode::FORBIDDEN, "invalid parent folder").into_response();
    };
    let clean_name = payload.name.trim();
    if clean_name.is_empty()
        || clean_name == "."
        || clean_name == ".."
        || clean_name.contains(['/', '\\', '\0'])
        || clean_name.chars().any(char::is_control)
    {
        return (StatusCode::BAD_REQUEST, "invalid folder name").into_response();
    }
    let target = parent.join(clean_name);
    if let Err(e) = fs::create_dir_all(&target) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let canon = fs::canonicalize(&target).unwrap_or(target);
    Json(DirEntryInfo {
        name: clean_name.to_string(),
        path: canon.to_string_lossy().into_owned(),
    })
    .into_response()
}

async fn handle_download(
    AxumPath((token, idx)): AxumPath<(String, usize)>,
    Query(query): Query<PinQuery>,
    headers: HeaderMap,
    State(state): State<Arc<WebDropState>>,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !check_pin(&state, &headers, query.pin.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "invalid PIN").into_response();
    }

    let entry = {
        let Ok(guard) = state.shared_items.read() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        guard.get(idx).cloned()
    };

    let Some(entry) = entry else {
        return StatusCode::NOT_FOUND.into_response();
    };

    if !entry.is_dir {
        let file = match TokioFile::open(&entry.path).await {
            Ok(f) => f,
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        };
        let size = file
            .metadata()
            .await
            .map(|m| m.len())
            .unwrap_or(entry.size_bytes);
        let stream = ReaderStream::new(file);

        let _ = state.event_tx.send(WebDropEvent::FileDownloaded {
            item_name: entry.name.clone(),
            bytes_sent: size,
        });

        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        if let Ok(len_val) = HeaderValue::from_str(&size.to_string()) {
            headers.insert(header::CONTENT_LENGTH, len_val);
        }
        let disp = format!("attachment; filename=\"{}\"", entry.name.replace('"', "_"));
        if let Ok(disp_val) = HeaderValue::from_str(&disp) {
            headers.insert(header::CONTENT_DISPOSITION, disp_val);
        }
        return (headers, Body::from_stream(stream)).into_response();
    }

    // Directory download: pack into an unlinked temp file as a store-only `.zip`
    // (native 1-tap extract on iOS Files & Android, zero RAM buffering, exact Content-Length).
    let dir_path = entry.path.clone();
    let dir_name = entry.name.clone();
    let event_tx = state.event_tx.clone();

    let zip_res = tokio::task::spawn_blocking(move || -> io::Result<(StdFile, u64)> {
        use std::io::Seek as _;

        let tmp_file = tempfile::tempfile()?;
        let mut zip_writer = ZipWriter::new(tmp_file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

        if let Ok(scan) = scan_directory(&dir_path, &ScanOptions::default()) {
            for item in scan.entries {
                if item.is_symlink {
                    continue;
                }
                let Ok(rel) = item.path.strip_prefix(&dir_path) else {
                    continue;
                };
                let archive_rel = PathBuf::from(&dir_name)
                    .join(rel)
                    .to_string_lossy()
                    .replace('\\', "/");

                if item.is_dir {
                    let _ = zip_writer.add_directory(format!("{archive_rel}/"), opts);
                } else if let Ok(mut f) = StdFile::open(&item.path)
                    && zip_writer.start_file(&archive_rel, opts).is_ok()
                {
                    let _ = io::copy(&mut f, &mut zip_writer);
                }
            }
        }
        let mut out_file = zip_writer.finish().map_err(io::Error::other)?;
        let total_size = out_file.stream_position()?;
        out_file.seek(io::SeekFrom::Start(0))?;
        let _ = event_tx.send(WebDropEvent::FileDownloaded {
            item_name: format!("{dir_name}.zip"),
            bytes_sent: total_size,
        });
        Ok((out_file, total_size))
    })
    .await;

    let (std_file, total_size) = match zip_res {
        Ok(Ok(res)) => res,
        _ => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    let async_file = TokioFile::from_std(std_file);
    let stream = ReaderStream::new(async_file);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    if let Ok(len_val) = HeaderValue::from_str(&total_size.to_string()) {
        headers.insert(header::CONTENT_LENGTH, len_val);
    }
    let disp = format!(
        "attachment; filename=\"{}.zip\"",
        entry.name.replace('"', "_")
    );
    if let Ok(disp_val) = HeaderValue::from_str(&disp) {
        headers.insert(header::CONTENT_DISPOSITION, disp_val);
    }
    (headers, Body::from_stream(stream)).into_response()
}

#[derive(Deserialize)]
struct TextSharePayload {
    text: String,
}

async fn handle_post_text(
    AxumPath(token): AxumPath<String>,
    State(state): State<Arc<WebDropState>>,
    headers: HeaderMap,
    Json(payload): Json<TextSharePayload>,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !check_pin(&state, &headers, None) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let text = payload.text.trim().to_string();
    if text.is_empty() || text.len() > 64 * 1024 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let _ = state.event_tx.send(WebDropEvent::TextReceived { text });
    StatusCode::OK.into_response()
}

async fn handle_get_text(
    AxumPath(token): AxumPath<String>,
    State(state): State<Arc<WebDropState>>,
) -> Response {
    if token != state.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    let text = state.shared_text.read().ok().and_then(|g| g.clone());
    Json(serde_json::json!({ "text": text })).into_response()
}

/// Starts an embedded Axum HTTP + QR Web Drop server (no PIN).
pub async fn start_web_drop(
    bind_ip: IpAddr,
    port: u16,
    device_name: String,
    save_dir: PathBuf,
    initial_shared_paths: Vec<PathBuf>,
) -> Result<WebDropHandle> {
    start_web_drop_with_pin(
        bind_ip,
        port,
        device_name,
        save_dir,
        initial_shared_paths,
        false,
    )
    .await
}

/// Starts an embedded Axum HTTP + QR Web Drop server with optional 4-digit PIN protection.
///
/// If `bind_ip` is unspecified (`0.0.0.0` / `::`), the advertised QR URL automatically
/// resolves the host's best private LAN IPv4 address via [`detect_local_ips`].
pub async fn start_web_drop_with_pin(
    bind_ip: IpAddr,
    port: u16,
    device_name: String,
    save_dir: PathBuf,
    initial_shared_paths: Vec<PathBuf>,
    require_pin: bool,
) -> Result<WebDropHandle> {
    fs::create_dir_all(&save_dir)?;

    let bind_addr = SocketAddr::new(bind_ip, port);
    let listener = TcpListener::bind(bind_addr).await?;
    let actual_port = listener.local_addr()?.port();

    let display_ip = if bind_ip.is_unspecified() {
        select_best_ip(&detect_local_ips())
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "127.0.0.1".to_string())
    } else {
        bind_ip.to_string()
    };

    let token = generate_session_token();
    let pin = if require_pin {
        Some(generate_pin_code())
    } else {
        None
    };
    let url = format!("http://{display_ip}:{actual_port}/{token}");
    let qr_svg = generate_qr_svg(&url)?;

    let browse_root = compute_browse_root(&save_dir);
    let canon_save_dir = fs::canonicalize(&save_dir).unwrap_or(save_dir);
    let (event_tx, _) = broadcast::channel::<WebDropEvent>(64);
    let state = Arc::new(WebDropState {
        token,
        pin,
        device_name,
        save_dir: canon_save_dir,
        browse_root,
        current_dir: RwLock::new(None),
        shared_items: RwLock::new(build_shared_entries(&initial_shared_paths)),
        shared_text: RwLock::new(None),
        event_tx,
    });

    let router = Router::new()
        .route("/{token}", get(handle_index))
        .route("/{token}/dirs", get(handle_list_dirs))
        .route("/{token}/mkdir", post(handle_mkdir))
        .route("/{token}/upload", post(handle_upload))
        .route("/{token}/upload-raw", put(handle_upload_raw))
        .route("/{token}/download/{idx}", get(handle_download))
        .route("/{token}/text", get(handle_get_text).post(handle_post_text))
        .layer(DefaultBodyLimit::disable())
        .with_state(Arc::clone(&state));

    let shutdown_notify = Arc::new(Notify::new());
    let notify_bg = Arc::clone(&shutdown_notify);

    tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            notify_bg.notified().await;
        });
        if let Err(e) = server.await {
            warn!("web_drop server exited with error: {e}");
        }
    });

    debug!(url = %url, port = actual_port, "QR Web Drop server started");
    Ok(WebDropHandle {
        url,
        qr_svg,
        port: actual_port,
        state,
        shutdown_notify,
    })
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    async fn raw_http_request(port: u16, req_bytes: &[u8]) -> (u16, Vec<u8>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect to web_drop");
        stream.write_all(req_bytes).await.expect("write request");
        stream.flush().await.expect("flush request");

        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.expect("read response");

        let header_end = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header separator");
        let header_str = String::from_utf8_lossy(&resp[..header_end]);
        let status_code = header_str
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .expect("parse HTTP status");

        // Handle chunked transfer encoding if present.
        let body_raw = &resp[header_end + 4..];
        let body = if header_str
            .to_lowercase()
            .contains("transfer-encoding: chunked")
        {
            decode_chunked(body_raw)
        } else {
            body_raw.to_vec()
        };
        (status_code, body)
    }

    fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
            let size_str = String::from_utf8_lossy(&data[..pos]);
            let size = usize::from_str_radix(size_str.trim(), 16).unwrap_or(0);
            data = &data[pos + 2..];
            if size == 0 || data.len() < size {
                break;
            }
            out.extend_from_slice(&data[..size]);
            data = &data[size..];
            if data.starts_with(b"\r\n") {
                data = &data[2..];
            }
        }
        out
    }

    #[tokio::test]
    async fn web_drop_index_token_auth_and_qr_svg_work() {
        let save_tmp = TempDir::new().expect("save dir");
        let handle = start_web_drop(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            "Huzaifa-Linux".to_string(),
            save_tmp.path().to_path_buf(),
            vec![],
        )
        .await
        .expect("start web_drop");

        let info = handle.info();
        assert!(
            info.qr_svg.starts_with("<svg"),
            "qr_svg must start with <svg"
        );
        assert!(info.url.contains(&info.token));

        // Valid token -> 200 OK with device name
        let req_ok = format!(
            "GET /{} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            info.token
        );
        let (status_ok, body_ok) = raw_http_request(info.port, req_ok.as_bytes()).await;
        assert_eq!(status_ok, 200);
        let html = String::from_utf8_lossy(&body_ok);
        assert!(html.contains("Huzaifa-Linux"));

        // Invalid token -> 404 Not Found
        let req_bad =
            "GET /wrong-token-123 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
        let (status_bad, _) = raw_http_request(info.port, req_bad.as_bytes()).await;
        assert_eq!(status_bad, 404);

        handle.shutdown();
    }

    #[tokio::test]
    async fn web_drop_upload_streams_deduplicates_and_sanitizes_traversal() {
        let save_tmp = TempDir::new().expect("save dir");
        let handle = start_web_drop(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            "UploadHost".to_string(),
            save_tmp.path().to_path_buf(),
            vec![],
        )
        .await
        .expect("start web_drop");
        let info = handle.info();

        let make_multipart = |filename: &str, content: &str| {
            let boundary = "----FastFSBoundary77";
            let body = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n{content}\r\n--{boundary}--\r\n"
            );
            format!(
                "POST /{}/upload HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                info.token,
                body.len()
            )
        };

        // 1. Upload `report.txt` twice -> deduplicates to `report (1).txt`
        let (s1, _) =
            raw_http_request(info.port, make_multipart("report.txt", "first").as_bytes()).await;
        assert_eq!(s1, 200);
        let (s2, _) =
            raw_http_request(info.port, make_multipart("report.txt", "second").as_bytes()).await;
        assert_eq!(s2, 200);

        assert_eq!(
            fs::read_to_string(save_tmp.path().join("report.txt")).unwrap(),
            "first"
        );
        assert_eq!(
            fs::read_to_string(save_tmp.path().join("report (1).txt")).unwrap(),
            "second"
        );

        // 2. Malicious traversal filename `../../evil.txt` -> sanitized strictly into `save_dir/evil.txt`
        let (s3, _) = raw_http_request(
            info.port,
            make_multipart("../../evil.txt", "safe-now").as_bytes(),
        )
        .await;
        assert_eq!(s3, 200);
        assert_eq!(
            fs::read_to_string(save_tmp.path().join("evil.txt")).unwrap(),
            "safe-now"
        );
        assert!(!save_tmp.path().parent().unwrap().join("evil.txt").exists());

        handle.shutdown();
    }

    #[tokio::test]
    async fn web_drop_downloads_single_file_and_directory_tar_stream() {
        let share_tmp = TempDir::new().expect("share dir");
        let save_tmp = TempDir::new().expect("save dir");

        let single_file = share_tmp.path().join("notes.txt");
        fs::write(&single_file, b"hello-mobile-browser-12345").expect("write notes");

        let folder = share_tmp.path().join("photos");
        fs::create_dir_all(folder.join("trip")).expect("create folder");
        fs::write(folder.join("trip/pic1.txt"), b"img-data-1").expect("write pic1");

        let handle = start_web_drop(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            "DownloadHost".to_string(),
            save_tmp.path().to_path_buf(),
            vec![single_file, folder],
        )
        .await
        .expect("start web_drop");
        let info = handle.info();
        assert_eq!(info.shared_items.len(), 2);

        // Download index 0 (single file)
        let req0 = format!(
            "GET /{}/download/0 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            info.token
        );
        let (s0, body0) = raw_http_request(info.port, req0.as_bytes()).await;
        assert_eq!(s0, 200);
        assert_eq!(body0, b"hello-mobile-browser-12345");

        // Download index 1 (directory streamed as `.zip`)
        let req1 = format!(
            "GET /{}/download/1 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            info.token
        );
        let (s1, body1) = raw_http_request(info.port, req1.as_bytes()).await;
        assert_eq!(s1, 200);

        let mut archive = zip::ZipArchive::new(io::Cursor::new(body1)).expect("valid zip archive");
        let mut entry = archive
            .by_name("photos/trip/pic1.txt")
            .expect("photos/trip/pic1.txt inside streamed zip");
        let mut content = Vec::new();
        io::Read::read_to_end(&mut entry, &mut content).expect("read zip entry");
        assert_eq!(content, b"img-data-1");

        handle.shutdown();
    }

    #[tokio::test]
    async fn web_drop_custom_destination_mkdir_organize_and_traversal_block() {
        let save_tmp = TempDir::new().expect("save dir");
        let existing_sub = save_tmp.path().join("Projects");
        fs::create_dir_all(&existing_sub).expect("create Projects");

        let handle = start_web_drop(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            "DestHost".to_string(),
            save_tmp.path().to_path_buf(),
            vec![],
        )
        .await
        .expect("start web_drop");
        let info = handle.info();

        // 1. List dirs -> contains "Projects"
        let req_dirs = format!(
            "GET /{}/dirs HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            info.token
        );
        let (s_dirs, b_dirs) = raw_http_request(info.port, req_dirs.as_bytes()).await;
        assert_eq!(s_dirs, 200);
        let dirs_json: serde_json::Value = serde_json::from_slice(&b_dirs).expect("dirs json");
        let dir_names: Vec<&str> = dirs_json["dirs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["name"].as_str())
            .collect();
        assert!(dir_names.contains(&"Projects"));

        // 2. Create a new folder via POST /{token}/mkdir
        let mkdir_body = serde_json::json!({
            "parent": existing_sub.to_string_lossy(),
            "name": "MobileUploads"
        })
        .to_string();
        let req_mkdir = format!(
            "POST /{}/mkdir HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{mkdir_body}",
            info.token,
            mkdir_body.len()
        );
        let (s_mk, _) = raw_http_request(info.port, req_mkdir.as_bytes()).await;
        assert_eq!(s_mk, 200);
        let created_dir = existing_sub.join("MobileUploads");
        assert!(created_dir.is_dir());

        // 3. Upload raw file into created_dir with organize=1 -> saved in MobileUploads/Images/shot.jpg
        let payload = b"jpeg-bytes-here";
        let dest_rel = "Projects/MobileUploads";
        let req_put = format!(
            "PUT /{}/upload-raw?name=shot.jpg&dest={dest_rel}&organize=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            info.token,
            payload.len()
        );
        let mut full_put = req_put.into_bytes();
        full_put.extend_from_slice(payload);
        let (s_put, _) = raw_http_request(info.port, &full_put).await;
        assert_eq!(s_put, 200);
        assert_eq!(
            fs::read(created_dir.join("Images/shot.jpg")).expect("organized image"),
            payload
        );

        // 4. Traversal destination attempt (`../`) must be rejected with 403 Forbidden
        let req_escape = format!(
            "PUT /{}/upload-raw?name=hack.txt&dest=../../tmp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 4\r\nConnection: close\r\n\r\nevil",
            info.token
        );
        let (s_esc, _) = raw_http_request(info.port, req_escape.as_bytes()).await;
        assert_eq!(s_esc, 403);

        // 5. Folder upload with nested `relpath` preserves full directory hierarchy
        let code_bytes = b"fn main() {}";
        let req_folder = format!(
            "PUT /{}/upload-raw?name=main.rs&relpath=MyApp%2Fsrc%2Fmain.rs&dest={dest_rel} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            info.token,
            code_bytes.len()
        );
        let mut full_folder = req_folder.into_bytes();
        full_folder.extend_from_slice(code_bytes);
        let (s_fld, _) = raw_http_request(info.port, &full_folder).await;
        assert_eq!(s_fld, 200);
        assert_eq!(
            fs::read(created_dir.join("MyApp/src/main.rs")).expect("nested folder upload"),
            code_bytes
        );

        // 6. Malicious `relpath` with `..` is rejected with 403 Forbidden
        let req_bad_rel = format!(
            "PUT /{}/upload-raw?name=passwd&relpath=..%2F..%2Fetc%2Fpasswd HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad",
            info.token
        );
        let (s_bad_rel, _) = raw_http_request(info.port, req_bad_rel.as_bytes()).await;
        assert_eq!(s_bad_rel, 403);

        handle.shutdown();
    }
}
