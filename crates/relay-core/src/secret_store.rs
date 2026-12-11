//! Master-key storage (DATABASE.md §5, DESIGN.md §6).
//!
//! The spec binds the AES-256-GCM master key to the host OS keychain
//! (`keyring` crate: macOS Keychain, Windows Credential Manager, Linux
//! Secret Service). This module defines the boundary as a trait so the
//! encryption code in `crypto.rs` never knows where the key lives.
//!
//! Honest limitation, recorded here rather than hidden: the `keyring`
//! crate cannot be fetched in this environment (crates.io is blocked by
//! the local proxy and no keychain daemon runs on this headless VM), so
//! the only store available in this build is `UnavailableKeychain`,
//! which refuses with a typed error. Tunnel profiles are therefore
//! stored **without secrets** (`secret_state = 'missing'` in
//! `tunnel_profiles`) and cannot start a tunnel until their secret is
//! imported on a machine with a working OS keychain. The UI says exactly
//! that; nothing here pretends a key is stored.
//!
//! When the `keyring` crate is available again, add a real
//! `KeychainStore` implementing this trait — the rest of the code
//! (`crypto.rs`, `tunnel.rs`, the Tauri commands) does not change.

use crate::crypto::MasterKey;

/// Errors from master-key storage. `KeychainUnavailable` is the honest
/// "no keychain here" case — callers must surface it, not work around it
/// by writing the key to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// No OS keychain is reachable from this build/environment.
    KeychainUnavailable(String),
    /// The keychain answered but the operation failed.
    KeychainFailed(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretError::KeychainUnavailable(msg) => write!(f, "OS keychain unavailable: {msg}"),
            SecretError::KeychainFailed(msg) => write!(f, "OS keychain failed: {msg}"),
        }
    }
}

impl std::error::Error for SecretError {}

/// A store for the single 32-byte master key (DATABASE.md §5 step 1).
/// Implementations must never write the key to a plaintext file.
pub trait MasterKeyStore {
    /// Return the stored master key, creating and storing a fresh one on
    /// first use. Fails with `SecretError` when no keychain is available.
    fn get_or_create_master_key(&self) -> Result<MasterKey, SecretError>;
}

/// The store available in this build: none. Every call fails with a
/// typed, explainable error instead of silently falling back to a file.
pub struct UnavailableKeychain;

impl MasterKeyStore for UnavailableKeychain {
    fn get_or_create_master_key(&self) -> Result<MasterKey, SecretError> {
        Err(SecretError::KeychainUnavailable(
            "no OS keychain is reachable from this build (the keyring \
             backend is not available offline and no keychain daemon is \
             running). Tunnel secrets are stored as 'missing' until the \
             profile is imported on a machine with a working keychain."
                .to_string(),
        ))
    }
}

/// In-memory master key, for unit tests only. The key lives only for the
/// duration of the test process and is never persisted — that is the
/// whole point: tests exercise encryption without touching any keychain.
#[cfg(test)]
pub struct MemoryKeyStore {
    key: std::sync::Mutex<Option<MasterKey>>,
}

#[cfg(test)]
impl MemoryKeyStore {
    pub fn new() -> Self {
        Self {
            key: std::sync::Mutex::new(None),
        }
    }
}

#[cfg(test)]
impl MasterKeyStore for MemoryKeyStore {
    fn get_or_create_master_key(&self) -> Result<MasterKey, SecretError> {
        let mut slot = self.key.lock().unwrap();
        if slot.is_none() {
            *slot = Some(crate::crypto::generate_master_key());
        }
        Ok(slot.unwrap())
    }
}

/// Encrypt a tunnel config (WireGuard `.conf` text or proxy URL) for
/// storage, using the master key from `store`. Returns
/// `(ciphertext, nonce)` for the `tunnel_profiles` columns.
/// Fails before touching the database when no keychain is available —
/// callers store the profile with `secret_state = 'missing'` instead.
pub fn encrypt_profile_secret(
    store: &dyn MasterKeyStore,
    plaintext: &str,
) -> Result<(Vec<u8>, [u8; 12]), SecretError> {
    let key = store.get_or_create_master_key()?;
    Ok(crate::crypto::encrypt_config(
        &key,
        plaintext.as_bytes(),
    ))
}

/// Decrypt a stored tunnel config. Fails honestly on a wrong key or
/// tampered data (see `crypto::decrypt_config`).
pub fn decrypt_profile_secret(
    store: &dyn MasterKeyStore,
    ciphertext: &[u8],
    nonce: &[u8; 12],
) -> Result<Vec<u8>, SecretError> {
    let key = store.get_or_create_master_key()?;
    crate::crypto::decrypt_config(&key, ciphertext, nonce)
        .map_err(|e| SecretError::KeychainFailed(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_keychain_fails_with_typed_error() {
        let store = UnavailableKeychain;
        let err = store.get_or_create_master_key().unwrap_err();
        assert!(matches!(err, SecretError::KeychainUnavailable(_)));
        assert!(err.to_string().contains("keychain"));
    }

    #[test]
    fn encrypt_fails_before_any_storage_when_keychain_unavailable() {
        let store = UnavailableKeychain;
        let err = encrypt_profile_secret(&store, "[Interface]\nPrivateKey = x\n").unwrap_err();
        assert!(matches!(err, SecretError::KeychainUnavailable(_)));
    }

    #[test]
    fn memory_store_round_trips_a_secret_for_tests() {
        let store = MemoryKeyStore::new();
        let (ct, nonce) = encrypt_profile_secret(&store, "my secret config").unwrap();
        let back = decrypt_profile_secret(&store, &ct, &nonce).unwrap();
        assert_eq!(back, b"my secret config");
        // The same store returns the same key on a second call.
        let (ct2, nonce2) = encrypt_profile_secret(&store, "second").unwrap();
        assert_eq!(
            decrypt_profile_secret(&store, &ct2, &nonce2).unwrap(),
            b"second"
        );
    }
}
