//! Ubuntu desktop OS integration helpers (clipboard, notifications, MPRIS media, volume, lock).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Copies UTF-8 text into Ubuntu's Wayland (`wl-copy`) or X11 (`xclip`) clipboard.
pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Ok(mut child) = Command::new("wl-copy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
        return Ok(());
    }

    let mut child = Command::new("xclip")
        .args(["-selection", "clipboard"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to invoke wl-copy/xclip: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let _ = child.wait();
    Ok(())
}

/// Copies a PNG image file into Ubuntu's clipboard so the user can press `Ctrl+V` immediately.
pub fn set_clipboard_png(png_path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(png_path).map_err(|e| format!("failed to read png: {e}"))?;
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Ok(mut child) = Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&bytes);
        }
        let _ = child.wait();
        return Ok(());
    }

    let mut child = Command::new("xclip")
        .args(["-selection", "clipboard", "-t", "image/png", "-i"])
        .arg(png_path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to copy PNG to clipboard: {e}"))?;
    let _ = child.wait();
    Ok(())
}

/// Reads current text from Ubuntu's clipboard (`wl-paste` or `xclip`).
pub fn get_clipboard_text() -> Option<String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Ok(out) = Command::new("wl-paste").arg("--no-newline").output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout).to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    if let Ok(out) = Command::new("xclip")
        .args(["-selection", "clipboard", "-o"])
        .output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout).to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

/// Shows a native Ubuntu desktop notification via `notify-send`.
pub fn send_desktop_notification(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "FastFS", "-i", "fastfs", title, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Opens a URL in the default Ubuntu browser (`xdg-open`).
pub fn open_url_in_browser(url: &str) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("only http/https URLs are permitted".to_string());
    }
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("xdg-open failed: {e}"))?;
    Ok(())
}

/// Sends an MPRIS media command (`Pause`, `PlayPause`, `Next`, `Previous`) to all active Ubuntu players via `gdbus`.
pub fn control_mpris_players(method: &str) {
    let Ok(out) = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.DBus",
            "--object-path",
            "/org/freedesktop/DBus",
            "--method",
            "org.freedesktop.DBus.ListNames",
        ])
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for token in text.split('\'') {
        if token.starts_with("org.mpris.MediaPlayer2.") {
            let _ = Command::new("gdbus")
                .args([
                    "call",
                    "--session",
                    "--dest",
                    token,
                    "--object-path",
                    "/org/mpris/MediaPlayer2",
                    "--method",
                    &format!("org.mpris.MediaPlayer2.Player.{method}"),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

/// Adjusts Ubuntu audio volume (`vol_up`, `vol_down`, `mute`) via PipeWire (`wpctl`) or PulseAudio (`pactl`).
pub fn control_audio(action: &str) {
    match action {
        "vol_up" => {
            if Command::new("wpctl")
                .args(["set-volume", "@DEFAULT_AUDIO_SINK@", "5%+"])
                .status()
                .is_err()
            {
                let _ = Command::new("pactl")
                    .args(["set-sink-volume", "@DEFAULT_SINK@", "+5%"])
                    .status();
            }
        }
        "vol_down" => {
            if Command::new("wpctl")
                .args(["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"])
                .status()
                .is_err()
            {
                let _ = Command::new("pactl")
                    .args(["set-sink-volume", "@DEFAULT_SINK@", "-5%"])
                    .status();
            }
        }
        "mute" => {
            if Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"])
                .status()
                .is_err()
            {
                let _ = Command::new("pactl")
                    .args(["set-sink-mute", "@DEFAULT_SINK@", "toggle"])
                    .status();
            }
        }
        "play_pause" => control_mpris_players("PlayPause"),
        "next" => control_mpris_players("Next"),
        "prev" => control_mpris_players("Previous"),
        "pause" => control_mpris_players("Pause"),
        _ => {}
    }
}

/// Executes a safe Ubuntu system action (`lock_screen`, `suspend`, `ping`).
pub fn control_system(action: &str) {
    match action {
        "lock_screen" => {
            let _ = Command::new("loginctl").arg("lock-session").spawn();
        }
        "suspend" => {
            let _ = Command::new("systemctl").arg("suspend").spawn();
        }
        "ping" => {
            send_desktop_notification("FastFS Continuity", "Ping received from your Pixel 9!");
        }
        _ => {}
    }
}
