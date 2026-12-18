//! Tauri v2 desktop backend for FastFS, powered by `core-fs` and `core-net`.

mod commands;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use commands::{AppState, LocalNetworkInfo};
use core_fs::TransferProgress;
use core_net::{
    DiscoveryConfig, IncomingTransferRequest, detect_local_ips, select_best_ip, start_discovery,
    start_receiver,
};
use tauri::{Emitter, Manager, WindowEvent};
use tokio::sync::mpsc;

const DEFAULT_QUIC_PORT: u16 = 45890;

fn resolve_airdrop_save_dir() -> PathBuf {
    let base = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let dir = base.join("FastFS");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Entrypoint for the Tauri v2 desktop application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app_state = Arc::new(AppState::default());
    let state_for_setup = Arc::clone(&app_state);
    let state_for_exit = Arc::clone(&app_state);

    tauri::Builder::default()
        .manage(app_state)
        .setup(move |app| {
            // On Linux WebKitGTK, touchpad two-finger pinch natively scales `WebView::zoom_level`
            // before JavaScript sees any wheel event. Lock WebView zoom to 1.0 and forward the
            // zoom ratio to the frontend so pinch zooms ONLY the PDF, Image, or file/folder grid.
            #[cfg(target_os = "linux")]
            if let Some(main_win) = app.get_webview_window("main") {
                let app_for_zoom = app.handle().clone();
                let _ = main_win.with_webview(move |webview| {
                    use webkit2gtk::WebViewExt;
                    let wv = webview.inner();
                    wv.connect_zoom_level_notify(move |view| {
                        let z = view.zoom_level();
                        if (z - 1.0).abs() > 0.002 {
                            view.set_zoom_level(1.0);
                            let _ = app_for_zoom.emit("native-pinch-zoom", z);
                        }
                    });
                });
            }

            let app_handle = app.handle().clone();
            let state = Arc::clone(&state_for_setup);

            tauri::async_runtime::spawn(async move {
                let save_dir = resolve_airdrop_save_dir();
                let (incoming_tx, mut incoming_rx) = mpsc::channel::<IncomingTransferRequest>(16);
                let (rx_prog_tx, mut rx_prog_rx) = mpsc::channel::<TransferProgress>(64);

                // Try default port 45890; fall back to ephemeral port 0 if already bound
                // so two desktop instances on the same host can discover & transfer to each other.
                let primary_bind =
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_QUIC_PORT);
                let mut receiver = match start_receiver(
                    primary_bind,
                    save_dir.clone(),
                    false,
                    Some(incoming_tx.clone()),
                    Some(rx_prog_tx.clone()),
                )
                .await
                {
                    Ok(r) => r,
                    Err(_) => {
                        let fallback_bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
                        match start_receiver(
                            fallback_bind,
                            save_dir.clone(),
                            false,
                            Some(incoming_tx),
                            Some(rx_prog_tx),
                        )
                        .await
                        {
                            Ok(r) => r,
                            Err(_) => return,
                        }
                    }
                };

                let bound_port = receiver.local_addr().port();

                // Forward incoming transfer offers to WebView and store oneshot responders.
                let app_for_offers = app_handle.clone();
                let state_for_offers = Arc::clone(&state);
                tauri::async_runtime::spawn(async move {
                    while let Some(req) = incoming_rx.recv().await {
                        let (offer, responder) = req.into_parts();
                        if let Ok(mut guard) = state_for_offers.pending_offers.lock() {
                            guard.insert(offer.transfer_id.clone(), responder);
                        }
                        let _ = app_for_offers.emit("airdrop-incoming", &offer);
                    }
                });

                // Forward receiver progress snapshots to WebView.
                let app_for_rx_prog = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    while let Some(progress) = rx_prog_rx.recv().await {
                        let _ = app_for_rx_prog.emit("airdrop-rx-progress", &progress);
                    }
                });

                // Start mDNS peer discovery advertising the actual bound QUIC port.
                let discovery_cfg = DiscoveryConfig::new(bound_port);
                let local_ip = select_best_ip(&detect_local_ips())
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| "127.0.0.1".to_string());

                if let Ok(mut net_info) = state.local_network.write() {
                    *net_info = LocalNetworkInfo {
                        device_name: discovery_cfg.device_name.clone(),
                        ip_addr: local_ip,
                        quic_port: bound_port,
                        save_dir: save_dir.to_string_lossy().into_owned(),
                    };
                }

                if let Ok(discovery) = start_discovery(discovery_cfg) {
                    let mut peer_rx = discovery.subscribe();
                    let app_for_peers = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        loop {
                            match peer_rx.recv().await {
                                Ok(event) => {
                                    let _ = app_for_peers.emit("airdrop-peer-event", &event);
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    continue;
                                }
                                Err(_) => break,
                            }
                        }
                    });
                    if let Ok(mut guard) = state.discovery.lock() {
                        *guard = Some(discovery);
                    }
                }

                // Take completed_rx for event forwarding and store `receiver` in AppState for clean shutdown.
                if let Some(mut completed_rx) = receiver.take_completed_rx() {
                    let app_for_complete = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        while let Some(summary) = completed_rx.recv().await {
                            let _ = app_for_complete.emit("airdrop-rx-complete", &summary);
                        }
                    });
                }
                if let Ok(mut guard) = state.receiver.lock() {
                    *guard = Some(receiver);
                }

                // Start embedded Ecosystem Continuity Hub if standalone `fastfsd` isn't already bound.
                if let Ok(hub) = fastfsd::start_default_ecosystem_hub().await
                    && let Ok(mut guard) = state.ecosystem_hub.lock()
                {
                    *guard = Some(hub);
                }
            });

            Ok(())
        })
        .on_window_event(move |window, event| {
            if matches!(event, WindowEvent::Destroyed) && window.label() == "main" {
                state_for_exit.shutdown_network();
                let _ = window.app_handle();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_system_locations,
            commands::list_directory,
            commands::scan_folder_summary,
            commands::get_engine_info,
            commands::copy_items,
            commands::move_items,
            commands::cancel_transfer,
            commands::trash_items,
            commands::delete_items_permanent,
            commands::rename_item,
            commands::create_folder,
            commands::watch_directory,
            commands::get_local_network_info,
            commands::get_nearby_peers,
            commands::send_via_airdrop,
            commands::respond_incoming_transfer,
            commands::start_web_drop,
            commands::stop_web_drop,
            commands::open_file_default,
            commands::read_file_preview,
            commands::get_disk_space,
            commands::compute_file_sha256,
            commands::check_conflicts,
            commands::build_search_index,
            commands::query_search_index,
            commands::undo_last_action,
            commands::redo_last_action,
            commands::convert_images,
            commands::merge_images_to_pdf,
            commands::get_initial_path,
            commands::load_user_config,
            commands::save_user_config,
            commands::open_terminal_here,
            commands::open_in_vscode,
            commands::compress_items_zip,
            commands::extract_archive_here,
            commands::batch_rename_items,
            commands::analyze_disk_usage,
            commands::find_duplicate_files,
            commands::get_git_status,
            commands::search_file_contents,
            commands::encrypt_file_cmd,
            commands::decrypt_file_cmd,
            commands::set_web_drop_text,
            commands::read_files_for_diff,
            commands::get_android_devices,
            commands::enable_pixel_wireless_adb,
            commands::mirror_pixel_screen,
            commands::capture_pixel_screenshot,
            commands::sync_pixel_camera,
            commands::install_apk_on_pixel,
            commands::list_pixel_dir,
            commands::pull_pixel_file,
            commands::push_pixel_file,
            commands::read_pixel_logcat,
            commands::ring_pixel_device,
            commands::create_pixel_pairing_qr,
            commands::get_ecosystem_health,
            commands::send_files_to_pixel,
            commands::organize_folder_by_type,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FastFS desktop application");
}
