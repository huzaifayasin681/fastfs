//! Encrypted peer-to-peer QUIC transport with on-the-fly Zstd `tar` streaming.
//!
//! Architecture:
//! - TLS 1.3 with ephemeral per-session X.509 certificates (`rcgen` + `rustls` + `quinn`).
//! - Bidirectional control stream for JSON handshake consent (`TransferOffer` / `TransferDecision`)
//!   and completion acknowledgment (`TransferSummary`).
//! - Unidirectional data stream carrying an on-the-fly Zstd-compressed `tar` archive, eliminating
//!   per-file RTT/head-of-line blocking on `node_modules`-style tiny-file workloads.
//! - Strict Zip-Slip path sanitization on every archive entry before touching disk.

use std::fs::{self, File};
use std::io::{self, Read};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use async_compression::Level;
use async_compression::tokio::bufread::ZstdDecoder;
use async_compression::tokio::write::ZstdEncoder;
use core_fs::{ScanOptions, TransferProgress, scan_directory};
use quinn::{
    ClientConfig, Endpoint, RecvStream, SendStream, ServerConfig, TransportConfig, VarInt,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio_util::io::SyncIoBridge;
use tracing::{debug, warn};

use crate::{NetError, Result};

/// Maximum control-plane JSON frame size (4 MiB).
const MAX_CONTROL_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Progress emission cadence (ms).
const PROGRESS_INTERVAL_MS: u64 = 50;
/// Progress emission cadence (files).
const PROGRESS_FILE_BATCH: usize = 256;

static TRANSFER_ID_SEQ: AtomicU64 = AtomicU64::new(1);

/// Handshake offer sent by the peer initiating a QUIC transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferOffer {
    pub transfer_id: String,
    pub sender_name: String,
    pub sender_os: String,
    pub item_names: Vec<String>,
    pub total_files: usize,
    pub total_bytes: u64,
    pub respect_gitignore: bool,
}

/// Handshake consent response sent by the receiving peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferDecision {
    pub accepted: bool,
    pub reason: Option<String>,
}

/// Final statistics for a completed or cancelled QUIC transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferSummary {
    pub transfer_id: String,
    pub files_transferred: usize,
    pub bytes_transferred: u64,
    pub compressed_bytes_wire: u64,
    pub elapsed_ms: f64,
    pub throughput_mb_s: f64,
    pub files_per_sec: f64,
    pub cancelled: bool,
}

/// Incoming transfer offer awaiting user or policy approval before writing to disk.
pub struct IncomingTransferRequest {
    pub offer: TransferOffer,
    responder: oneshot::Sender<bool>,
}

impl IncomingTransferRequest {
    /// Approves (`true`) or declines (`false`) the incoming transfer offer.
    pub fn respond(self, accept: bool) {
        let _ = self.responder.send(accept);
    }

    /// Splits this request into its [`TransferOffer`] metadata and raw oneshot responder.
    #[must_use]
    pub fn into_parts(self) -> (TransferOffer, oneshot::Sender<bool>) {
        (self.offer, self.responder)
    }
}

/// Handle to a running QUIC receiver endpoint.
pub struct QuicReceiverHandle {
    endpoint: Endpoint,
    local_addr: SocketAddr,
    completed_rx: Option<mpsc::Receiver<TransferSummary>>,
}

impl QuicReceiverHandle {
    /// Returns the actual bound socket address (useful when binding to port `0`).
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Waits for the next completed transfer summary (useful for `--one-shot` CLI mode).
    pub async fn next_completed(&mut self) -> Option<TransferSummary> {
        self.completed_rx.as_mut()?.recv().await
    }

    /// Takes ownership of the completed-transfers channel so the handle can be stored
    /// separately for lifecycle management while a background task listens for completions.
    pub fn take_completed_rx(&mut self) -> Option<mpsc::Receiver<TransferSummary>> {
        self.completed_rx.take()
    }

    /// Gracefully closes the QUIC receiver endpoint.
    pub fn shutdown(&self) {
        self.endpoint.close(VarInt::from_u32(0), b"shutdown");
    }
}

impl Drop for QuicReceiverHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Custom TLS 1.3 verifier for ephemeral self-signed LAN peer certificates.
#[derive(Debug)]
struct LanSelfSignedVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

#[allow(deprecated)]
fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl LanSelfSignedVerifier {
    fn new() -> Self {
        Self {
            provider: ring_provider(),
        }
    }
}

impl ServerCertVerifier for LanSelfSignedVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Async writer wrapper that counts raw compressed bytes written to the QUIC wire.
struct CountingWriter<W> {
    inner: W,
    counter: Arc<AtomicU64>,
}

impl<W> CountingWriter<W> {
    fn new(inner: W, counter: Arc<AtomicU64>) -> Self {
        Self { inner, counter }
    }

    fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: AsyncWrite + Unpin> AsyncWrite for CountingWriter<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let res = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &res {
            self.counter.fetch_add(*n as u64, Ordering::Relaxed);
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[allow(deprecated)]
fn ensure_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn build_lan_transport_config() -> Arc<TransportConfig> {
    let mut transport = TransportConfig::default();
    // Generous LAN flow-control windows so multi-hundred-MB/s links never stall.
    transport.stream_receive_window(VarInt::from_u32(64 * 1024 * 1024));
    transport.receive_window(VarInt::from_u32(128 * 1024 * 1024));
    transport.send_window(64 * 1024 * 1024);
    Arc::new(transport)
}

fn build_server_config() -> Result<ServerConfig> {
    ensure_crypto_provider();

    let cert = rcgen::generate_simple_self_signed(vec![
        "fastfs.local".to_string(),
        "localhost".to_string(),
    ])
    .map_err(|e| NetError::TlsError(format!("failed to generate self-signed cert: {e}")))?;

    let cert_der = cert.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));

    let mut tls_cfg = rustls::ServerConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| NetError::TlsError(format!("failed to set TLS versions: {e}")))?
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .map_err(|e| NetError::TlsError(format!("failed to build server TLS config: {e}")))?;
    tls_cfg.alpn_protocols = vec![b"fastfs-v1".to_vec()];

    let quic_crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls_cfg)
        .map_err(|e| NetError::TlsError(format!("failed to build QUIC server crypto: {e}")))?;

    let mut server_config = ServerConfig::with_crypto(Arc::new(quic_crypto));
    server_config.transport_config(build_lan_transport_config());
    Ok(server_config)
}

fn build_client_config() -> Result<ClientConfig> {
    ensure_crypto_provider();

    let mut tls_cfg = rustls::ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| NetError::TlsError(format!("failed to set TLS versions: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(LanSelfSignedVerifier::new()))
        .with_no_client_auth();
    tls_cfg.alpn_protocols = vec![b"fastfs-v1".to_vec()];

    let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_cfg)
        .map_err(|e| NetError::TlsError(format!("failed to build QUIC client crypto: {e}")))?;

    let mut client_config = ClientConfig::new(Arc::new(quic_crypto));
    client_config.transport_config(build_lan_transport_config());
    Ok(client_config)
}

fn generate_transfer_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = TRANSFER_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(
        "tx-{:016x}",
        nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    )
}

async fn write_frame<T: Serialize>(send: &mut SendStream, value: &T) -> Result<()> {
    let payload = serde_json::to_vec(value).map_err(|e| NetError::TransferAborted {
        reason: format!("failed to serialize control frame: {e}"),
    })?;
    if payload.len() > MAX_CONTROL_FRAME_BYTES {
        return Err(NetError::TransferAborted {
            reason: "control frame exceeds maximum size".to_string(),
        });
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    send.write_all(&len_bytes)
        .await
        .map_err(|e| NetError::TransferAborted {
            reason: format!("failed to write control frame length: {e}"),
        })?;
    send.write_all(&payload)
        .await
        .map_err(|e| NetError::TransferAborted {
            reason: format!("failed to write control frame payload: {e}"),
        })?;
    Ok(())
}

async fn read_frame<T: for<'de> Deserialize<'de>>(recv: &mut RecvStream) -> Result<T> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| NetError::TransferAborted {
            reason: format!("failed to read control frame length: {e}"),
        })?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_CONTROL_FRAME_BYTES {
        return Err(NetError::SecurityViolation(format!(
            "control frame size {len} exceeds maximum allowed"
        )));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| NetError::TransferAborted {
            reason: format!("failed to read control frame payload: {e}"),
        })?;
    serde_json::from_slice(&payload).map_err(|e| NetError::TransferAborted {
        reason: format!("failed to deserialize control frame: {e}"),
    })
}

/// Strictly validates and sanitizes a `tar` archive entry path against Zip-Slip attacks.
///
/// Rejects any `..` parent traversal, absolute root `/`, or Windows drive prefixes.
pub fn sanitize_archive_path(raw: &Path) -> Result<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in raw.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(NetError::SecurityViolation(format!(
                    "rejected unsafe archive entry path: {}",
                    raw.display()
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(NetError::SecurityViolation(format!(
            "rejected empty archive entry path: {}",
            raw.display()
        )));
    }
    Ok(clean)
}

/// Safely unpacks a synchronous `tar` stream into `save_dir` with Zip-Slip protection.
fn unpack_tar_safely<R: Read>(
    reader: R,
    save_dir: &Path,
    offer: &TransferOffer,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
    start: Instant,
) -> Result<(usize, u64)> {
    fs::create_dir_all(save_dir)?;
    let mut archive = tar::Archive::new(reader);
    let mut files_received = 0usize;
    let mut bytes_received = 0u64;
    let mut last_emit_ms = 0u64;

    for entry_res in archive.entries()? {
        let mut entry = entry_res?;
        let raw_path = entry.path()?.into_owned();
        let safe_rel = sanitize_archive_path(&raw_path)?;
        let dest_path = save_dir.join(&safe_rel);
        let entry_type = entry.header().entry_type();

        if entry_type.is_dir() {
            fs::create_dir_all(&dest_path)?;
        } else if entry_type.is_file() {
            if let Some(parent) = dest_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&dest_path)?;
            let copied = io::copy(&mut entry, &mut out)?;
            files_received += 1;
            bytes_received += copied;

            if let Some(ref tx) = progress_tx {
                let elapsed = start.elapsed();
                let now_ms = elapsed.as_millis() as u64;
                if now_ms.saturating_sub(last_emit_ms) >= PROGRESS_INTERVAL_MS
                    || files_received.is_multiple_of(PROGRESS_FILE_BATCH)
                {
                    last_emit_ms = now_ms;
                    let _ = tx.try_send(TransferProgress {
                        files_copied: files_received,
                        files_skipped: 0,
                        total_files: offer.total_files,
                        bytes_copied: bytes_received,
                        total_bytes: offer.total_bytes,
                        current_file: safe_rel.to_string_lossy().into_owned(),
                        elapsed_ms: elapsed.as_secs_f64() * 1000.0,
                    });
                }
            }
        }
    }

    if let Some(ref tx) = progress_tx {
        let _ = tx.try_send(TransferProgress {
            files_copied: files_received,
            files_skipped: 0,
            total_files: offer.total_files,
            bytes_copied: bytes_received,
            total_bytes: offer.total_bytes,
            current_file: String::new(),
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        });
    }

    Ok((files_received, bytes_received))
}

async fn handle_incoming_connection(
    incoming: quinn::Incoming,
    save_dir: PathBuf,
    auto_accept: bool,
    incoming_tx: Option<mpsc::Sender<IncomingTransferRequest>>,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
    completed_tx: mpsc::Sender<TransferSummary>,
) {
    let conn = match incoming.await {
        Ok(c) => c,
        Err(e) => {
            warn!("failed to accept QUIC connection: {e}");
            return;
        }
    };

    let (mut send_bi, mut recv_bi) = match conn.accept_bi().await {
        Ok(streams) => streams,
        Err(e) => {
            warn!("failed to accept QUIC control stream: {e}");
            return;
        }
    };

    let offer: TransferOffer = match read_frame(&mut recv_bi).await {
        Ok(o) => o,
        Err(e) => {
            warn!("invalid TransferOffer: {e}");
            return;
        }
    };

    let accepted = if auto_accept {
        true
    } else if let Some(ref tx) = incoming_tx {
        let (resp_tx, resp_rx) = oneshot::channel();
        let req = IncomingTransferRequest {
            offer: offer.clone(),
            responder: resp_tx,
        };
        if tx.send(req).await.is_ok() {
            resp_rx.await.unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    };

    let decision = TransferDecision {
        accepted,
        reason: if accepted {
            None
        } else {
            Some("declined by receiver".to_string())
        },
    };

    if let Err(e) = write_frame(&mut send_bi, &decision).await {
        warn!("failed to send TransferDecision: {e}");
        return;
    }

    if !accepted {
        let _ = send_bi.finish();
        // Wait for the peer to read the rejection decision and close the connection.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        return;
    }

    let start = Instant::now();
    let recv_uni = match conn.accept_uni().await {
        Ok(r) => r,
        Err(e) => {
            warn!("failed to accept QUIC data stream: {e}");
            return;
        }
    };

    let buf_reader = BufReader::with_capacity(256 * 1024, recv_uni);
    let decoder = ZstdDecoder::new(buf_reader);
    let offer_clone = offer.clone();

    let unpack_res = tokio::task::spawn_blocking(move || {
        let bridge = SyncIoBridge::new(decoder);
        unpack_tar_safely(bridge, &save_dir, &offer_clone, progress_tx, start)
    })
    .await;

    let (files_transferred, bytes_transferred) = match unpack_res {
        Ok(Ok(counts)) => counts,
        Ok(Err(e)) => {
            warn!("failed to unpack incoming QUIC tar stream: {e}");
            let _ = send_bi.finish();
            return;
        }
        Err(e) => {
            warn!("unpack worker panicked: {e}");
            let _ = send_bi.finish();
            return;
        }
    };

    let elapsed_secs = start.elapsed().as_secs_f64();
    let summary = TransferSummary {
        transfer_id: offer.transfer_id,
        files_transferred,
        bytes_transferred,
        compressed_bytes_wire: 0,
        elapsed_ms: elapsed_secs * 1000.0,
        throughput_mb_s: if elapsed_secs > 0.0 {
            (bytes_transferred as f64 / 1_000_000.0) / elapsed_secs
        } else {
            0.0
        },
        files_per_sec: if elapsed_secs > 0.0 {
            files_transferred as f64 / elapsed_secs
        } else {
            0.0
        },
        cancelled: false,
    };

    let _ = write_frame(&mut send_bi, &summary).await;
    let _ = send_bi.finish();
    let _ = completed_tx.send(summary).await;
    // Allow peer to finish reading the completion ack before dropping `conn`.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
}

/// Starts a QUIC TLS 1.3 receiver listening on `bind_addr`.
pub async fn start_receiver(
    bind_addr: SocketAddr,
    save_dir: PathBuf,
    auto_accept: bool,
    incoming_tx: Option<mpsc::Sender<IncomingTransferRequest>>,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
) -> Result<QuicReceiverHandle> {
    let server_config = build_server_config()?;
    let endpoint = Endpoint::server(server_config, bind_addr)?;
    let local_addr = endpoint.local_addr()?;

    let (completed_tx, completed_rx) = mpsc::channel::<TransferSummary>(16);
    let ep_clone = endpoint.clone();

    tokio::spawn(async move {
        while let Some(incoming) = ep_clone.accept().await {
            let save_dir_c = save_dir.clone();
            let incoming_tx_c = incoming_tx.clone();
            let progress_tx_c = progress_tx.clone();
            let completed_tx_c = completed_tx.clone();

            tokio::spawn(async move {
                handle_incoming_connection(
                    incoming,
                    save_dir_c,
                    auto_accept,
                    incoming_tx_c,
                    progress_tx_c,
                    completed_tx_c,
                )
                .await;
            });
        }
    });

    debug!(addr = %local_addr, "QUIC receiver started");
    Ok(QuicReceiverHandle {
        endpoint,
        local_addr,
        completed_rx: Some(completed_rx),
    })
}

struct PlannedItem {
    abs_path: PathBuf,
    archive_rel: PathBuf,
    size_bytes: u64,
    is_dir: bool,
}

fn plan_transfer(
    paths: &[PathBuf],
    respect_gitignore: bool,
) -> Result<(Vec<String>, Vec<PlannedItem>, usize, u64)> {
    let mut item_names = Vec::with_capacity(paths.len());
    let mut items = Vec::new();
    let mut total_files = 0usize;
    let mut total_bytes = 0u64;

    for root in paths {
        let meta = fs::metadata(root).map_err(|e| NetError::TransferAborted {
            reason: format!("cannot access {}: {e}", root.display()),
        })?;
        let base_name = root
            .file_name()
            .ok_or_else(|| NetError::TransferAborted {
                reason: format!("source path has no file name: {}", root.display()),
            })?
            .to_os_string();
        item_names.push(base_name.to_string_lossy().into_owned());

        if meta.is_dir() {
            items.push(PlannedItem {
                abs_path: root.clone(),
                archive_rel: PathBuf::from(&base_name),
                size_bytes: 0,
                is_dir: true,
            });

            let scan = scan_directory(
                root,
                &ScanOptions {
                    respect_gitignore,
                    include_hidden: true,
                    follow_symlinks: false,
                    threads: 0,
                },
            )
            .map_err(|e| NetError::TransferAborted {
                reason: format!("scan failed for {}: {e}", root.display()),
            })?;

            for entry in scan.entries {
                if entry.is_symlink {
                    continue;
                }
                let rel = match entry.path.strip_prefix(root) {
                    Ok(r) => PathBuf::from(&base_name).join(r),
                    Err(_) => continue,
                };
                if entry.is_dir {
                    items.push(PlannedItem {
                        abs_path: entry.path,
                        archive_rel: rel,
                        size_bytes: 0,
                        is_dir: true,
                    });
                } else {
                    total_files += 1;
                    total_bytes += entry.size_bytes;
                    items.push(PlannedItem {
                        abs_path: entry.path,
                        archive_rel: rel,
                        size_bytes: entry.size_bytes,
                        is_dir: false,
                    });
                }
            }
        } else {
            total_files += 1;
            total_bytes += meta.len();
            items.push(PlannedItem {
                abs_path: root.clone(),
                archive_rel: PathBuf::from(&base_name),
                size_bytes: meta.len(),
                is_dir: false,
            });
        }
    }

    Ok((item_names, items, total_files, total_bytes))
}

/// Sends files and directories to `peer_addr` over encrypted QUIC + on-the-fly Zstd `tar`.
pub async fn send_paths(
    peer_addr: SocketAddr,
    sender_name: &str,
    paths: &[PathBuf],
    respect_gitignore: bool,
    progress_tx: Option<mpsc::Sender<TransferProgress>>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<TransferSummary> {
    let start = Instant::now();
    let transfer_id = generate_transfer_id();

    if let Some(ref flag) = cancel_flag
        && flag.load(Ordering::Relaxed)
    {
        return Ok(TransferSummary {
            transfer_id,
            files_transferred: 0,
            bytes_transferred: 0,
            compressed_bytes_wire: 0,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            throughput_mb_s: 0.0,
            files_per_sec: 0.0,
            cancelled: true,
        });
    }

    // Step 1: Parallel pre-scan via `core-fs`.
    let paths_owned = paths.to_vec();
    let (item_names, planned_items, total_files, total_bytes) =
        tokio::task::spawn_blocking(move || plan_transfer(&paths_owned, respect_gitignore))
            .await
            .map_err(|e| NetError::TransferAborted {
                reason: format!("scan worker panicked: {e}"),
            })??;

    // Step 2: Connect QUIC client to peer.
    let bind_local: SocketAddr = if peer_addr.is_ipv4() {
        "0.0.0.0:0".parse().unwrap()
    } else {
        "[::]:0".parse().unwrap()
    };
    let mut endpoint = Endpoint::client(bind_local)?;
    endpoint.set_default_client_config(build_client_config()?);

    let conn = endpoint
        .connect(peer_addr, "fastfs.local")
        .map_err(|e| NetError::ConnectionFailed {
            peer: peer_addr.to_string(),
            reason: e.to_string(),
        })?
        .await
        .map_err(|e| NetError::ConnectionFailed {
            peer: peer_addr.to_string(),
            reason: e.to_string(),
        })?;

    // Step 3: Bidirectional control handshake (Offer -> Decision).
    let (mut send_bi, mut recv_bi) =
        conn.open_bi()
            .await
            .map_err(|e| NetError::TransferAborted {
                reason: format!("failed to open control stream: {e}"),
            })?;

    let offer = TransferOffer {
        transfer_id: transfer_id.clone(),
        sender_name: sender_name.to_string(),
        sender_os: std::env::consts::OS.to_string(),
        item_names,
        total_files,
        total_bytes,
        respect_gitignore,
    };
    write_frame(&mut send_bi, &offer).await?;

    let decision: TransferDecision = read_frame(&mut recv_bi).await?;
    if !decision.accepted {
        conn.close(VarInt::from_u32(0), b"rejected");
        return Err(NetError::Rejected(
            decision
                .reason
                .unwrap_or_else(|| "receiver declined transfer".to_string()),
        ));
    }

    // Step 4: Unidirectional data stream with on-the-fly Zstd (level 3) + tar streaming.
    let send_uni = conn
        .open_uni()
        .await
        .map_err(|e| NetError::TransferAborted {
            reason: format!("failed to open data stream: {e}"),
        })?;
    let wire_counter = Arc::new(AtomicU64::new(0));
    let counting = CountingWriter::new(send_uni, Arc::clone(&wire_counter));
    let encoder = ZstdEncoder::with_quality(counting, Level::Precise(3));

    let cancel_bg = cancel_flag.clone();
    let stream_res = tokio::task::spawn_blocking(move || {
        let bridge = SyncIoBridge::new(encoder);
        let mut tar_builder = tar::Builder::new(bridge);
        let mut files_sent = 0usize;
        let mut bytes_sent = 0u64;
        let mut last_emit_ms = 0u64;
        let mut cancelled = false;

        for item in &planned_items {
            if let Some(ref flag) = cancel_bg
                && flag.load(Ordering::Relaxed)
            {
                cancelled = true;
                break;
            }

            if item.is_dir {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(0o755);
                header.set_cksum();
                tar_builder.append_data(&mut header, &item.archive_rel, io::empty())?;
            } else {
                let mut f = File::open(&item.abs_path)?;
                tar_builder.append_file(&item.archive_rel, &mut f)?;
                files_sent += 1;
                bytes_sent += item.size_bytes;

                if let Some(ref tx) = progress_tx {
                    let elapsed = start.elapsed();
                    let now_ms = elapsed.as_millis() as u64;
                    if now_ms.saturating_sub(last_emit_ms) >= PROGRESS_INTERVAL_MS
                        || files_sent.is_multiple_of(PROGRESS_FILE_BATCH)
                    {
                        last_emit_ms = now_ms;
                        let _ = tx.try_send(TransferProgress {
                            files_copied: files_sent,
                            files_skipped: 0,
                            total_files,
                            bytes_copied: bytes_sent,
                            total_bytes,
                            current_file: item.archive_rel.to_string_lossy().into_owned(),
                            elapsed_ms: elapsed.as_secs_f64() * 1000.0,
                        });
                    }
                }
            }
        }

        if let Some(ref tx) = progress_tx {
            let _ = tx.try_send(TransferProgress {
                files_copied: files_sent,
                files_skipped: 0,
                total_files,
                bytes_copied: bytes_sent,
                total_bytes,
                current_file: String::new(),
                elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            });
        }

        tar_builder.finish()?;
        let bridge = tar_builder.into_inner()?;
        let encoder = bridge.into_inner();
        Ok::<_, io::Error>((encoder, files_sent, bytes_sent, cancelled))
    })
    .await
    .map_err(|e| NetError::TransferAborted {
        reason: format!("sender tar worker panicked: {e}"),
    })??;

    let (mut encoder, files_sent, bytes_sent, cancelled) = stream_res;

    if cancelled {
        conn.close(VarInt::from_u32(1), b"cancelled");
        let elapsed_secs = start.elapsed().as_secs_f64();
        return Ok(TransferSummary {
            transfer_id,
            files_transferred: files_sent,
            bytes_transferred: bytes_sent,
            compressed_bytes_wire: wire_counter.load(Ordering::Relaxed),
            elapsed_ms: elapsed_secs * 1000.0,
            throughput_mb_s: 0.0,
            files_per_sec: 0.0,
            cancelled: true,
        });
    }

    // Flush Zstd trailer and finish the underlying QUIC unidirectional stream
    // (`ZstdEncoder::shutdown` calls `poll_shutdown` on `quinn::SendStream`, which finishes it).
    encoder.shutdown().await?;
    let mut send_uni = encoder.into_inner().into_inner();
    let _ = send_uni.finish();

    // Step 5: Await receiver's completion ack on control stream.
    let ack: TransferSummary = read_frame(&mut recv_bi).await?;
    let _ = send_bi.finish();
    conn.close(VarInt::from_u32(0), b"done");

    let elapsed_secs = start.elapsed().as_secs_f64();
    let compressed_bytes_wire = wire_counter.load(Ordering::Relaxed);

    Ok(TransferSummary {
        transfer_id: ack.transfer_id,
        files_transferred: ack.files_transferred,
        bytes_transferred: ack.bytes_transferred,
        compressed_bytes_wire,
        elapsed_ms: elapsed_secs * 1000.0,
        throughput_mb_s: if elapsed_secs > 0.0 {
            (ack.bytes_transferred as f64 / 1_000_000.0) / elapsed_secs
        } else {
            0.0
        },
        files_per_sec: if elapsed_secs > 0.0 {
            ack.files_transferred as f64 / elapsed_secs
        } else {
            0.0
        },
        cancelled: false,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::{IpAddr, Ipv4Addr};

    use sha2::{Digest, Sha256};
    use tempfile::TempDir;

    use super::*;

    fn sha256_file(path: &Path) -> [u8; 32] {
        let mut f = File::open(path).expect("open file for sha256");
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf).expect("read");
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        hasher.finalize().into()
    }

    #[test]
    fn zip_slip_sanitizer_rejects_traversal_and_malicious_tar_archive() {
        assert!(sanitize_archive_path(Path::new("../escape.txt")).is_err());
        assert!(sanitize_archive_path(Path::new("foo/../../bar.txt")).is_err());
        assert!(sanitize_archive_path(Path::new("/etc/passwd")).is_err());
        assert_eq!(
            sanitize_archive_path(Path::new("./safe/nested/file.txt")).unwrap(),
            PathBuf::from("safe/nested/file.txt")
        );

        // Craft an actual raw tar archive containing a malicious `../escape.txt` header.
        let mut tar_bytes = Vec::new();
        {
            let mut header = tar::Header::new_gnu();
            let payload = b"pwned";
            header.set_size(payload.len() as u64);
            header.set_mode(0o644);
            // Write raw `../escape.txt` directly into the name field to bypass tar::Builder checks.
            let raw_name = b"../escape.txt";
            header.as_gnu_mut().unwrap().name[..raw_name.len()].copy_from_slice(raw_name);
            header.set_cksum();
            tar_bytes.extend_from_slice(header.as_bytes());
            tar_bytes.extend_from_slice(payload);
            // Pad to 512-byte tar block + 1024-byte EOF trailer.
            let pad = 512 - (payload.len() % 512);
            tar_bytes.extend(std::iter::repeat_n(0u8, pad + 1024));
        }

        let parent = TempDir::new().expect("create parent");
        let save_dir = parent.path().join("sandbox");
        fs::create_dir(&save_dir).expect("create sandbox");

        let dummy_offer = TransferOffer {
            transfer_id: "tx-test".to_string(),
            sender_name: "attacker".to_string(),
            sender_os: "linux".to_string(),
            item_names: vec!["bad".to_string()],
            total_files: 1,
            total_bytes: 5,
            respect_gitignore: false,
        };

        let err = unpack_tar_safely(
            io::Cursor::new(tar_bytes),
            &save_dir,
            &dummy_offer,
            None,
            Instant::now(),
        )
        .unwrap_err();
        assert!(
            matches!(err, NetError::SecurityViolation(_)),
            "expected SecurityViolation, got: {err:?}"
        );
        assert!(
            !parent.path().join("escape.txt").exists(),
            "Zip-Slip file must NOT be created outside save_dir"
        );
    }

    #[tokio::test]
    async fn quic_transfer_2000_tiny_files_and_2_large_files_matches_sha256() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");
        let payload_dir = src_tmp.path().join("dataset");
        fs::create_dir(&payload_dir).expect("create dataset");

        let mut rel_files = Vec::with_capacity(2002);

        // 2,000 tiny 1 KB files across 40 packages
        for pkg in 0..40usize {
            let dir = payload_dir.join(format!("pkg_{pkg:02}"));
            fs::create_dir(&dir).expect("create pkg");
            for f in 0..50usize {
                let rel = PathBuf::from(format!("dataset/pkg_{pkg:02}/file_{f:02}.dat"));
                let mut data = vec![0u8; 1024];
                for (i, b) in data.iter_mut().enumerate() {
                    *b = ((pkg * 19 + f * 7 + i) & 0xff) as u8;
                }
                fs::write(src_tmp.path().join(&rel), &data).expect("write tiny file");
                rel_files.push(rel);
            }
        }

        // 2 larger 5 MB files
        let bundles = payload_dir.join("bundles");
        fs::create_dir(&bundles).expect("create bundles");
        for b_idx in 0..2usize {
            let rel = PathBuf::from(format!("dataset/bundles/blob_{b_idx}.bin"));
            let mut file = File::create(src_tmp.path().join(&rel)).expect("create 5MB file");
            let chunk = vec![(0x3Cu8).wrapping_add(b_idx as u8); 1024 * 1024];
            for _ in 0..5 {
                file.write_all(&chunk).expect("write 1MB chunk");
            }
            rel_files.push(rel);
        }

        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let receiver = start_receiver(bind_addr, dst_tmp.path().to_path_buf(), true, None, None)
            .await
            .expect("start receiver");

        let summary = send_paths(
            receiver.local_addr(),
            "UnitTestSender",
            &[payload_dir],
            false,
            None,
            None,
        )
        .await
        .expect("send_paths succeeds");

        assert!(!summary.cancelled);
        assert_eq!(summary.files_transferred, 2002);
        assert_eq!(
            summary.bytes_transferred,
            (2000 * 1024 + 2 * 5 * 1024 * 1024) as u64
        );
        assert!(summary.compressed_bytes_wire > 0);

        for rel in &rel_files {
            let src_f = src_tmp.path().join(rel);
            let dst_f = dst_tmp.path().join(rel);
            assert!(dst_f.exists(), "missing received file: {dst_f:?}");
            assert_eq!(
                sha256_file(&src_f),
                sha256_file(&dst_f),
                "SHA-256 mismatch on {rel:?}"
            );
        }

        receiver.shutdown();
    }

    #[tokio::test]
    async fn quic_transfer_rejection_writes_zero_files() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");
        let sample = src_tmp.path().join("secret.txt");
        fs::write(&sample, "do-not-write").expect("write sample");

        let (req_tx, mut req_rx) = mpsc::channel::<IncomingTransferRequest>(4);
        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let receiver = start_receiver(
            bind_addr,
            dst_tmp.path().to_path_buf(),
            false,
            Some(req_tx),
            None,
        )
        .await
        .expect("start receiver");

        // Spawn responder that declines the offer.
        tokio::spawn(async move {
            if let Some(req) = req_rx.recv().await {
                assert_eq!(req.offer.sender_name, "DeclinedSender");
                req.respond(false);
            }
        });

        let err = send_paths(
            receiver.local_addr(),
            "DeclinedSender",
            &[sample],
            false,
            None,
            None,
        )
        .await
        .unwrap_err();

        assert!(
            matches!(err, NetError::Rejected(_)),
            "expected NetError::Rejected, got: {err:?}"
        );
        assert_eq!(
            fs::read_dir(dst_tmp.path()).expect("read dst").count(),
            0,
            "rejected transfer must write zero files"
        );
        receiver.shutdown();
    }

    #[tokio::test]
    async fn quic_transfer_honors_cancel_flag() {
        let src_tmp = TempDir::new().expect("create src");
        let dst_tmp = TempDir::new().expect("create dst");
        let sample = src_tmp.path().join("cancel_me.txt");
        fs::write(&sample, "payload").expect("write sample");

        let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let receiver = start_receiver(bind_addr, dst_tmp.path().to_path_buf(), true, None, None)
            .await
            .expect("start receiver");

        let cancel = Arc::new(AtomicBool::new(true));
        let summary = send_paths(
            receiver.local_addr(),
            "CancelledSender",
            &[sample],
            false,
            None,
            Some(cancel),
        )
        .await
        .expect("cancelled transfer returns Ok summary");

        assert!(summary.cancelled);
        assert_eq!(summary.files_transferred, 0);
        receiver.shutdown();
    }
}
