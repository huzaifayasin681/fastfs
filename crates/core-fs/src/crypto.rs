//! Authenticated file encryption (`.fastfs.enc`) using PBKDF2-HMAC-SHA256 + AES-256-GCM (`ring`).
//!
//! File format:
//! - 8 bytes: magic header `b"FASTFS01"`
//! - 16 bytes: random PBKDF2 salt
//! - 12 bytes: random AES-256-GCM nonce
//! - N + 16 bytes: ciphertext + 128-bit GCM authentication tag

use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};

use crate::{FsError, Result, deduplicate_path};

const MAGIC: &[u8; 8] = b"FASTFS01";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const PBKDF2_ITERS: u32 = 100_000;
const ENC_SUFFIX: &str = ".fastfs.enc";

fn derive_key(password: &str, salt: &[u8; SALT_LEN]) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(PBKDF2_ITERS).expect("non-zero iterations"),
        salt,
        password.as_bytes(),
        &mut key,
    );
    key
}

/// Encrypts `src` with `password` using AES-256-GCM and writes `<src>.fastfs.enc`.
pub fn encrypt_file(src: &Path, password: &str) -> Result<PathBuf> {
    if !src.is_file() {
        return Err(FsError::InvalidPath {
            path: src.to_path_buf(),
        });
    }
    if password.is_empty() {
        return Err(FsError::Unsupported("password cannot be empty".into()));
    }

    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut salt)
        .map_err(|_| FsError::Unsupported("CSPRNG salt generation failed".into()))?;
    rng.fill(&mut nonce_bytes)
        .map_err(|_| FsError::Unsupported("CSPRNG nonce generation failed".into()))?;

    let key_bytes = derive_key(password, &salt);
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| FsError::Unsupported("failed to initialize AES-256-GCM key".into()))?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);

    let mut data = fs::read(src)?;
    key.seal_in_place_append_tag(nonce, Aad::from(MAGIC.as_slice()), &mut data)
        .map_err(|_| FsError::Unsupported("encryption failed".into()))?;

    let mut out_bytes = Vec::with_capacity(MAGIC.len() + SALT_LEN + NONCE_LEN + data.len());
    out_bytes.extend_from_slice(MAGIC);
    out_bytes.extend_from_slice(&salt);
    out_bytes.extend_from_slice(&nonce_bytes);
    out_bytes.extend_from_slice(&data);

    let file_name =
        src.file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| FsError::InvalidPath {
                path: src.to_path_buf(),
            })?;
    let raw_out = src
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{file_name}{ENC_SUFFIX}"));
    let out_path = if raw_out.exists() {
        deduplicate_path(&raw_out)
    } else {
        raw_out
    };

    fs::write(&out_path, &out_bytes)?;
    Ok(out_path)
}

/// Decrypts a `.fastfs.enc` file with `password`, verifying authenticity before writing to disk.
pub fn decrypt_file(src: &Path, password: &str) -> Result<PathBuf> {
    if !src.is_file() {
        return Err(FsError::InvalidPath {
            path: src.to_path_buf(),
        });
    }
    let raw = fs::read(src)?;
    let header_len = MAGIC.len() + SALT_LEN + NONCE_LEN;
    if raw.len() < header_len + 16 || &raw[..MAGIC.len()] != MAGIC {
        return Err(FsError::Unsupported(
            "not a valid FastFS encrypted file".into(),
        ));
    }

    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&raw[MAGIC.len()..MAGIC.len() + SALT_LEN]);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(&raw[MAGIC.len() + SALT_LEN..header_len]);

    let key_bytes = derive_key(password, &salt);
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| FsError::Unsupported("failed to initialize AES-256-GCM key".into()))?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);

    let mut ciphertext = raw[header_len..].to_vec();
    let plaintext = key
        .open_in_place(nonce, Aad::from(MAGIC.as_slice()), &mut ciphertext)
        .map_err(|_| FsError::Unsupported("wrong password or corrupted encrypted file".into()))?;

    let file_name =
        src.file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| FsError::InvalidPath {
                path: src.to_path_buf(),
            })?;
    let restored_name = file_name
        .strip_suffix(ENC_SUFFIX)
        .unwrap_or(&format!("{file_name}.decrypted"))
        .to_string();
    let raw_out = src
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(restored_name);
    let out_path = if raw_out.exists() {
        deduplicate_path(&raw_out)
    } else {
        raw_out
    };

    fs::write(&out_path, plaintext)?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn encrypt_decrypt_roundtrip_and_wrong_password_rejection() {
        let dir = tempdir().expect("tempdir");
        let secret = dir.path().join("wallet.txt");
        fs::write(&secret, b"top-secret-fastfs-payload").expect("write");

        let enc_path = encrypt_file(&secret, "super-strong-pass").expect("encrypt");
        assert!(enc_path.to_string_lossy().ends_with(".fastfs.enc"));
        assert_ne!(
            fs::read(&enc_path).expect("read"),
            b"top-secret-fastfs-payload"
        );

        // Wrong password must fail authentication cleanly
        assert!(decrypt_file(&enc_path, "wrong-password").is_err());

        // Remove original so restored filename matches cleanly
        fs::remove_file(&secret).expect("rm");
        let dec_path = decrypt_file(&enc_path, "super-strong-pass").expect("decrypt");
        assert_eq!(dec_path, secret);
        assert_eq!(
            fs::read(&dec_path).expect("read"),
            b"top-secret-fastfs-payload"
        );
    }
}
