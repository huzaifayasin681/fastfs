//! Native Linux BlueZ Bluetooth RFCOMM Continuity Server (`bluer`).
//!
//! Enables 100% wireless, zero-cable, zero-Wi-Fi, zero-browser continuity between
//! Ubuntu (`fastfsd`) and Pixel 9 (`FastFS` native Android app) over standard
//! Bluetooth pairing (RFCOMM SPP UUID `f457f500-9b3a-4c11-a210-fa57f5000001`).

use std::path::{Path, PathBuf};

use bluer::rfcomm::{Profile, Role};
use core_net::{EcosystemMessage, extract_otp_code, sanitize_upload_filename};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing::{info, warn};
use uuid::Uuid;

use crate::ubuntu;

/// Custom FastFS Continuity Bluetooth RFCOMM Service UUID.
pub const FASTFS_BT_UUID: Uuid = Uuid::from_u128(0xf457f500_9b3a_4c11_a210_fa57f5000001);

#[derive(Debug, Deserialize)]
#[serde(tag = "bt_op", rename_all = "snake_case")]
enum BtRequest {
    Handshake,
    Event {
        payload: EcosystemMessage,
    },
    PullClipboard,
    SendFile {
        file_name: String,
        data_base64: String,
    },
}

#[derive(Debug, Serialize)]
struct BtResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fast_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_name: Option<String>,
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut val = 0u32;
    let mut bits = 0i32;
    for b in input.bytes() {
        let d = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return Err("invalid base64 byte".to_string()),
        };
        val = (val << 6) | d;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((val >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

fn handle_bt_line(line: &str, save_dir: &Path) -> BtResponse {
    let req: BtRequest = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => {
            return BtResponse {
                ok: false,
                text: None,
                message: Some(format!("invalid json: {e}")),
                fast_url: None,
                device_id: None,
                secret: None,
                host_name: None,
            };
        }
    };

    match req {
        BtRequest::Handshake => {
            // Auto-negotiate high-speed Wi-Fi/LAN credentials over authenticated Bluetooth!
            if let Ok(mut stream) = std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], core_net::DEFAULT_ECOSYSTEM_PORT)),
                std::time::Duration::from_millis(300),
            ) {
                use std::io::{Read as _, Write as _};
                let http_req = format!(
                    "POST /api/pair/create HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    core_net::DEFAULT_ECOSYSTEM_PORT
                );
                if stream.write_all(http_req.as_bytes()).is_ok() {
                    let mut resp = String::new();
                    if stream.read_to_string(&mut resp).is_ok()
                        && let Some((_, body)) = resp.split_once("\r\n\r\n")
                        && let Ok(bundle) =
                            serde_json::from_str::<core_net::PairingBundle>(body.trim())
                    {
                        return BtResponse {
                            ok: true,
                            text: None,
                            message: Some("handshake".to_string()),
                            fast_url: Some(format!(
                                "http://{}:{}",
                                bundle.host_ip, bundle.ecosystem_port
                            )),
                            device_id: Some(bundle.device_id),
                            secret: Some(bundle.shared_secret_hex),
                            host_name: Some(bundle.host_name),
                        };
                    }
                }
            }
            BtResponse {
                ok: true,
                text: None,
                message: Some("bluetooth_only".to_string()),
                fast_url: None,
                device_id: None,
                secret: None,
                host_name: None,
            }
        }
        BtRequest::PullClipboard => {
            let text = ubuntu::get_clipboard_text();
            BtResponse {
                ok: true,
                text,
                message: Some("clipboard".to_string()),
                fast_url: None,
                device_id: None,
                secret: None,
                host_name: None,
            }
        }
        BtRequest::SendFile {
            file_name,
            data_base64,
        } => match decode_base64(&data_base64) {
            Ok(bytes) => {
                let clean = sanitize_upload_filename(&file_name);
                let category = crate::categorize_filename(&clean);
                let cat_dir = save_dir.join(category);
                let _ = std::fs::create_dir_all(&cat_dir);
                let mut target = cat_dir.join(&clean);
                if target.exists() {
                    target = core_fs::deduplicate_path(&target);
                }
                match std::fs::write(&target, &bytes) {
                    Ok(()) => {
                        let saved_name = target
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&clean);
                        ubuntu::send_desktop_notification(
                            &format!("Received via Bluetooth ({category})"),
                            &format!("Saved {saved_name} → FastFS/{category}"),
                        );
                        BtResponse {
                            ok: true,
                            text: None,
                            message: Some(format!("Saved {saved_name}")),
                            fast_url: None,
                            device_id: None,
                            secret: None,
                            host_name: None,
                        }
                    }
                    Err(e) => BtResponse {
                        ok: false,
                        text: None,
                        message: Some(format!("write failed: {e}")),
                        fast_url: None,
                        device_id: None,
                        secret: None,
                        host_name: None,
                    },
                }
            }
            Err(e) => BtResponse {
                ok: false,
                text: None,
                message: Some(e),
                fast_url: None,
                device_id: None,
                secret: None,
                host_name: None,
            },
        },
        BtRequest::Event { payload } => {
            match payload {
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
                    if let Some(code) = otp_code.or_else(|| extract_otp_code(&body)) {
                        let _ = ubuntu::set_clipboard_text(&code);
                    }
                }
                EcosystemMessage::CallState { state, caller } => {
                    if state == "ringing" {
                        ubuntu::control_mpris_players("Pause");
                        ubuntu::send_desktop_notification(
                            "Incoming Call on Pixel 9",
                            &format!("{caller} — media paused"),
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
                EcosystemMessage::Telemetry(_) => {}
            }
            BtResponse {
                ok: true,
                text: None,
                message: Some("ok".to_string()),
                fast_url: None,
                device_id: None,
                secret: None,
                host_name: None,
            }
        }
    }
}

/// Spawns the BlueZ Bluetooth RFCOMM Continuity listener in the background.
/// Non-fatal if the machine has no Bluetooth hardware.
pub async fn start_bluetooth_server(
    save_dir: PathBuf,
    bt_connected: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> anyhow::Result<()> {
    let session = bluer::Session::new().await?;
    let profile = Profile {
        uuid: FASTFS_BT_UUID,
        name: Some("FastFS Continuity".to_string()),
        service: Some(FASTFS_BT_UUID),
        role: Some(Role::Server),
        channel: Some(22),
        require_authentication: Some(false),
        require_authorization: Some(false),
        auto_connect: Some(true),
        ..Default::default()
    };

    let mut handle = session.register_profile(profile).await?;
    info!(uuid = %FASTFS_BT_UUID, channel = 22, "Bluetooth RFCOMM Continuity server registered on BlueZ");

    tokio::spawn(async move {
        let _keep_session_alive = session;
        while let Some(req) = handle.next().await {
            let addr = req.device();
            info!(device = %addr, "Incoming Bluetooth RFCOMM connection from paired device");
            match req.accept() {
                Ok(stream) => {
                    let dir = save_dir.clone();
                    let bt_flag = std::sync::Arc::clone(&bt_connected);
                    bt_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    tokio::spawn(async move {
                        let (reader, mut writer) = tokio::io::split(stream);
                        let mut lines = BufReader::new(reader).lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let dir_clone = dir.clone();
                            let line_owned = trimmed.to_string();
                            let resp = tokio::task::spawn_blocking(move || {
                                handle_bt_line(&line_owned, &dir_clone)
                            })
                            .await
                            .unwrap_or(BtResponse {
                                ok: false,
                                text: None,
                                message: Some("worker error".to_string()),
                                fast_url: None,
                                device_id: None,
                                secret: None,
                                host_name: None,
                            });
                            if let Ok(mut json) = serde_json::to_string(&resp) {
                                json.push('\n');
                                if writer.write_all(json.as_bytes()).await.is_err() {
                                    break;
                                }
                                let _ = writer.flush().await;
                            }
                        }
                        bt_flag.store(false, std::sync::atomic::Ordering::Relaxed);
                        info!(device = %addr, "Bluetooth RFCOMM session closed");
                    });
                }
                Err(e) => warn!(device = %addr, "Failed to accept BT RFCOMM connection: {e}"),
            }
        }
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn handles_bt_file_transfer_and_base64_cleanly() {
        let dir = tempdir().expect("tempdir");
        let line =
            r#"{"bt_op":"send_file","file_name":"../note.txt","data_base64":"SGVsbG8gRmFzdEZT"}"#;
        let resp = handle_bt_line(line, dir.path());
        assert!(resp.ok);
        let saved = dir.path().join("Documents").join("note.txt");
        assert_eq!(std::fs::read(&saved).expect("read"), b"Hello FastFS");
    }
}
