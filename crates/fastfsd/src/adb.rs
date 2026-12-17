//! Pixel 9 / Android ADB Bridge (USB + Wireless ADB).
//!
//! Works out-of-the-box with `adb` and `scrcpy` — zero phone app required for:
//! - Live device discovery, model, battery %, charging state, storage free/total, Wi-Fi IP
//! - One-click Wireless ADB (`adb tcpip 5555` + `adb connect <ip>:5555`)
//! - Low-latency Screen Mirroring (`scrcpy`)
//! - One-click APK installation (`adb install -r`)
//! - Instant Pixel Screenshot → Ubuntu Clipboard (`adb exec-out screencap -p`)
//! - Incremental Camera Roll backup (`~/Pictures/Pixel9/Camera`)
//! - Wireless Android storage browsing (`/sdcard/...`) and live Logcat tail

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ubuntu::{send_desktop_notification, set_clipboard_png};

/// Detected Android / Pixel device info via ADB.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidDeviceInfo {
    pub serial: String,
    pub model: String,
    pub transport: String,
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
    pub storage_free_bytes: Option<u64>,
    pub storage_total_bytes: Option<u64>,
    pub wifi_ip: Option<String>,
}

/// Entry returned when browsing `/sdcard` on an Android device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// Summary returned after syncing new photos/videos from Pixel 9 Camera Roll.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraSyncReport {
    pub synced_files: usize,
    pub skipped_existing: usize,
    pub destination_dir: String,
}

/// Resolves the `adb` executable path (checking PATH and `~/Android/Sdk/platform-tools/adb`).
#[must_use]
pub fn find_adb_binary() -> Option<PathBuf> {
    if let Ok(out) = Command::new("which").arg("adb").output()
        && out.status.success()
    {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    if let Some(home) = dirs::home_dir() {
        let sdk = home.join("Android/Sdk/platform-tools/adb");
        if sdk.is_file() {
            return Some(sdk);
        }
    }
    None
}

fn adb_cmd(serial: Option<&str>, args: &[&str]) -> Result<std::process::Output, String> {
    let bin = find_adb_binary()
        .ok_or_else(|| "adb not found in PATH or ~/Android/Sdk/platform-tools/adb".to_string())?;
    let mut cmd = Command::new(bin);
    if let Some(s) = serial {
        cmd.args(["-s", s]);
    }
    cmd.args(args)
        .output()
        .map_err(|e| format!("failed to run adb: {e}"))
}

fn parse_battery(dumpsys: &str) -> (Option<u8>, bool) {
    let mut level: Option<u8> = None;
    let mut charging = false;
    for line in dumpsys.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("level:") {
            level = rest.trim().parse::<u8>().ok();
        } else if t.starts_with("AC powered: true")
            || t.starts_with("USB powered: true")
            || t.starts_with("Wireless powered: true")
        {
            charging = true;
        }
    }
    (level, charging)
}

fn parse_df_sdcard(df_out: &str) -> (Option<u64>, Option<u64>) {
    // Expect `df -k /sdcard`: Filesystem 1K-blocks Used Available Use% Mounted on
    for line in df_out.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 4
            && let (Ok(total_kb), Ok(avail_kb)) = (cols[1].parse::<u64>(), cols[3].parse::<u64>())
        {
            return (Some(avail_kb * 1024), Some(total_kb * 1024));
        }
    }
    (None, None)
}

fn parse_wifi_ip(ip_out: &str) -> Option<String> {
    // e.g. `inet 192.168.1.55/24 brd ...`
    for line in ip_out.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("inet ")
            && let Some(cidr) = rest.split_whitespace().next()
            && let Some(ip) = cidr.split('/').next()
            && !ip.starts_with("127.")
        {
            return Some(ip.to_string());
        }
    }
    None
}

/// Detects all connected Android / Pixel devices (USB & Wireless ADB) with live battery & storage telemetry.
pub fn detect_android_devices() -> Vec<AndroidDeviceInfo> {
    let Ok(out) = adb_cmd(None, &["devices", "-l"]) else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let mut devices = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 2 || cols[1] != "device" {
            continue;
        }
        let serial = cols[0].to_string();
        let transport = if serial.contains(':') { "wifi" } else { "usb" }.to_string();
        let mut model = serial.clone();
        for col in &cols[2..] {
            if let Some(m) = col.strip_prefix("model:") {
                model = m.replace('_', " ");
            }
        }

        let (battery_percent, is_charging) =
            adb_cmd(Some(&serial), &["shell", "dumpsys", "battery"])
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_battery(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((None, false));

        let (storage_free_bytes, storage_total_bytes) =
            adb_cmd(Some(&serial), &["shell", "df", "-k", "/sdcard"])
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_df_sdcard(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or((None, None));

        let wifi_ip = adb_cmd(
            Some(&serial),
            &["shell", "ip", "-4", "addr", "show", "wlan0"],
        )
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_wifi_ip(&String::from_utf8_lossy(&o.stdout)));

        devices.push(AndroidDeviceInfo {
            serial,
            model,
            transport,
            battery_percent,
            is_charging,
            storage_free_bytes,
            storage_total_bytes,
            wifi_ip,
        });
    }
    devices
}

/// Switches a USB-connected Pixel 9 to Wireless ADB (`tcpip:5555`) and connects over Wi-Fi.
pub fn enable_wireless_adb(serial: &str) -> Result<String, String> {
    let ip = adb_cmd(
        Some(serial),
        &["shell", "ip", "-4", "addr", "show", "wlan0"],
    )?
    .stdout;
    let wifi_ip = parse_wifi_ip(&String::from_utf8_lossy(&ip))
        .ok_or_else(|| "Could not detect wlan0 IP on Android device (is Wi-Fi on?)".to_string())?;

    let tcpip = adb_cmd(Some(serial), &["tcpip", "5555"])?;
    if !tcpip.status.success() {
        return Err(String::from_utf8_lossy(&tcpip.stderr).trim().to_string());
    }
    std::thread::sleep(std::time::Duration::from_millis(800));
    let endpoint = format!("{wifi_ip}:5555");
    let conn = adb_cmd(None, &["connect", &endpoint])?;
    let msg = String::from_utf8_lossy(&conn.stdout).trim().to_string();
    if conn.status.success() && !msg.to_lowercase().contains("failed") {
        Ok(endpoint)
    } else {
        Err(format!("adb connect failed: {msg}"))
    }
}

/// Launches low-latency Pixel 9 screen mirroring via `scrcpy`.
pub fn launch_scrcpy(serial: &str) -> Result<(), String> {
    Command::new("scrcpy")
        .args(["-s", serial, "--window-title", "FastFS — Pixel 9 Mirror"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            format!("failed to launch scrcpy (install via `sudo snap install scrcpy`): {e}")
        })?;
    Ok(())
}

/// Installs an `.apk` file onto the target Android device (`adb install -r`).
pub fn install_apk(serial: &str, apk_path: &Path) -> Result<String, String> {
    let p = apk_path.to_string_lossy();
    let out = adb_cmd(Some(serial), &["install", "-r", &p])?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() && stdout.contains("Success") {
        Ok(stdout)
    } else {
        Err(format!("APK install failed: {stdout} {stderr}")
            .trim()
            .to_string())
    }
}

/// Captures a live PNG screenshot from Pixel 9, saves to `save_dir`, and copies it to Ubuntu's clipboard.
pub fn capture_pixel_screenshot(serial: &str, save_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(save_dir).map_err(|e| format!("failed to create screenshot dir: {e}"))?;
    let out = adb_cmd(Some(serial), &["exec-out", "screencap", "-p"])?;
    if !out.status.success() || out.stdout.len() < 64 {
        return Err("failed to capture screenshot from Android device".to_string());
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let file_path = save_dir.join(format!("pixel9_screenshot_{ts}.png"));
    fs::write(&file_path, &out.stdout).map_err(|e| format!("failed to save screenshot: {e}"))?;
    let _ = set_clipboard_png(&file_path);
    send_desktop_notification(
        "Pixel 9 Screenshot Ready",
        "Saved and copied to Ubuntu clipboard (press Ctrl+V to paste).",
    );
    Ok(file_path)
}

/// Incrementally backs up new photos/videos from `/sdcard/DCIM/Camera` into `dest_dir`.
pub fn sync_camera_roll(serial: &str, dest_dir: &Path) -> Result<CameraSyncReport, String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("failed to create sync dir: {e}"))?;
    let list_out = adb_cmd(Some(serial), &["shell", "ls", "-1", "/sdcard/DCIM/Camera"])?;
    if !list_out.status.success() {
        return Err("could not list /sdcard/DCIM/Camera on device".to_string());
    }

    let mut synced_files = 0usize;
    let mut skipped_existing = 0usize;
    for raw_name in String::from_utf8_lossy(&list_out.stdout).lines() {
        let name = raw_name.trim();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let local_target = dest_dir.join(name);
        if local_target.exists() {
            skipped_existing += 1;
            continue;
        }
        let remote = format!("/sdcard/DCIM/Camera/{name}");
        let local_str = local_target.to_string_lossy().into_owned();
        if let Ok(pull) = adb_cmd(Some(serial), &["pull", &remote, &local_str])
            && pull.status.success()
        {
            synced_files += 1;
        }
    }

    Ok(CameraSyncReport {
        synced_files,
        skipped_existing,
        destination_dir: dest_dir.to_string_lossy().into_owned(),
    })
}

/// Lists a directory on Android (`/sdcard/...`) over ADB without buggy Linux MTP.
pub fn list_android_dir(serial: &str, remote_dir: &str) -> Result<Vec<AndroidFileEntry>, String> {
    let clean = if remote_dir.is_empty() {
        "/sdcard"
    } else {
        remote_dir
    };
    let out = adb_cmd(Some(serial), &["shell", "ls", "-la", clean])?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let mut entries = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("total ") {
            continue;
        }
        let parts: Vec<&str> = t.split_whitespace().collect();
        if parts.len() < 8 {
            continue;
        }
        let is_dir = parts[0].starts_with('d');
        let size_bytes = parts[4].parse::<u64>().unwrap_or(0);
        let name = parts[7..].join(" ");
        if name == "." || name == ".." {
            continue;
        }
        let full_path = format!("{}/{}", clean.trim_end_matches('/'), name);
        entries.push(AndroidFileEntry {
            name,
            path: full_path,
            is_dir,
            size_bytes,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// Pulls a file from Pixel 9 into a local Ubuntu folder.
pub fn pull_android_file(
    serial: &str,
    remote_path: &str,
    local_dir: &Path,
) -> Result<PathBuf, String> {
    fs::create_dir_all(local_dir).map_err(|e| format!("failed to create dest dir: {e}"))?;
    let name = Path::new(remote_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.bin");
    let dest = local_dir.join(name);
    let dest_str = dest.to_string_lossy().into_owned();
    let out = adb_cmd(Some(serial), &["pull", remote_path, &dest_str])?;
    if out.status.success() {
        Ok(dest)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Pushes a local Ubuntu file onto Pixel 9 (`/sdcard/Download/` by default).
pub fn push_android_file(
    serial: &str,
    local_path: &Path,
    remote_dir: &str,
) -> Result<String, String> {
    let local_str = local_path.to_string_lossy().into_owned();
    let out = adb_cmd(Some(serial), &["push", &local_str, remote_dir])?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Returns the latest `lines` lines of `adb logcat -d`.
pub fn read_logcat_tail(serial: &str, lines: usize) -> Result<String, String> {
    let n = lines.clamp(10, 500).to_string();
    let out = adb_cmd(Some(serial), &["logcat", "-d", "-t", &n])?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Wakes Pixel 9 screen and triggers a loud notification chime to help locate the phone.
pub fn ring_android_device(serial: &str) -> Result<(), String> {
    let _ = adb_cmd(
        Some(serial),
        &["shell", "input", "keyevent", "KEYCODE_WAKEUP"],
    );
    let _ = adb_cmd(
        Some(serial),
        &[
            "shell",
            "cmd",
            "notification",
            "post",
            "-t",
            "FastFS Find My Pixel",
            "fastfs_ring",
            "Your Ubuntu PC is pinging this Pixel 9!",
        ],
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_battery_df_and_wifi_ip_cleanly() {
        let bat = "Current Battery Service state:\n  AC powered: false\n  USB powered: true\n  level: 84\n";
        assert_eq!(parse_battery(bat), (Some(84), true));

        let df = "Filesystem 1K-blocks Used Available Use% Mounted on\n/dev/fuse 234567890 100000000 134567890 43% /storage/emulated\n";
        let (free, total) = parse_df_sdcard(df);
        assert_eq!(free, Some(134_567_890 * 1024));
        assert_eq!(total, Some(234_567_890 * 1024));

        let ip = "18: wlan0: <BROADCAST,MULTICAST,UP>\n    inet 192.168.0.145/24 brd 192.168.0.255 scope global wlan0\n";
        assert_eq!(parse_wifi_ip(ip), Some("192.168.0.145".to_string()));
    }
}
