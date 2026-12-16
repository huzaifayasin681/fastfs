//! Zero-configuration LAN peer discovery via mDNS / DNS-SD (RFC 6762 / 6763).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::{NetError, Result};

/// DNS-SD service type advertised and browsed by FastFS instances on the LAN.
pub const SERVICE_TYPE: &str = "_fastfs._udp.local.";

/// Current FastFS LAN discovery protocol version.
pub const PROTOCOL_VERSION: &str = "1";

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Discovered remote FastFS peer on the local network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    /// Unique identifier for the remote FastFS instance.
    pub device_id: String,
    /// Human-readable device name (typically OS hostname).
    pub device_name: String,
    /// Best routable IP address for connecting to the peer (prefers private LAN IPv4).
    pub ip_addr: IpAddr,
    /// QUIC listener port advertised by the peer.
    pub port: u16,
    /// Operating system of the peer (`"linux"`, `"windows"`, `"macos"`, `"android"`, `"ios"`).
    pub os_type: String,
    /// Advertised protocol version string.
    pub protocol_version: String,
    /// Unix timestamp (seconds) when this peer was last seen/resolved.
    pub last_seen_unix_secs: u64,
}

/// Real-time peer lifecycle events emitted by [`DiscoveryHandle::subscribe`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PeerEvent {
    /// A peer was discovered or updated its IP/port metadata.
    Found(PeerInfo),
    /// A previously discovered peer unregistered or left the network.
    Removed {
        device_id: String,
        device_name: String,
    },
}

/// Configuration for advertising the local FastFS instance on mDNS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryConfig {
    /// Unique instance identifier (used to filter out self-announcements).
    pub device_id: String,
    /// Human-readable device name advertised to nearby peers.
    pub device_name: String,
    /// Local QUIC listener port to advertise.
    pub port: u16,
    /// Operating system identifier.
    pub os_type: String,
    /// Optional explicit IP addresses to advertise (auto-detected if `None`).
    pub advertise_ips: Option<Vec<IpAddr>>,
}

impl DiscoveryConfig {
    /// Builds a default configuration for `port` with a generated `device_id`
    /// and the host's system hostname.
    #[must_use]
    pub fn new(port: u16) -> Self {
        let device_name = hostname::get()
            .ok()
            .and_then(|os| os.into_string().ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "fastfs-device".to_string());

        Self {
            device_id: generate_device_id(),
            device_name,
            port,
            os_type: std::env::consts::OS.to_string(),
            advertise_ips: None,
        }
    }
}

/// Active handle to a running mDNS advertiser + browser.
pub struct DiscoveryHandle {
    config: DiscoveryConfig,
    daemon: ServiceDaemon,
    service_fullname: String,
    peers: Arc<RwLock<HashMap<String, PeerInfo>>>,
    event_tx: broadcast::Sender<PeerEvent>,
    is_shutdown: bool,
}

impl DiscoveryHandle {
    /// Subscribes to live [`PeerEvent`] notifications (`Found` / `Removed`).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<PeerEvent> {
        self.event_tx.subscribe()
    }

    /// Returns a snapshot of currently known peers sorted by `device_name`.
    #[must_use]
    pub fn peers(&self) -> Vec<PeerInfo> {
        let mut list: Vec<PeerInfo> = self
            .peers
            .read()
            .map(|guard| guard.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by(|a, b| {
            a.device_name
                .to_lowercase()
                .cmp(&b.device_name.to_lowercase())
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        list
    }

    /// Returns the local [`DiscoveryConfig`] advertised by this handle.
    #[must_use]
    pub fn local_info(&self) -> &DiscoveryConfig {
        &self.config
    }

    /// Unregisters the local mDNS service and shuts down the daemon cleanly.
    pub fn shutdown(&mut self) -> Result<()> {
        if self.is_shutdown {
            return Ok(());
        }
        self.is_shutdown = true;

        if let Ok(unreg_rx) = self.daemon.unregister(&self.service_fullname) {
            // Briefly wait for the goodbye mDNS packet to be sent.
            let _ = unreg_rx.recv_timeout(std::time::Duration::from_millis(250));
        }

        if let Ok(sd_rx) = self.daemon.shutdown() {
            let _ = sd_rx.recv_timeout(std::time::Duration::from_millis(250));
        }

        debug!(
            device_id = %self.config.device_id,
            fullname = %self.service_fullname,
            "mDNS discovery shut down cleanly"
        );
        Ok(())
    }
}

impl Drop for DiscoveryHandle {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn generate_device_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let mixed = nanos ^ (pid.rotate_left(21)) ^ (seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    format!("{mixed:016x}")
}

/// Sanitizes an arbitrary string into a valid DNS-SD label (`[a-zA-Z0-9-]`, max 63 chars).
#[must_use]
pub fn sanitize_dns_label(input: &str) -> String {
    let mut out = String::with_capacity(input.len().min(63));
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            out.push(ch);
        } else if ch == '_' || ch == ' ' || ch == '.' {
            out.push('-');
        }
        if out.len() >= 63 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "fastfs".to_string()
    } else {
        trimmed
    }
}

fn ip_priority(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(v4) => {
            if v4.is_private() {
                0 // Best: RFC 1918 LAN IPv4 (10.x, 172.16-31.x, 192.168.x)
            } else if !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified() {
                1 // Routable public/CGNAT IPv4
            } else if v4.is_loopback() {
                2 // Loopback IPv4 fallback
            } else {
                4 // Link-local IPv4 (169.254.x.x)
            }
        }
        IpAddr::V6(v6) => {
            if !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80 {
                3 // Global or ULA IPv6
            } else {
                5 // Link-local fe80:: or loopback ::1
            }
        }
    }
}

/// Selects the most suitable IP address from a resolved address list, preferring
/// private LAN IPv4 over link-local or IPv6 addresses.
#[must_use]
pub fn select_best_ip(ips: &[IpAddr]) -> Option<IpAddr> {
    ips.iter().copied().min_by_key(|&ip| ip_priority(ip))
}

fn is_virtual_interface(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "lo"
        || lower.starts_with("docker")
        || lower.starts_with("br-")
        || lower.starts_with("veth")
        || lower.starts_with("virbr")
        || lower.starts_with("cni")
        || lower.starts_with("flannel")
        || lower.starts_with("tailscale")
}

fn is_link_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// Detects local non-loopback LAN IP addresses, preferring physical IPv4 interfaces
/// over virtual Docker/bridge interfaces, excluding link-local addresses (`fe80::`,
/// `169.254.x.x`), and falling back to `127.0.0.1` if offline.
#[must_use]
pub fn detect_local_ips() -> Vec<IpAddr> {
    let mut physical = Vec::new();
    let mut fallback = Vec::new();

    if let Ok(ifaces) = local_ip_address::list_afinet_netifas() {
        for (name, ip) in ifaces {
            if ip.is_loopback() || ip.is_unspecified() || is_link_local(ip) {
                continue;
            }
            if is_virtual_interface(&name) {
                fallback.push(ip);
            } else {
                physical.push(ip);
            }
        }
    }

    let mut chosen = if !physical.is_empty() {
        physical
    } else if !fallback.is_empty() {
        fallback
    } else {
        vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
    };

    // Prefer IPv4 LAN addresses when available so QUIC peers never connect to unscoped IPv6.
    if chosen.iter().any(IpAddr::is_ipv4) {
        chosen.retain(IpAddr::is_ipv4);
    }

    chosen.sort_by_key(|&ip| ip_priority(ip));
    chosen.dedup();
    chosen
}

/// Parses a [`PeerInfo`] from resolved mDNS TXT properties and IP addresses.
pub(crate) fn parse_peer_from_txt(
    txt: &HashMap<String, String>,
    ips: &[IpAddr],
    port: u16,
) -> Option<PeerInfo> {
    let device_id = txt.get("device_id")?.trim().to_string();
    if device_id.is_empty() {
        return None;
    }
    let device_name = txt
        .get("device_name")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown Device".to_string());
    let os_type = txt
        .get("os")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let protocol_version = txt
        .get("proto")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| PROTOCOL_VERSION.to_string());
    let ip_addr = select_best_ip(ips)?;

    Some(PeerInfo {
        device_id,
        device_name,
        ip_addr,
        port,
        os_type,
        protocol_version,
        last_seen_unix_secs: now_unix_secs(),
    })
}

fn handle_service_event(
    event: ServiceEvent,
    local_device_id: &str,
    peers: &Arc<RwLock<HashMap<String, PeerInfo>>>,
    fullname_to_id: &mut HashMap<String, String>,
    event_tx: &broadcast::Sender<PeerEvent>,
) {
    match event {
        ServiceEvent::ServiceResolved(info) => {
            let mut txt_map = HashMap::new();
            for prop in info.get_properties().iter() {
                txt_map.insert(prop.key().to_string(), prop.val_str().to_string());
            }

            let ips: Vec<IpAddr> = info
                .get_addresses()
                .iter()
                .map(|scoped| scoped.to_ip_addr())
                .collect();

            let Some(peer) = parse_peer_from_txt(&txt_map, &ips, info.get_port()) else {
                return;
            };

            // Filter out our own mDNS advertisement.
            if peer.device_id == local_device_id {
                return;
            }

            let fullname = info.get_fullname().to_string();
            fullname_to_id.insert(fullname, peer.device_id.clone());

            let should_emit = if let Ok(mut guard) = peers.write() {
                let changed = match guard.get(&peer.device_id) {
                    Some(prev) => {
                        prev.ip_addr != peer.ip_addr
                            || prev.port != peer.port
                            || prev.device_name != peer.device_name
                    }
                    None => true,
                };
                guard.insert(peer.device_id.clone(), peer.clone());
                changed
            } else {
                false
            };

            if should_emit {
                debug!(
                    device_id = %peer.device_id,
                    device_name = %peer.device_name,
                    ip = %peer.ip_addr,
                    port = peer.port,
                    "discovered LAN peer"
                );
                let _ = event_tx.send(PeerEvent::Found(peer));
            }
        }
        ServiceEvent::ServiceRemoved(_, fullname) => {
            if let Some(device_id) = fullname_to_id.remove(&fullname) {
                let removed_name = peers
                    .write()
                    .ok()
                    .and_then(|mut guard| guard.remove(&device_id))
                    .map(|p| p.device_name)
                    .unwrap_or_else(|| fullname.clone());

                debug!(device_id = %device_id, device_name = %removed_name, "LAN peer removed");
                let _ = event_tx.send(PeerEvent::Removed {
                    device_id,
                    device_name: removed_name,
                });
            }
        }
        _ => {}
    }
}

/// Starts advertising the local FastFS service and browsing for LAN peers via mDNS.
pub fn start_discovery(config: DiscoveryConfig) -> Result<DiscoveryHandle> {
    let daemon = ServiceDaemon::new()
        .map_err(|e| NetError::DiscoveryFailed(format!("failed to start mDNS daemon: {e}")))?;

    let ips = config
        .advertise_ips
        .clone()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(detect_local_ips);

    let short_id = &config.device_id[..8.min(config.device_id.len())];
    let safe_name = sanitize_dns_label(&config.device_name);
    let instance_name = sanitize_dns_label(&format!("{safe_name}-{short_id}"));
    let host_name = format!("{instance_name}.local.");

    let properties: [(&str, &str); 4] = [
        ("device_id", config.device_id.as_str()),
        ("device_name", config.device_name.as_str()),
        ("os", config.os_type.as_str()),
        ("proto", PROTOCOL_VERSION),
    ];

    let service_info = ServiceInfo::new(
        SERVICE_TYPE,
        &instance_name,
        &host_name,
        ips.as_slice(),
        config.port,
        &properties[..],
    )
    .map_err(|e| NetError::DiscoveryFailed(format!("invalid mDNS ServiceInfo: {e}")))?;

    let service_fullname = service_info.get_fullname().to_string();

    daemon
        .register(service_info)
        .map_err(|e| NetError::DiscoveryFailed(format!("failed to register mDNS service: {e}")))?;

    let receiver = daemon
        .browse(SERVICE_TYPE)
        .map_err(|e| NetError::DiscoveryFailed(format!("failed to browse mDNS service: {e}")))?;

    let peers = Arc::new(RwLock::new(HashMap::new()));
    let (event_tx, _) = broadcast::channel::<PeerEvent>(64);

    let local_id = config.device_id.clone();
    let peers_bg = Arc::clone(&peers);
    let tx_bg = event_tx.clone();

    if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
        rt_handle.spawn(async move {
            let mut fullname_to_id = HashMap::new();
            while let Ok(event) = receiver.recv_async().await {
                handle_service_event(event, &local_id, &peers_bg, &mut fullname_to_id, &tx_bg);
            }
        });
    } else {
        if let Err(e) = std::thread::Builder::new()
            .name("core-net-mdns".to_string())
            .spawn(move || {
                let mut fullname_to_id = HashMap::new();
                while let Ok(event) = receiver.recv() {
                    handle_service_event(event, &local_id, &peers_bg, &mut fullname_to_id, &tx_bg);
                }
            })
        {
            warn!("failed to spawn mDNS browse thread: {e}");
        }
    }

    Ok(DiscoveryHandle {
        config,
        daemon,
        service_fullname,
        peers,
        event_tx,
        is_shutdown: false,
    })
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::time::Duration;

    use super::*;

    #[test]
    fn ip_selection_prefers_private_lan_ipv4_over_link_local_and_ipv6() {
        let ips = vec![
            IpAddr::V6("fe80::1".parse::<Ipv6Addr>().unwrap()),
            IpAddr::V4(Ipv4Addr::new(169, 254, 10, 5)),
            IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().unwrap()),
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)),
        ];
        assert_eq!(
            select_best_ip(&ips),
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)))
        );

        let only_v6_and_link_local = vec![
            IpAddr::V6("fe80::abcd".parse::<Ipv6Addr>().unwrap()),
            IpAddr::V6("fd12:3456:789a::1".parse::<Ipv6Addr>().unwrap()),
        ];
        assert_eq!(
            select_best_ip(&only_v6_and_link_local),
            Some(IpAddr::V6("fd12:3456:789a::1".parse::<Ipv6Addr>().unwrap()))
        );
    }

    #[test]
    fn txt_metadata_parses_peer_info_and_sanitizes_dns_labels() {
        let mut txt = HashMap::new();
        txt.insert("device_id".to_string(), "abcdef1234567890".to_string());
        txt.insert("device_name".to_string(), "Huzaifa-Ubuntu".to_string());
        txt.insert("os".to_string(), "linux".to_string());
        txt.insert("proto".to_string(), "1".to_string());

        let ips = vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 15))];
        let peer = parse_peer_from_txt(&txt, &ips, 45890).expect("parse valid peer");
        assert_eq!(peer.device_id, "abcdef1234567890");
        assert_eq!(peer.device_name, "Huzaifa-Ubuntu");
        assert_eq!(peer.ip_addr, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 15)));
        assert_eq!(peer.port, 45890);
        assert_eq!(peer.os_type, "linux");
        assert_eq!(peer.protocol_version, "1");

        assert_eq!(
            sanitize_dns_label("My Laptop_01.local"),
            "My-Laptop-01-local"
        );
        assert_eq!(sanitize_dns_label("///"), "fastfs");
    }

    #[tokio::test]
    async fn single_peer_filters_out_self_announcement() {
        let mut cfg = DiscoveryConfig::new(45890);
        cfg.device_name = "SelfFilterNode".to_string();
        let my_id = cfg.device_id.clone();

        let mut handle = start_discovery(cfg).expect("start discovery");
        tokio::time::sleep(Duration::from_millis(600)).await;

        let peers = handle.peers();
        assert!(
            peers.iter().all(|p| p.device_id != my_id),
            "handle must never list its own device_id"
        );
        handle.shutdown().expect("shutdown succeeds");
    }

    #[tokio::test]
    async fn two_peers_discover_each_other_and_handle_removal() {
        let mut cfg_a = DiscoveryConfig::new(45891);
        cfg_a.device_name = "TestPeer-A".to_string();
        let id_a = cfg_a.device_id.clone();

        let mut cfg_b = DiscoveryConfig::new(45892);
        cfg_b.device_name = "TestPeer-B".to_string();
        let id_b = cfg_b.device_id.clone();

        let mut handle_a = start_discovery(cfg_a).expect("start peer A");
        let mut rx_a = handle_a.subscribe();

        let mut handle_b = start_discovery(cfg_b).expect("start peer B");

        // Wait up to 4 seconds for mutual discovery.
        let found_b_on_a = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                if let Some(p) = handle_a.peers().into_iter().find(|p| p.device_id == id_b) {
                    return p;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("Peer A should discover Peer B within 4s");

        assert_eq!(found_b_on_a.device_name, "TestPeer-B");
        assert_eq!(found_b_on_a.port, 45892);
        assert_eq!(found_b_on_a.os_type, std::env::consts::OS);

        let found_a_on_b = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                if let Some(p) = handle_b.peers().into_iter().find(|p| p.device_id == id_a) {
                    return p;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("Peer B should discover Peer A within 4s");

        assert_eq!(found_a_on_b.device_name, "TestPeer-A");
        assert_eq!(found_a_on_b.port, 45891);
        assert_eq!(found_a_on_b.os_type, std::env::consts::OS);

        // Shut down Peer B and verify Peer A receives PeerEvent::Removed for Peer B.
        handle_b.shutdown().expect("shutdown peer B");

        let removed = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                match rx_a.recv().await {
                    Ok(PeerEvent::Removed { device_id, .. }) if device_id == id_b => return true,
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => return false,
                }
            }
        })
        .await
        .expect("Peer A should receive PeerEvent::Removed within 4s");

        assert!(removed, "expected PeerEvent::Removed for Peer B");
        handle_a.shutdown().expect("shutdown peer A");
    }
}
