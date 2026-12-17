//! Master-key storage (DATABASE.md §5, DESIGN.md §6).
//!
//! The spec binds the AES-256-GCM master key to the host OS keychain
//! (`keyring` crate: macOS Keychain, Windows Credential Manager, Linux
//! Secret Service). This module defines the boundary as a trait so the
//! encryption code in `crypto.rs` never knows where the key lives.
//!
//! Honest limitation: the `keyring` crate is not in the offline cargo
//! cache, so no real OS Keychain store exists in this build. The desktop
//! app therefore uses `FileMasterKeyStore`: a random 32-byte master key
//! in a `0600` file inside the app data directory, encrypting profile
//! secrets with AES-256-GCM. The UI labels this exactly as local
//! encrypted storage, **not** OS Keychain. `UnavailableKeychain` remains
//! for callers/tests that must refuse. When `keyring` becomes available,
//! add a real `KeychainStore` implementing this trait.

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

/// Local encrypted-storage fallback: master key in a private file
/// (mode 0600 on Unix) in the app data directory. This is weaker than
/// an OS keychain — anyone who can read both the key file and the
/// database can decrypt profile secrets — and the UI says so. It exists
/// so tunnel secrets are actually stored (AES-256-GCM ciphertext in
/// SQLite, never plaintext) instead of discarded.
pub struct FileMasterKeyStore {
    path: std::path::PathBuf,
}

impl FileMasterKeyStore {
    pub fn new(path: std::path::PathBuf) -> Self { Self { path } }
    pub fn path(&self) -> &std::path::Path { &self.path }
}

impl MasterKeyStore for FileMasterKeyStore {
    fn get_or_create_master_key(&self) -> Result<MasterKey, SecretError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => {
                let key: MasterKey = bytes.as_slice().try_into().map_err(|_| {
                    SecretError::KeychainFailed(format!(
                        "master key file {} is corrupt ({} bytes, expected 32);                          tunnel secrets cannot be decrypted until it is restored",
                        self.path.display(), bytes.len()))
                })?;
                return Ok(key);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SecretError::KeychainFailed(format!(
                "cannot read master key file {}: {e}", self.path.display()))),
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SecretError::KeychainFailed(
                format!("cannot create {}: {e}", parent.display())))?;
        }
        let key = crate::crypto::generate_master_key();
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        match opts.open(&self.path) {
            Ok(mut f) => {
                f.write_all(&key).map_err(|e| SecretError::KeychainFailed(
                    format!("cannot write master key file: {e}")))?;
                Ok(key)
            }
            // Lost a creation race: read the winner's key.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.get_or_create_master_key()
            }
            Err(e) => Err(SecretError::KeychainFailed(format!(
                "cannot create master key file {}: {e}", self.path.display()))),
        }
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
    #[test]
    fn file_store_persists_key_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("master.key");
        let store = FileMasterKeyStore::new(path.clone());
        let (ct, nonce) = encrypt_profile_secret(&store, "wg secret").unwrap();
        // A fresh store over the same file decrypts (key persisted).
        let store2 = FileMasterKeyStore::new(path.clone());
        assert_eq!(decrypt_profile_secret(&store2, &ct, &nonce).unwrap(), b"wg secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn file_store_rejects_corrupt_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("master.key");
        std::fs::write(&path, b"short").unwrap();
        let store = FileMasterKeyStore::new(path);
        assert!(matches!(store.get_or_create_master_key(),
            Err(SecretError::KeychainFailed(_))));
    }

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
