// Version history: one snapshot of a note's file, taken right before a body
// edit overwrites it.
//
// The snapshot is a byte copy of what was on disk (`store::snapshot_note`), not
// a re-serialized note, so an encrypted note keeps its ciphertext and the
// archive never holds plaintext the note itself does not.

use super::*;

/// Versions kept per note; the oldest beyond this are dropped.
pub const HISTORY_MAX_PER_NOTE: usize = 20;
/// Versions older than this are dropped.
pub const HISTORY_MAX_AGE_DAYS: u64 = 90;
/// Ceiling for the whole `.history` directory.
pub const HISTORY_MAX_TOTAL_BYTES: u64 = 200 * 1024 * 1024;

/// One retained version, as the history panel lists it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteVersion {
    /// File name inside `.history/{id}/`, the handle for read/delete.
    pub version: String,
    pub captured_at: String,
    pub size: u64,
}

/// One version's text, for read-only preview.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteVersionContent {
    pub version: String,
    pub captured_at: String,
    pub size: u64,
    /// Plaintext body, or an empty string when `locked` is true.
    pub body: String,
    pub encrypted: bool,
    pub locked: bool,
}

impl Core {
    /// Saves the note's current bytes under `.history/{id}/` before an edit
    /// overwrites them.
    ///
    /// Best effort: a snapshot that fails is reported and skipped. Refusing the
    /// save instead would block the user's edit over a backup they never asked
    /// for, which is the wrong trade — the note file is the thing being saved.
    pub(super) fn snapshot_before_write(&mut self, rel: &str, id: &str) {
        match self.store.snapshot_note(rel, id) {
            Ok(Some(_)) => {}
            Ok(None) => {}
            Err(err) => eprintln!("保存历史版本失败 {rel}: {err}"),
        }
    }

    /// Versions of the note at `rel`, newest first.
    pub fn note_history(&self, rel: &str) -> Result<Vec<NoteVersion>> {
        let id = self.note_id(rel)?;
        Ok(self
            .store
            .list_history(&id)
            .into_iter()
            .map(|version| NoteVersion {
                version: version.name,
                captured_at: time::rfc3339_from_system_time(version.captured_at),
                size: version.size,
            })
            .collect())
    }

    /// One version's text. A locked vault withholds an encrypted body the same
    /// way `record` does for the note itself.
    pub fn read_note_version(&self, rel: &str, version: &str) -> Result<NoteVersionContent> {
        let id = self.note_id(rel)?;
        // The current note decides the privacy boundary, not the snapshot's own
        // front matter: a plaintext version taken before the note was
        // encrypted must not stay readable while the vault is locked.
        let current_encrypted = self
            .store
            .load(rel)
            .map(|current| current.encrypted)
            .unwrap_or(false);
        let entry = self
            .store
            .list_history(&id)
            .into_iter()
            .find(|entry| entry.name == version)
            .ok_or_else(|| anyhow::anyhow!("历史版本不存在：{version}"))?;
        let note = self
            .store
            .read_history(&id, version)
            .with_context(|| format!("read history version {version}"))?;

        let unlocked = self.vault.is_unlocked();
        let mut locked = false;
        let body = if current_encrypted && !unlocked {
            locked = true;
            String::new()
        } else if note.encrypted {
            if unlocked {
                self.decrypt_note_body(&note)
                    .with_context(|| format!("decrypt history version {version}"))?
                    .to_string()
            } else {
                locked = true;
                String::new()
            }
        } else {
            note.body.clone()
        };

        Ok(NoteVersionContent {
            version: entry.name,
            captured_at: time::rfc3339_from_system_time(entry.captured_at),
            size: entry.size,
            body,
            encrypted: note.encrypted,
            locked,
        })
    }

    /// Re-encrypts every plaintext snapshot of one note with the current VMK.
    ///
    /// Snapshots are byte copies of the note at the time of each edit, so the
    /// ones taken before the note was encrypted still hold plaintext. Encrypting
    /// the note must therefore sweep its `.history/{id}` directory as well, or
    /// the "locked" body survives in an older version. Best effort: a version
    /// that cannot be parsed/written is left alone and retried on the next unlock.
    pub(super) fn encrypt_plaintext_history(&mut self, id: &str) -> usize {
        if !self.vault.is_unlocked() || !is_safe_id(id) {
            return 0;
        }
        let mut encrypted = 0;
        for version in self.store.list_history(id) {
            let Ok(mut note) = self.store.read_history(id, &version.name) else {
                continue;
            };
            if note.encrypted {
                continue;
            }
            let Ok((nonce, ciphertext)) = self.vault.encrypt_text(&note_aad_v2(id), &note.body)
            else {
                continue;
            };
            note.encrypted = true;
            note.secret = true;
            note.crypto = Some(NoteCrypto {
                alg: NOTE_CRYPTO_ALG.into(),
                nonce,
                aad_version: Some(NOTE_AAD_V2),
            });
            note.body = ciphertext;
            match self.store.save_history_note(id, &version.name, &note) {
                Ok(()) => encrypted += 1,
                Err(err) => eprintln!("加密历史版本失败 {id}/{}: {err}", version.name),
            }
        }
        encrypted
    }

    /// Deletes one version.
    pub fn delete_note_version(&self, rel: &str, version: &str) -> Result<()> {
        let id = self.note_id(rel)?;
        self.store
            .purge_history_entry(&id, version)
            .with_context(|| format!("delete history version {version}"))
    }

    /// Deletes every version of one note, returning how many went.
    pub fn clear_note_history(&self, rel: &str) -> Result<usize> {
        let id = self.note_id(rel)?;
        Ok(self.store.clear_history(&id))
    }

    /// Applies the retention limits; returns how many files were removed.
    /// Runs at startup and once an hour.
    pub fn purge_history(&mut self) -> usize {
        self.store.prune_history(
            HISTORY_MAX_PER_NOTE,
            HISTORY_MAX_AGE_DAYS,
            HISTORY_MAX_TOTAL_BYTES,
        )
    }

    /// Front-matter id of the note at `rel`, which names its history directory.
    fn note_id(&self, rel: &str) -> Result<String> {
        let note = self
            .store
            .load(rel)
            .with_context(|| format!("load note {rel}"))?;
        if !is_safe_id(&note.id) {
            anyhow::bail!("便签标识无效：{}", note.id);
        }
        Ok(note.id)
    }
}
