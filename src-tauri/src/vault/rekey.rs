//! Crash-safe VMK rotation journal.
//!
//! Changing the master password also rotates the vault master key (VMK) and
//! re-encrypts everything encrypted under it. Re-encrypting many files is not
//! one atomic operation, so the rotation first writes this journal: it carries
//! the old and new VMKs wrapped under each other, plus the prepared replacement
//! vault configs. After a crash, `Core::on_unlocked` resumes the migration
//! idempotently from whichever key the surviving config unlocks with, then
//! removes the journal.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::crypto::{VaultError, decrypt, encrypt};
use super::file::VaultFile;

/// Not named `vault*.json`: every such file is an unlock candidate.
pub const JOURNAL_FILE: &str = ".vault-rekey.json";
const JOURNAL_VERSION: u32 = 1;
const JOURNAL_AAD: &[u8] = b"shijian-vault-rekey-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedBlob {
    pub nonce: String,
    pub ciphertext: String,
}

impl SealedBlob {
    pub fn seal(key: &[u8; 32], plaintext: &[u8]) -> Result<Self, VaultError> {
        let (nonce, ciphertext) = encrypt(key, JOURNAL_AAD, plaintext)?;
        Ok(Self {
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        })
    }

    pub fn open(&self, key: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let nonce: [u8; 12] = STANDARD
            .decode(&self.nonce)
            .map_err(|_| VaultError::Corrupt)?
            .try_into()
            .map_err(|_| VaultError::Corrupt)?;
        let ciphertext = STANDARD
            .decode(&self.ciphertext)
            .map_err(|_| VaultError::Corrupt)?;
        decrypt(key, JOURNAL_AAD, &nonce, &ciphertext)
    }
}

/// A replacement vault config prepared before any file was touched.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedConfig {
    /// File name directly under the data root (never a path).
    pub file_name: String,
    pub file: VaultFile,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RekeyJournal {
    pub version: u32,
    pub vault_id: String,
    pub old_generation: u64,
    pub new_generation: u64,
    /// New VMK wrapped under the old VMK (lets an old-password unlock finish).
    pub new_key_by_old: SealedBlob,
    /// Old VMK wrapped under the new VMK (lets a new-password unlock finish).
    pub old_key_by_new: SealedBlob,
    pub configs: Vec<PreparedConfig>,
}

impl RekeyJournal {
    pub fn new(
        vault_id: String,
        old_generation: u64,
        new_generation: u64,
        old_vmk: &[u8; 32],
        new_vmk: &[u8; 32],
        configs: Vec<PreparedConfig>,
    ) -> Result<Self, VaultError> {
        Ok(Self {
            version: JOURNAL_VERSION,
            vault_id,
            old_generation,
            new_generation,
            new_key_by_old: SealedBlob::seal(old_vmk, new_vmk)?,
            old_key_by_new: SealedBlob::seal(new_vmk, old_vmk)?,
            configs,
        })
    }
}

pub fn journal_path(root: &Path) -> PathBuf {
    root.join(JOURNAL_FILE)
}

pub fn read_journal(root: &Path) -> Result<Option<RekeyJournal>, VaultError> {
    let path = journal_path(root);
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(VaultError::Io(err)),
    };
    let journal: RekeyJournal = serde_json::from_slice(&raw).map_err(|_| VaultError::Corrupt)?;
    if journal.version != JOURNAL_VERSION {
        return Err(VaultError::Corrupt);
    }
    for config in &journal.configs {
        let name = &config.file_name;
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || !name.starts_with("vault")
            || !name.ends_with(".json")
        {
            return Err(VaultError::Corrupt);
        }
    }
    Ok(Some(journal))
}

pub fn write_journal(root: &Path, journal: &RekeyJournal) -> Result<(), VaultError> {
    let bytes = serde_json::to_vec_pretty(journal).map_err(|_| VaultError::Corrupt)?;
    crate::fsutil::atomic_write(&journal_path(root), &bytes).map_err(VaultError::Io)
}

pub fn remove_journal(root: &Path) -> Result<(), VaultError> {
    match std::fs::remove_file(journal_path(root)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(VaultError::Io(err)),
    }
}
