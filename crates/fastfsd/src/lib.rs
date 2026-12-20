//! `fastfsd` — All-in-one Ubuntu + Pixel 9 (Android) Ecosystem Continuity Daemon.
//!
//! Runs silently in the background (`systemd --user`) at ~6–8 MiB RSS, providing:
//! - Encrypted QUIC AirDrop receiver & mDNS LAN discovery
//! - Authenticated Ecosystem Continuity Hub (Universal Clipboard, 2FA OTP auto-copy,
//!   URL Handoff, Notification Mirroring, Call Auto-Pause via MPRIS, Remote Media/Lock)
//! - Pixel 9 ADB Bridge (`adb.rs`) for Screen Mirroring, Screenshot→Clipboard, Camera Sync,
//!   Wireless ADB, APK install, and wireless `/sdcard` browsing.

pub mod adb;
pub mod bluetooth;
pub mod ubuntu;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post, put};
use core_net::{
    DEFAULT_ECOSYSTEM_PORT, DeviceTelemetry, EcosystemMessage, PairedDevice, PairingBundle,
    create_pairing_bundle, detect_local_ips, extract_otp_code, load_paired_devices, now_unix_secs,
    save_paired_devices, select_best_ip, verify_payload_hmac,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::fs::File as TokioFile;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_util::io::ReaderStream;
use tracing::{info, warn};

/// Default path for the persistent device trust store (`~/.config/fastfs/paired_devices.json`).
#[must_use]
pub fn default_trust_store_path() -> PathBuf {
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("fastfs")
        .join("paired_devices.json")
}

/// Maps a filename to its clean auto-organized category subfolder (`Images`, `Videos`, `Audio`, `Documents`, `Archives`, `Other`).
#[must_use]
pub fn categorize_filename(file_name: &str) -> &'static str {
    let ext = PathBuf::from(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "heic" | "heif" | "svg" | "bmp" | "avif"
        | "ico" | "tif" | "tiff" => "Images",
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "3gp" => "Videos",
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => "Audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "rtf"
        | "odt" | "epub" => "Documents",
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "deb" | "apk"
        | "iso" => "Archives",
        _ => "Other",
    }
}

/// Queued file pushed from Ubuntu FastFS Desktop for Pixel 9 to download automatically.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutgoingPixelItem {
    pub id: u64,
    pub path: String,
    pub name: String,
    pub category: String,
    pub size_bytes: u64,
}

/// Live status payload returned by `GET /health`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonHealth {
    pub status: String,
    pub host_name: String,
    pub host_ip: String,
    pub ecosystem_port: u16,
    pub paired_count: usize,
    pub bt_connected: bool,
    pub latest_telemetry: Option<DeviceTelemetry>,
}

struct HubState {
    host_name: String,
    host_ip: String,
    ecosystem_port: u16,
    trust_store_path: PathBuf,
    paired_devices: RwLock<Vec<PairedDevice>>,
    bt_connected: Arc<std::sync::atomic::AtomicBool>,
    latest_telemetry: RwLock<Option<DeviceTelemetry>>,
    outgoing_queue: RwLock<Vec<OutgoingPixelItem>>,
    next_outgoing_id: std::sync::atomic::AtomicU64,
}

/// Running handle for the Ecosystem Continuity Hub HTTP server.
pub struct EcosystemHubHandle {
    pub port: u16,
    pub host_ip: String,
    state: Arc<HubState>,
    shutdown_notify: Arc<Notify>,
}

impl EcosystemHubHandle {
    /// Generates a new one-time QR pairing bundle and registers its pending secret in the trust store.
    pub fn create_and_register_pairing(&self, quic_port: u16) -> anyhow::Result<PairingBundle> {
        let bundle = create_pairing_bundle(
            self.state.host_name.clone(),
            self.state.host_ip.clone(),
            self.port,
            quic_port,
        )?;
        let dev = PairedDevice {
            device_id: bundle.device_id.clone(),
            device_name: "Pixel 9".to_string(),
            os_type: "android".to_string(),
            shared_secret_hex: bundle.shared_secret_hex.clone(),
            paired_unix_secs: now_unix_secs(),
        };
        if let Ok(mut guard) = self.state.paired_devices.write() {
            guard.retain(|d| d.device_id != dev.device_id);
            guard.push(dev);
            let _ = save_paired_devices(&self.state.trust_store_path, &guard);
        }
        Ok(bundle)
    }

    pub fn bt_connected_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::clone(&self.state.bt_connected)
    }

    pub fn shutdown(&self) {
        self.shutdown_notify.notify_waiters();
    }
}

impl Drop for EcosystemHubHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Deserialize)]
struct PairQuery {
    id: Option<String>,
    secret: Option<String>,
}

async fn handle_health(State(state): State<Arc<HubState>>) -> Json<DaemonHealth> {
    let paired_count = state.paired_devices.read().map(|g| g.len()).unwrap_or(0);
    let bt_connected = state
        .bt_connected
        .load(std::sync::atomic::Ordering::Relaxed);
    let latest_telemetry = state.latest_telemetry.read().ok().and_then(|g| g.clone());
    Json(DaemonHealth {
        status: "ok".to_string(),
        host_name: state.host_name.clone(),
        host_ip: state.host_ip.clone(),
        ecosystem_port: state.ecosystem_port,
        paired_count,
        bt_connected,
        latest_telemetry,
    })
}

async fn handle_pair_page(
    State(state): State<Arc<HubState>>,
    Query(q): Query<PairQuery>,
) -> Html<String> {
    let dev_id = q.id.unwrap_or_default();
    let secret = q.secret.unwrap_or_default();
    let host = &state.host_name;

    Html(format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1" />
<title>FastFS Continuity — {host}</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:0; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; background:#1c1c1e; color:#ececee; padding:16px; }}
  .wrap {{ max-width:520px; margin:0 auto; display:flex; flex-direction:column; gap:12px; }}
  .card {{ background:#252528; border:1px solid #333338; border-radius:10px; padding:14px; }}
  h1 {{ margin:0; font-size:16px; }}
  h2 {{ margin:0 0 8px 0; font-size:12px; color:#a1a1aa; text-transform:uppercase; letter-spacing:0.5px; }}
  textarea, input {{ width:100%; padding:9px 10px; border-radius:8px; background:#1e1e21; border:1px solid #3a3a40; color:#ececee; font-size:13px; }}
  .row {{ display:flex; gap:8px; margin-top:8px; flex-wrap:wrap; }}
  button {{ background:#2563eb; color:#fff; border:none; border-radius:6px; padding:8px 12px; font-size:12px; font-weight:500; cursor:pointer; }}
  button.sec {{ background:#323236; color:#e4e4e7; }}
  .status {{ font-size:12px; color:#93c5fd; margin-top:6px; min-height:16px; }}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>FastFS Pixel 9 ↔ {host}</h1>
    <div style="font-size:12px;color:#8e8e93;margin-top:4px">Authenticated Continuity Hub (HMAC-SHA256)</div>
  </div>
  <div class="card">
    <h2>Universal Clipboard</h2>
    <textarea id="clipBox" rows="2" placeholder="Paste text, link, or OTP to send to Ubuntu clipboard..."></textarea>
    <div class="row">
      <button onclick="sendClip()">Send to Ubuntu</button>
      <button class="sec" onclick="pullClip()">Pull Ubuntu Clipboard</button>
    </div>
    <div id="clipStatus" class="status"></div>
  </div>
  <div class="card">
    <h2>Browser Link Handoff</h2>
    <input id="urlBox" type="url" placeholder="https://..." />
    <div class="row"><button onclick="openUrl()">Open on Ubuntu</button></div>
  </div>
  <div class="card">
    <h2>Ubuntu Media & System Remote</h2>
    <div class="row">
      <button class="sec" onclick="media('prev')">Prev</button>
      <button onclick="media('play_pause')">Play / Pause</button>
      <button class="sec" onclick="media('next')">Next</button>
      <button class="sec" onclick="media('vol_down')">Vol -</button>
      <button class="sec" onclick="media('vol_up')">Vol +</button>
      <button class="sec" onclick="media('mute')">Mute</button>
    </div>
    <div class="row">
      <button class="sec" onclick="sys('ping')">Ping Ubuntu</button>
      <button class="sec" onclick="sys('lock_screen')">Lock Screen</button>
    </div>
  </div>
</div>
<script>
  const DEV_ID = {dev_id:?};
  const SECRET = {secret:?};
  async function hmacHex(secret, message) {{
    const enc = new TextEncoder();
    const key = await crypto.subtle.importKey('raw', enc.encode(secret), {{ name: 'HMAC', hash: 'SHA-256' }}, false, ['sign']);
    const sig = await crypto.subtle.sign('HMAC', key, enc.encode(message));
    return Array.from(new Uint8Array(sig)).map(b => b.toString(16).padStart(2, '0')).join('');
  }}
  async function postEvent(obj) {{
    const body = JSON.stringify(obj);
    const headers = {{ 'Content-Type': 'application/json', 'X-FastFS-Device': DEV_ID }};
    if (window.crypto && window.crypto.subtle) {{
      headers['X-FastFS-Sig'] = await hmacHex(SECRET, body);
    }} else {{
      headers['X-FastFS-Secret'] = SECRET;
    }}
    const res = await fetch('/api/event', {{
      method: 'POST',
      headers,
      body
    }});
    return res.ok;
  }}
  async function sendClip() {{
    const text = document.getElementById('clipBox').value.trim();
    if (!text) return;
    const ok = await postEvent({{ type: 'clipboard_sync', text, source_device: 'Pixel 9', is_otp: false }});
    document.getElementById('clipStatus').textContent = ok ? 'Copied to Ubuntu clipboard!' : 'Auth failed';
  }}
  async function pullClip() {{
    const res = await fetch('/api/clipboard', {{ headers: {{ 'X-FastFS-Device': DEV_ID, 'X-FastFS-Secret': SECRET }} }});
    if (!res.ok) return;
    const data = await res.json();
    if (data.text) {{
      document.getElementById('clipBox').value = data.text;
      navigator.clipboard?.writeText(data.text);
      document.getElementById('clipStatus').textContent = 'Pulled from Ubuntu!';
    }}
  }}
  async function openUrl() {{
    const url = document.getElementById('urlBox').value.trim();
    if (!url) return;
    await postEvent({{ type: 'open_url', url }});
    document.getElementById('urlBox').value = '';
  }}
  async function media(action) {{ await postEvent({{ type: 'media_control', action }}); }}
  async function sys(action) {{ await postEvent({{ type: 'system_control', action }}); }}
</script>
</body>
</html>"#
    ))
}

fn find_paired_secret(state: &HubState, device_id: &str) -> Option<String> {
    state
        .paired_devices
        .read()
        .ok()?
        .iter()
        .find(|d| d.device_id == device_id)
        .map(|d| d.shared_secret_hex.clone())
}

async fn handle_event(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(dev_id) = headers.get("x-fastfs-device").and_then(|v| v.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(secret) = find_paired_secret(&state, dev_id) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let authed = if let Some(sig) = headers.get("x-fastfs-sig").and_then(|v| v.to_str().ok()) {
        verify_payload_hmac(&secret, &body, sig)
    } else if let Some(raw_secret) = headers.get("x-fastfs-secret").and_then(|v| v.to_str().ok()) {
        raw_secret == secret
    } else {
        false
    };
    if !authed {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let Ok(msg) = serde_json::from_slice::<EcosystemMessage>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    match msg {
        EcosystemMessage::ClipboardSync {
            text,
            source_device,
            is_otp,
        } => {
            let _ = ubuntu::set_clipboard_text(&text);
            if is_otp {
                ubuntu::send_desktop_notification(
                    &format!("2FA OTP from {source_device}"),
                    &format!("Code {text} copied to clipboard"),
                );
            }
        }
        EcosystemMessage::Notification {
            app_name,
            title,
            body,
            otp_code,
        } => {
            ubuntu::send_desktop_notification(&format!("{app_name}: {title}"), &body);
            let detected = otp_code.or_else(|| extract_otp_code(&body));
            if let Some(code) = detected {
                let _ = ubuntu::set_clipboard_text(&code);
                ubuntu::send_desktop_notification(
                    "FastFS Auto-OTP",
                    &format!("Verification code {code} copied to clipboard"),
                );
            }
        }
        EcosystemMessage::CallState {
            state: call_st,
            caller,
        } => {
            if call_st == "ringing" {
                ubuntu::control_mpris_players("Pause");
                ubuntu::send_desktop_notification(
                    "Incoming Call on Pixel 9",
                    &format!("{caller} — Ubuntu media paused"),
                );
            }
        }
        EcosystemMessage::OpenUrl { url } => {
            let _ = ubuntu::open_url_in_browser(&url);
        }
        EcosystemMessage::MediaControl { action } => {
            ubuntu::control_audio(&action);
        }
        EcosystemMessage::SystemControl { action } => {
            ubuntu::control_system(&action);
        }
        EcosystemMessage::Telemetry(mut tel) => {
            tel.last_updated_unix_secs = now_unix_secs();
            if let Ok(mut guard) = state.latest_telemetry.write() {
                *guard = Some(tel);
            }
        }
    }

    StatusCode::OK.into_response()
}

async fn handle_get_clipboard(State(state): State<Arc<HubState>>, headers: HeaderMap) -> Response {
    let Some(dev_id) = headers.get("x-fastfs-device").and_then(|v| v.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(secret_hdr) = headers.get("x-fastfs-secret").and_then(|v| v.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(expected) = find_paired_secret(&state, dev_id) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if expected != secret_hdr {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let text = tokio::task::spawn_blocking(ubuntu::get_clipboard_text)
        .await
        .ok()
        .flatten();
    Json(serde_json::json!({ "text": text })).into_response()
}

async fn handle_create_pairing(State(state): State<Arc<HubState>>, headers: HeaderMap) -> Response {
    let host_hdr = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !(host_hdr.starts_with("127.0.0.1") || host_hdr.starts_with("localhost")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(bundle) = create_pairing_bundle(
        state.host_name.clone(),
        state.host_ip.clone(),
        state.ecosystem_port,
        45890,
    ) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let dev = PairedDevice {
        device_id: bundle.device_id.clone(),
        device_name: "Pixel 9".to_string(),
        os_type: "android".to_string(),
        shared_secret_hex: bundle.shared_secret_hex.clone(),
        paired_unix_secs: now_unix_secs(),
    };
    if let Ok(mut guard) = state.paired_devices.write() {
        guard.retain(|d| d.device_id != dev.device_id);
        guard.push(dev);
        let _ = save_paired_devices(&state.trust_store_path, &guard);
    }
    Json(bundle).into_response()
}

#[derive(Deserialize)]
struct RawUploadQuery {
    name: Option<String>,
    relpath: Option<String>,
    quiet: Option<String>,
}

/// High-speed raw binary file upload (`PUT /api/upload-raw?name=...&relpath=...`) with 1 MiB BufWriter.
/// Streams multi-gigabyte photos/videos/folders from Pixel 9 to `~/Downloads/FastFS` at full Wi-Fi speed.
async fn handle_upload_raw(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(q): Query<RawUploadQuery>,
    body: Body,
) -> Response {
    let Some(dev_id) = headers.get("x-fastfs-device").and_then(|v| v.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(secret_hdr) = headers.get("x-fastfs-secret").and_then(|v| v.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(expected) = find_paired_secret(&state, dev_id) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if expected != secret_hdr {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let base_root = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("FastFS");

    let (save_dir, clean_name, category) = if let Some(ref rel_raw) = q.relpath
        && !rel_raw.trim().is_empty()
    {
        let Some((rel_parent, file_name)) = core_net::sanitize_relative_path(rel_raw) else {
            return StatusCode::FORBIDDEN.into_response();
        };
        let label = rel_parent
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_else(|| "Folders".to_string());
        (base_root.join(rel_parent), file_name, label)
    } else {
        let raw_name = q.name.unwrap_or_else(|| "pixel_upload.bin".to_string());
        let clean = core_net::sanitize_upload_filename(&raw_name);
        let cat = categorize_filename(&clean).to_string();
        (base_root.join(&cat), clean, cat)
    };

    let _ = std::fs::create_dir_all(&save_dir);
    let mut target = save_dir.join(&clean_name);
    if target.exists() {
        target = core_fs::deduplicate_path(&target);
    }

    let Ok(file) = TokioFile::create(&target).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut writer = BufWriter::with_capacity(1024 * 1024, file);
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;

    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                if writer.write_all(&bytes).await.is_err() {
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                total += bytes.len() as u64;
            }
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        }
    }
    if writer.flush().await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let saved_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&clean_name)
        .to_string();
    let is_quiet = matches!(q.quiet.as_deref(), Some("1" | "true"));
    if !is_quiet {
        ubuntu::send_desktop_notification(
            &format!("Received from Pixel 9 ({category})"),
            &format!(
                "Saved {saved_name} ({:.1} MB) → FastFS/{category}",
                total as f64 / (1024.0 * 1024.0)
            ),
        );
    }

    Json(serde_json::json!({
        "ok": true,
        "file_name": saved_name,
        "category": category,
        "bytes": total
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PushToPixelPayload {
    paths: Vec<String>,
}

/// Localhost-only endpoint used by FastFS Desktop to push selected Ubuntu files to Pixel 9.
async fn handle_push_to_pixel(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(payload): Json<PushToPixelPayload>,
) -> Response {
    let host_hdr = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !(host_hdr.starts_with("127.0.0.1") || host_hdr.starts_with("localhost")) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let mut queued = Vec::new();
    for raw in payload.paths {
        let p = PathBuf::from(&raw);
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file.bin")
            .to_string();
        let id = state
            .next_outgoing_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        let item = OutgoingPixelItem {
            id,
            path: raw,
            category: categorize_filename(&name).to_string(),
            name,
            size_bytes: meta.len(),
        };
        queued.push(item);
    }

    if let Ok(mut guard) = state.outgoing_queue.write() {
        guard.extend(queued.iter().cloned());
    }

    Json(serde_json::json!({ "ok": true, "queued": queued.len(), "items": queued })).into_response()
}

/// Polled by Pixel 9 app to automatically receive files pushed from Ubuntu FastFS Desktop.
async fn handle_get_outgoing(State(state): State<Arc<HubState>>, headers: HeaderMap) -> Response {
    if !verify_secret_headers(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let items = state
        .outgoing_queue
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    Json(serde_json::json!({ "items": items })).into_response()
}

#[derive(Deserialize)]
struct AckOutgoingPayload {
    id: u64,
}

/// Removes a downloaded item from the outgoing queue once Pixel 9 finishes saving it.
async fn handle_ack_outgoing(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(payload): Json<AckOutgoingPayload>,
) -> Response {
    if !verify_secret_headers(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Ok(mut guard) = state.outgoing_queue.write() {
        guard.retain(|item| item.id != payload.id);
    }
    StatusCode::OK.into_response()
}

#[derive(Deserialize)]
struct FsPathQuery {
    path: Option<String>,
}

fn verify_secret_headers(state: &HubState, headers: &HeaderMap) -> bool {
    let Some(dev_id) = headers.get("x-fastfs-device").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(secret_hdr) = headers.get("x-fastfs-secret").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let ok = find_paired_secret(state, dev_id).is_some_and(|expected| expected == secret_hdr);
    if ok && let Ok(mut tel) = state.latest_telemetry.write() {
        let entry = tel.get_or_insert_with(|| DeviceTelemetry {
            device_name: "Pixel 9".to_string(),
            model: "Pixel 9".to_string(),
            transport: "wifi".to_string(),
            ..Default::default()
        });
        entry.last_updated_unix_secs = now_unix_secs();
    }
    ok
}

/// Lists an Ubuntu directory for the paired Pixel 9 app using `core_fs::list_dir_immediate`.
async fn handle_fs_list(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(q): Query<FsPathQuery>,
) -> Response {
    if !verify_secret_headers(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let target = q
        .path
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.clone());

    let res = tokio::task::spawn_blocking(move || {
        let entries = core_fs::list_dir_immediate(&target, false).map_err(|e| e.to_string())?;
        Ok::<_, String>((target.to_string_lossy().into_owned(), entries))
    })
    .await;

    match res {
        Ok(Ok((resolved_path, entries))) => Json(serde_json::json!({
            "path": resolved_path,
            "home": home.to_string_lossy(),
            "entries": entries
        }))
        .into_response(),
        Ok(Err(err)) => (StatusCode::BAD_REQUEST, err).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Streams an Ubuntu file directly to Pixel 9 with zero RAM buffering (`ReaderStream`).
async fn handle_fs_download(
    State(state): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(q): Query<FsPathQuery>,
) -> Response {
    if !verify_secret_headers(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(raw_path) = q.path else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let target = PathBuf::from(&raw_path);
    let Ok(file) = TokioFile::open(&target).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download.bin");
    let stream = ReaderStream::with_capacity(file, 256 * 1024);

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(len_val) = HeaderValue::from_str(&size.to_string()) {
        resp_headers.insert(header::CONTENT_LENGTH, len_val);
    }
    if let Ok(disp) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        name.replace('"', "_")
    )) {
        resp_headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    (resp_headers, Body::from_stream(stream)).into_response()
}

/// Starts the Ecosystem Continuity Hub server on `port` (use `DEFAULT_ECOSYSTEM_PORT` or `0`).
pub async fn start_ecosystem_hub(
    port: u16,
    trust_store_path: PathBuf,
) -> anyhow::Result<EcosystemHubHandle> {
    let listener =
        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)).await?;
    let actual_port = listener.local_addr()?.port();
    let host_ip = select_best_ip(&detect_local_ips())
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let host_name = hostname::get()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "ubuntu-fastfs".to_string());

    let paired = load_paired_devices(&trust_store_path);
    let state = Arc::new(HubState {
        host_name,
        host_ip: host_ip.clone(),
        ecosystem_port: actual_port,
        trust_store_path,
        paired_devices: RwLock::new(paired),
        bt_connected: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        latest_telemetry: RwLock::new(None),
        outgoing_queue: RwLock::new(Vec::new()),
        next_outgoing_id: std::sync::atomic::AtomicU64::new(0),
    });

    let router = Router::new()
        .route("/health", get(handle_health))
        .route("/pair", get(handle_pair_page))
        .route("/api/pair/create", post(handle_create_pairing))
        .route("/api/event", post(handle_event))
        .route("/api/clipboard", get(handle_get_clipboard))
        .route("/api/upload-raw", put(handle_upload_raw))
        .route("/api/fs/list", get(handle_fs_list))
        .route("/api/fs/download", get(handle_fs_download))
        .route("/api/push-to-pixel", post(handle_push_to_pixel))
        .route("/api/outgoing", get(handle_get_outgoing))
        .route("/api/outgoing/ack", post(handle_ack_outgoing))
        .layer(DefaultBodyLimit::disable())
        .with_state(Arc::clone(&state));

    let shutdown_notify = Arc::new(Notify::new());
    let notify_bg = Arc::clone(&shutdown_notify);

    tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            notify_bg.notified().await;
        });
        if let Err(e) = server.await {
            warn!("fastfsd hub exited with error: {e}");
        }
    });

    info!(port = actual_port, ip = %host_ip, "FastFS Ecosystem Hub listening");
    Ok(EcosystemHubHandle {
        port: actual_port,
        host_ip,
        state,
        shutdown_notify,
    })
}

/// Helper for starting the hub on `DEFAULT_ECOSYSTEM_PORT` with fallback to ephemeral port `0`.
pub async fn start_default_ecosystem_hub() -> anyhow::Result<EcosystemHubHandle> {
    let store = default_trust_store_path();
    match start_ecosystem_hub(DEFAULT_ECOSYSTEM_PORT, store.clone()).await {
        Ok(h) => Ok(h),
        Err(_) => start_ecosystem_hub(0, store).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_net::sign_payload_hmac;
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn http_request(port: u16, raw_req: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        s.write_all(raw_req.as_bytes()).await.expect("write");
        s.flush().await.expect("flush");
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.expect("read");
        resp
    }

    #[tokio::test]
    async fn ecosystem_hub_authenticates_hmac_and_rejects_forged_events() {
        let dir = tempdir().expect("tempdir");
        let store = dir.path().join("paired.json");
        let hub = start_ecosystem_hub(0, store).await.expect("start hub");
        let bundle = hub.create_and_register_pairing(45890).expect("pair");

        // 1. Health check returns 200 OK with paired_count = 1
        let health = http_request(
            hub.port,
            "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(health.starts_with("HTTP/1.1 200 OK"));
        assert!(health.contains("\"paired_count\":1"));

        // 2. Forged signature is rejected with 401 Unauthorized
        let body = r#"{"type":"telemetry","device_name":"Pixel 9","model":"Pixel 9","battery_percent":91,"is_charging":true,"storage_free_bytes":100000,"storage_total_bytes":200000,"wifi_ip":"192.168.1.90","transport":"wifi","last_updated_unix_secs":0}"#;
        let bad_req = format!(
            "POST /api/event HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nX-FastFS-Device: {}\r\nX-FastFS-Sig: deadbeef\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bundle.device_id,
            body.len(),
            body
        );
        let bad_resp = http_request(hub.port, &bad_req).await;
        assert!(bad_resp.starts_with("HTTP/1.1 401"));

        // 3. Valid HMAC-SHA256 telemetry event is accepted and reflected in /health
        let sig = sign_payload_hmac(&bundle.shared_secret_hex, body.as_bytes());
        let good_req = format!(
            "POST /api/event HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nX-FastFS-Device: {}\r\nX-FastFS-Sig: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bundle.device_id,
            sig,
            body.len(),
            body
        );
        let good_resp = http_request(hub.port, &good_req).await;
        assert!(good_resp.starts_with("HTTP/1.1 200 OK"));

        let health2 = http_request(
            hub.port,
            "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(health2.contains("\"battery_percent\":91"));
        hub.shutdown();
    }
}
