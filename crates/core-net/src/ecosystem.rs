//! Ubuntu ↔ Android (Pixel 9) Continuity & Ecosystem Protocol.
//!
//! Provides:
//! - Cryptographic one-time QR pairing & persistent device trust store (`paired_devices.json`)
//! - HMAC-SHA256 message signing & verification (`ring::hmac`)
//! - Automatic 2FA / OTP code detection from incoming SMS / notifications
//! - Typed bidirectional ecosystem messages (Universal Clipboard, Notifications, Call Alerts,
//!   Battery Telemetry, URL Handoff, Media/System Remote Control)

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use qrcode::QrCode;
use qrcode::render::svg;
use rand::Rng;
use ring::hmac;
use serde::{Deserialize, Serialize};

use crate::{NetError, Result};

/// Default port for the `fastfsd` Ecosystem Continuity Hub HTTP/JSON API.
pub const DEFAULT_ECOSYSTEM_PORT: u16 = 45896;

/// Persistent record of a cryptographically paired phone or computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub device_name: String,
    pub os_type: String,
    /// 64-char hex-encoded 256-bit HMAC-SHA256 shared secret.
    pub shared_secret_hex: String,
    pub paired_unix_secs: u64,
}

/// QR pairing payload scanned once by the Pixel 9 companion app or browser.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingBundle {
    pub host_name: String,
    pub host_ip: String,
    pub ecosystem_port: u16,
    pub quic_port: u16,
    pub device_id: String,
    pub shared_secret_hex: String,
    pub pair_url: String,
    pub qr_svg: String,
}

/// Live telemetry snapshot reported by a paired Android device (Pixel 9).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceTelemetry {
    pub device_name: String,
    pub model: String,
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
    pub storage_free_bytes: Option<u64>,
    pub storage_total_bytes: Option<u64>,
    pub wifi_ip: Option<String>,
    pub transport: String,
    pub last_updated_unix_secs: u64,
}

/// Bidirectional continuity events exchanged between Ubuntu (`fastfsd`) and Pixel 9.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EcosystemMessage {
    ClipboardSync {
        text: String,
        source_device: String,
        #[serde(default)]
        is_otp: bool,
    },
    Notification {
        app_name: String,
        title: String,
        body: String,
        #[serde(default)]
        otp_code: Option<String>,
    },
    CallState {
        /// `"ringing"`, `"active"`, or `"ended"`
        state: String,
        caller: String,
    },
    OpenUrl {
        url: String,
    },
    MediaControl {
        /// `"play_pause"`, `"next"`, `"prev"`, `"vol_up"`, `"vol_down"`, `"mute"`
        action: String,
    },
    SystemControl {
        /// `"lock_screen"`, `"suspend"`, `"ping"`, `"ring_phone"`
        action: String,
    },
    Telemetry(DeviceTelemetry),
}

/// Generates a random 256-bit hex secret for device pairing.
#[must_use]
pub fn generate_shared_secret_hex() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Computes lowercase hex HMAC-SHA256 signature for `payload` using `secret_hex`.
#[must_use]
pub fn sign_payload_hmac(secret_hex: &str, payload: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret_hex.as_bytes());
    let tag = hmac::sign(&key, payload);
    let mut out = String::with_capacity(64);
    for b in tag.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Constant-time verification of an HMAC-SHA256 hex signature.
#[must_use]
pub fn verify_payload_hmac(secret_hex: &str, payload: &[u8], provided_hex: &str) -> bool {
    let Ok(sig_bytes) = decode_hex(provided_hex.trim()) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret_hex.as_bytes());
    hmac::verify(&key, payload, &sig_bytes).is_ok()
}

fn decode_hex(s: &str) -> std::result::Result<Vec<u8>, ()> {
    if !s.len().is_multiple_of(2) {
        return Err(());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| ())?;
        out.push(byte);
    }
    Ok(out)
}

/// Creates a one-time pairing QR bundle for onboarding a Pixel 9 / Android device.
pub fn create_pairing_bundle(
    host_name: String,
    host_ip: String,
    ecosystem_port: u16,
    quic_port: u16,
) -> Result<PairingBundle> {
    let shared_secret_hex = generate_shared_secret_hex();
    let device_id = format!("pixel-{}", &shared_secret_hex[..12]);
    let pair_url = format!(
        "http://{host_ip}:{ecosystem_port}/pair?id={device_id}&secret={shared_secret_hex}&quic={quic_port}"
    );
    let code = QrCode::new(pair_url.as_bytes()).map_err(|e| NetError::TransferAborted {
        reason: format!("failed to encode pairing QR: {e}"),
    })?;
    let svg_raw = code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#09090b"))
        .light_color(svg::Color("#ffffff"))
        .build();
    let qr_svg = if let Some(idx) = svg_raw.find("<svg") {
        svg_raw[idx..].to_string()
    } else {
        svg_raw
    };

    Ok(PairingBundle {
        host_name,
        host_ip,
        ecosystem_port,
        quic_port,
        device_id,
        shared_secret_hex,
        pair_url,
        qr_svg,
    })
}

/// Loads paired devices from a JSON trust-store file (returns empty vec if absent).
#[must_use]
pub fn load_paired_devices(path: &Path) -> Vec<PairedDevice> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Saves paired devices to a JSON trust-store file with restrictive permissions on Unix.
pub fn save_paired_devices(path: &Path, devices: &[PairedDevice]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(devices).map_err(|e| NetError::TransferAborted {
        reason: format!("failed to serialize paired devices: {e}"),
    })?;
    fs::write(path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Extracts a 4-to-8 digit 2FA / OTP verification code from an SMS or notification body, if present.
#[must_use]
pub fn extract_otp_code(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let looks_like_otp = [
        "otp",
        "code",
        "verification",
        "verify",
        "passcode",
        "2fa",
        "pin",
        "login",
        "security",
        "g-",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !looks_like_otp {
        return None;
    }

    for raw_tok in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        let tok = raw_tok
            .strip_prefix("G-")
            .or_else(|| raw_tok.strip_prefix("g-"))
            .unwrap_or(raw_tok);
        let len = tok.len();
        if (4..=8).contains(&len) && tok.chars().all(|c| c.is_ascii_digit()) {
            return Some(tok.to_string());
        }
    }
    None
}

/// Current Unix timestamp in seconds.
#[must_use]
pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn hmac_sign_verify_and_trust_store_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let store = dir.path().join("paired_devices.json");
        let bundle = create_pairing_bundle("ubuntu-pc".into(), "192.168.1.42".into(), 45896, 45890)
            .expect("bundle");
        assert!(bundle.qr_svg.starts_with("<svg"));

        let payload = br#"{"type":"open_url","url":"https://github.com"}"#;
        let sig = sign_payload_hmac(&bundle.shared_secret_hex, payload);
        assert!(verify_payload_hmac(
            &bundle.shared_secret_hex,
            payload,
            &sig
        ));
        assert!(!verify_payload_hmac(
            &bundle.shared_secret_hex,
            b"tampered",
            &sig
        ));

        let dev = PairedDevice {
            device_id: bundle.device_id,
            device_name: "Pixel 9".into(),
            os_type: "android".into(),
            shared_secret_hex: bundle.shared_secret_hex,
            paired_unix_secs: now_unix_secs(),
        };
        save_paired_devices(&store, std::slice::from_ref(&dev)).expect("save");
        let loaded = load_paired_devices(&store);
        assert_eq!(loaded, vec![dev]);
    }

    #[test]
    fn extracts_2fa_otp_codes_cleanly() {
        assert_eq!(
            extract_otp_code("Your Google verification code is G-482910."),
            Some("482910".to_string())
        );
        assert_eq!(
            extract_otp_code("Use OTP 739104 to login to GitHub."),
            Some("739104".to_string())
        );
        assert_eq!(extract_otp_code("Meeting at 1400 in room 2048"), None);
    }
}
