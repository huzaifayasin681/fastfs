//! `fastfsd` headless background daemon binary for Ubuntu Linux (`systemd --user`).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use core_net::{DEFAULT_ECOSYSTEM_PORT, DiscoveryConfig, start_discovery, start_receiver};
use fastfsd::{default_trust_store_path, start_ecosystem_hub};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let save_dir = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("FastFS");
    let _ = std::fs::create_dir_all(&save_dir);

    // 1. Start Ecosystem Continuity Hub on port 45896 (fallback ephemeral if busy)
    let trust_store = default_trust_store_path();
    let hub = match start_ecosystem_hub(DEFAULT_ECOSYSTEM_PORT, trust_store.clone()).await {
        Ok(h) => h,
        Err(_) => start_ecosystem_hub(0, trust_store).await?,
    };

    // 2. Start QUIC AirDrop receiver (auto-accepting transfers into ~/Downloads/FastFS when headless)
    let quic_bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 45890);
    let receiver = match start_receiver(quic_bind, save_dir.clone(), true, None, None).await {
        Ok(r) => r,
        Err(_) => {
            start_receiver(
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
                save_dir.clone(),
                true,
                None,
                None,
            )
            .await?
        }
    };
    let quic_port = receiver.local_addr().port();

    // 3. Advertise on LAN via mDNS
    let mut discovery = start_discovery(DiscoveryConfig::new(quic_port))?;

    // 4. Register native Linux BlueZ Bluetooth RFCOMM Continuity server (zero Wi-Fi, zero cable!)
    if let Err(e) =
        fastfsd::bluetooth::start_bluetooth_server(save_dir.clone(), hub.bt_connected_flag()).await
    {
        tracing::warn!("Bluetooth RFCOMM server unavailable: {e}");
    }

    info!(
        hub_url = format!("http://{}:{}", hub.host_ip, hub.port),
        quic_port,
        save_dir = %save_dir.display(),
        "fastfsd Ubuntu + Pixel 9 Ecosystem Daemon running"
    );

    tokio::signal::ctrl_c().await?;
    info!("fastfsd shutting down cleanly...");
    hub.shutdown();
    receiver.shutdown();
    let _ = discovery.shutdown();
    Ok(())
}
