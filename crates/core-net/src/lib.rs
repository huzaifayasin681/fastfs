//! LAN peer discovery (mDNS) and high-speed QUIC transfer engine (`core-net`).

pub mod discovery;
pub mod ecosystem;
pub mod transfer;
pub mod web_drop;

use thiserror::Error;

pub use discovery::{
    DiscoveryConfig, DiscoveryHandle, PROTOCOL_VERSION, PeerEvent, PeerInfo, SERVICE_TYPE,
    detect_local_ips, sanitize_dns_label, select_best_ip, start_discovery,
};
pub use ecosystem::{
    DEFAULT_ECOSYSTEM_PORT, DeviceTelemetry, EcosystemMessage, PairedDevice, PairingBundle,
    create_pairing_bundle, extract_otp_code, generate_shared_secret_hex, load_paired_devices,
    now_unix_secs, save_paired_devices, sign_payload_hmac, verify_payload_hmac,
};
pub use transfer::{
    IncomingTransferRequest, QuicReceiverHandle, TransferDecision, TransferOffer, TransferSummary,
    sanitize_archive_path, send_paths, start_receiver,
};
pub use web_drop::{
    SharedEntry, WebDropEvent, WebDropHandle, WebDropInfo, sanitize_relative_path,
    sanitize_upload_filename, start_web_drop, start_web_drop_with_pin,
};

/// Unified result type for networking operations.
pub type Result<T> = std::result::Result<T, NetError>;

/// Errors produced by `core-net` discovery and transfer operations.
#[derive(Debug, Error)]
pub enum NetError {
    /// Underlying socket or transport I/O error.
    #[error("network I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Peer discovery via mDNS failed.
    #[error("peer discovery failed: {0}")]
    DiscoveryFailed(String),

    /// Connection to a remote peer could not be established.
    #[error("connection failed to peer {peer}: {reason}")]
    ConnectionFailed { peer: String, reason: String },

    /// Transfer was cancelled or interrupted before completion.
    #[error("transfer aborted: {reason}")]
    TransferAborted { reason: String },

    /// Receiver declined the incoming transfer offer.
    #[error("transfer rejected by peer: {0}")]
    Rejected(String),

    /// TLS certificate or crypto configuration error.
    #[error("TLS error: {0}")]
    TlsError(String),

    /// Security policy violation (e.g. Zip-Slip path traversal in archive).
    #[error("security violation: {0}")]
    SecurityViolation(String),

    /// Peer spoke an incompatible protocol version.
    #[error("protocol mismatch: expected {expected}, got {actual}")]
    ProtocolMismatch { expected: String, actual: String },
}

/// Health-check probe for the `core-net` crate.
#[must_use]
pub fn ping() -> &'static str {
    "core-net:ok"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_returns_ok() {
        assert_eq!(ping(), "core-net:ok");
    }

    #[test]
    fn error_formatting_is_clear() {
        let discovery = NetError::DiscoveryFailed("multicast socket unavailable".to_string());
        assert_eq!(
            discovery.to_string(),
            "peer discovery failed: multicast socket unavailable"
        );

        let conn = NetError::ConnectionFailed {
            peer: "192.168.1.42:4433".to_string(),
            reason: "connection timed out".to_string(),
        };
        assert_eq!(
            conn.to_string(),
            "connection failed to peer 192.168.1.42:4433: connection timed out"
        );

        let aborted = NetError::TransferAborted {
            reason: "cancelled by receiver".to_string(),
        };
        assert_eq!(
            aborted.to_string(),
            "transfer aborted: cancelled by receiver"
        );

        let mismatch = NetError::ProtocolMismatch {
            expected: "v1".to_string(),
            actual: "v2".to_string(),
        };
        assert_eq!(
            mismatch.to_string(),
            "protocol mismatch: expected v1, got v2"
        );

        let io_err: NetError =
            std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset by peer").into();
        assert!(io_err.to_string().contains("network I/O error:"));
        assert!(io_err.to_string().contains("reset by peer"));
    }
}
