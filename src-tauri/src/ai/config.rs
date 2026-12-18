//! AI 各角色的 API 密钥：复用保险箱 VMK 加密落盘。
//!
//! v2 磁盘格式是信封 `{"version":2,"nonce":"...","ciphertext":"..."}`，明文为
//! `{"roles":{"chat":{"provider":...,"baseUrl":...,"apiKey":...}, ...}}`。
//! 读取仍兼容 v1 的扁平明文（视为 chat 角色）。AAD 固定为 `b"ai-config"`，
//! 与便签密文互不可替换。

use std::collections::HashMap;
use std::io;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::vault::Vault;
use crate::vault::crypto::VaultError;

/// 密钥文件，与便签目录同在数据根下。
pub const AI_FILE: &str = "ai.json.enc";

const VERSION: u32 = 2;
/// v1 只有 chat 一个角色，明文是扁平结构。
const V1_VERSION: u32 = 1;
const AAD: &[u8] = b"ai-config";
/// v1 只有 chat 角色。
const CHAT_ROLE: &str = "chat";

/// 聊天角色当前使用的密钥（仅存于内存或加密文件）。
#[derive(Clone)]
pub struct AiKey {
    pub provider: String,
    pub base_url: String,
    pub api_key: Zeroizing<String>,
}

impl AiKey {
    /// 密钥是否适用于 `provider` + `base_url`（忽略首尾空白与结尾 `/`）。
    pub fn matches(&self, provider: &str, base_url: &str) -> bool {
        self.provider == provider
            && normalize_base_url(&self.base_url) == normalize_base_url(base_url)
    }
}

/// trim 并去掉结尾的 `/`，让同一服务地址的写法在主键上等价。
pub fn normalize_base_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

#[derive(Debug, Error)]
pub enum AiKeyError {
    #[error("保险箱已锁定")]
    Locked,
    #[error("AI 密钥已损坏")]
    Corrupt,
    #[error("读写 AI 密钥失败：{0}")]
    Io(#[from] io::Error),
}

/// 磁盘信封：版本、GCM nonce 与密文都以 base64 存放。
#[derive(Serialize, Deserialize)]
struct AicFile {
    version: u32,
    nonce: String,
    ciphertext: String,
}

/// 加密前的明文结构；字段名与前端 camelCase 对齐。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlainKey {
    provider: String,
    base_url: String,
    api_key: String,
}

impl PlainKey {
    fn into_key(self) -> AiKey {
        AiKey {
            provider: self.provider,
            base_url: self.base_url,
            api_key: Zeroizing::new(self.api_key),
        }
    }
}

impl From<&AiKey> for PlainKey {
    fn from(key: &AiKey) -> Self {
        Self {
            provider: key.provider.clone(),
            base_url: key.base_url.clone(),
            api_key: key.api_key.as_str().to_owned(),
        }
    }
}

/// v2 明文：按角色存放的密钥。角色按需出现。
#[derive(Serialize, Deserialize)]
struct PlainRoles {
    roles: HashMap<String, PlainKey>,
}

/// 用保险箱 VMK 加密并原子写入 `root/ai.json.enc`。
pub fn save_stored(root: &Path, vault: &Vault, role: &str, key: &AiKey) -> Result<(), AiKeyError> {
    let mut roles = read_roles(root, vault)?.unwrap_or_default();
    roles.insert(role.to_string(), key.clone());
    write_roles(root, vault, &roles)
}

/// 读取指定角色的密钥。文件不存在或该角色未配置 → `Ok(None)`；
/// 保险箱锁定 → [`AiKeyError::Locked`]。
pub fn load_role(root: &Path, vault: &Vault, role: &str) -> Result<Option<AiKey>, AiKeyError> {
    Ok(read_roles(root, vault)?.and_then(|mut roles| roles.remove(role)))
}

/// Loads every stored role key with one decrypt. Used by the status read,
/// which used to decrypt `ai.json.enc` once per role.
pub fn load_roles(root: &Path, vault: &Vault) -> Result<HashMap<String, AiKey>, AiKeyError> {
    Ok(read_roles(root, vault)?.unwrap_or_default())
}

/// 删除某个角色的密钥；其他角色保留。全部清空后删除文件。
pub fn clear_stored(root: &Path, vault: &Vault, role: &str) -> Result<(), AiKeyError> {
    let Some(mut roles) = read_roles(root, vault)? else {
        return Ok(());
    };
    if roles.remove(role).is_none() {
        return Ok(());
    }
    if roles.is_empty() {
        match std::fs::remove_file(root.join(AI_FILE)) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.into()),
        }
    } else {
        write_roles(root, vault, &roles)
    }
}

/// 读取并解密全部角色。文件不存在 → `Ok(None)`。
fn read_roles(root: &Path, vault: &Vault) -> Result<Option<HashMap<String, AiKey>>, AiKeyError> {
    let raw = match std::fs::read(root.join(AI_FILE)) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let file: AicFile = serde_json::from_slice(&raw).map_err(|_| AiKeyError::Corrupt)?;
    // Reject unknown envelope versions before touching the crypto layer.
    if file.version != V1_VERSION && file.version != VERSION {
        return Err(AiKeyError::Corrupt);
    }
    let ciphertext = STANDARD
        .decode(file.ciphertext)
        .map_err(|_| AiKeyError::Corrupt)?;
    let plaintext = vault
        .decrypt_bytes(AAD, &file.nonce, &ciphertext)
        .map_err(map_vault_error)?;

    let roles = match file.version {
        V1_VERSION => {
            let plain: PlainKey =
                serde_json::from_slice(&plaintext).map_err(|_| AiKeyError::Corrupt)?;
            HashMap::from([(CHAT_ROLE.to_string(), plain.into_key())])
        }
        VERSION => {
            let plain: PlainRoles =
                serde_json::from_slice(&plaintext).map_err(|_| AiKeyError::Corrupt)?;
            plain
                .roles
                .into_iter()
                .map(|(role, key)| (role, key.into_key()))
                .collect()
        }
        _ => return Err(AiKeyError::Corrupt),
    };
    Ok(Some(roles))
}

/// 加密全部角色并以 v2 信封原子重写。
fn write_roles(
    root: &Path,
    vault: &Vault,
    roles: &HashMap<String, AiKey>,
) -> Result<(), AiKeyError> {
    let plain = PlainRoles {
        roles: roles
            .iter()
            .map(|(role, key)| (role.clone(), PlainKey::from(key)))
            .collect(),
    };
    let json = Zeroizing::new(
        serde_json::to_vec(&plain).map_err(|err| AiKeyError::Io(io::Error::other(err)))?,
    );
    let (nonce, ciphertext) = vault
        .encrypt_bytes(AAD, json.as_slice())
        .map_err(map_vault_error)?;
    let envelope = AicFile {
        version: VERSION,
        nonce,
        ciphertext: STANDARD.encode(ciphertext),
    };
    let data =
        serde_json::to_vec(&envelope).map_err(|err| AiKeyError::Io(io::Error::other(err)))?;

    std::fs::create_dir_all(root)?;
    let target = root.join(AI_FILE);
    // 与 NoteStore 相同的临时文件 + rename 原子写，避免同步盘读到半个文件。
    crate::fsutil::atomic_write(&target, &data).map_err(AiKeyError::Io)
}

fn map_vault_error(err: VaultError) -> AiKeyError {
    match err {
        VaultError::Locked => AiKeyError::Locked,
        VaultError::Io(err) => AiKeyError::Io(err),
        _ => AiKeyError::Corrupt,
    }
}

/// Re-encrypts `ai.json.enc` from the old VMK to the new one during vault key
/// rotation. Idempotent: a file already decryptable with the new key is kept.
pub fn rekey(root: &Path, old_vault: &Vault, new_vault: &Vault) -> Result<(), AiKeyError> {
    if !root.join(AI_FILE).exists() {
        return Ok(());
    }
    if read_roles(root, new_vault).is_ok() {
        return Ok(());
    }
    let Some(roles) = read_roles(root, old_vault)? else {
        return Ok(());
    };
    write_roles(root, new_vault, &roles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(provider: &str, base: &str, secret: &str) -> AiKey {
        AiKey {
            provider: provider.into(),
            base_url: base.into(),
            api_key: Zeroizing::new(secret.into()),
        }
    }

    #[test]
    fn stored_key_roundtrips_and_never_leaks_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://api.deepseek.com/v1", "sk-test-secret"),
        )
        .unwrap();
        let raw = std::fs::read_to_string(dir.path().join(AI_FILE)).unwrap();
        assert!(!raw.contains("sk-test-secret"));
        assert!(!raw.contains("apiKey"));
        let back = load_role(dir.path(), &vault, "chat").unwrap().unwrap();
        assert_eq!(back.api_key.as_str(), "sk-test-secret");
    }

    #[test]
    fn rekey_moves_stored_keys_to_the_new_vmk_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://api.deepseek.com/v1", "sk-rekey-secret"),
        )
        .unwrap();
        let old_vault = Vault::with_key(dir.path().to_path_buf(), vault.current_key().unwrap());
        let new_raw = crate::vault::crypto::random_key();
        let new_vault = Vault::with_key(dir.path().to_path_buf(), new_raw);
        rekey(dir.path(), &old_vault, &new_vault).unwrap();
        // Old VMK can no longer read the file; new VMK can.
        assert!(load_role(dir.path(), &old_vault, "chat").is_err());
        let back = load_role(dir.path(), &new_vault, "chat").unwrap().unwrap();
        assert_eq!(back.api_key.as_str(), "sk-rekey-secret");
        // Running again keeps the already-migrated file intact.
        rekey(dir.path(), &old_vault, &new_vault).unwrap();
        let again = load_role(dir.path(), &new_vault, "chat").unwrap().unwrap();
        assert_eq!(again.api_key.as_str(), "sk-rekey-secret");
    }

    #[test]
    fn stored_key_requires_unlocked_vault() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://api.deepseek.com/v1", "k"),
        )
        .unwrap();
        vault.lock();
        assert!(matches!(
            load_role(dir.path(), &vault, "chat"),
            Err(AiKeyError::Locked)
        ));
    }

    #[test]
    fn key_binding_normalizes_trailing_slashes() {
        let k = key("deepseek", "https://api.deepseek.com/v1/", "k");
        assert!(k.matches("deepseek", "https://api.deepseek.com/v1"));
        assert!(!k.matches("openai", "https://api.deepseek.com/v1"));
        assert!(!k.matches("deepseek", "https://evil.example/v1"));
    }

    #[test]
    fn clear_removes_the_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://api.deepseek.com/v1", "k"),
        )
        .unwrap();
        clear_stored(dir.path(), &vault, "chat").unwrap();
        assert!(!dir.path().join(AI_FILE).exists());
    }

    #[test]
    fn missing_file_loads_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        assert!(load_role(dir.path(), &vault, "chat").unwrap().is_none());
    }

    #[test]
    fn corrupt_envelope_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        std::fs::write(dir.path().join(AI_FILE), b"not json").unwrap();
        assert!(matches!(
            load_role(dir.path(), &vault, "chat"),
            Err(AiKeyError::Corrupt)
        ));
    }

    #[test]
    fn unsupported_envelope_version_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        let envelope = serde_json::json!({
            "version": VERSION + 1,
            "nonce": "",
            "ciphertext": "",
        });
        std::fs::write(dir.path().join(AI_FILE), envelope.to_string()).unwrap();
        assert!(matches!(
            load_role(dir.path(), &vault, "chat"),
            Err(AiKeyError::Corrupt)
        ));
    }

    #[test]
    fn clear_missing_file_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        clear_stored(dir.path(), &vault, "chat").unwrap();
    }

    #[test]
    fn saving_twice_overwrites_the_stored_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://api.deepseek.com/v1", "first"),
        )
        .unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://api.deepseek.com/v1", "second"),
        )
        .unwrap();
        let back = load_role(dir.path(), &vault, "chat").unwrap().unwrap();
        assert_eq!(back.api_key.as_str(), "second");
    }

    #[test]
    fn v1_flat_key_loads_as_the_chat_role() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        let plain = serde_json::json!({
            "provider": "deepseek",
            "baseUrl": "https://api.deepseek.com/v1",
            "apiKey": "sk-old",
        });
        let json = serde_json::to_vec(&plain).unwrap();
        let (nonce, ciphertext) = vault.encrypt_bytes(AAD, &json).unwrap();
        let envelope = serde_json::json!({
            "version": 1, "nonce": nonce,
            "ciphertext": STANDARD.encode(ciphertext),
        });
        std::fs::write(
            dir.path().join(AI_FILE),
            serde_json::to_vec(&envelope).unwrap(),
        )
        .unwrap();
        let chat = load_role(dir.path(), &vault, "chat").unwrap().unwrap();
        assert_eq!(chat.api_key.as_str(), "sk-old");
        assert!(
            load_role(dir.path(), &vault, "embedding")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn roles_are_stored_independently_and_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://a/v1", "sk-chat"),
        )
        .unwrap();
        save_stored(
            dir.path(),
            &vault,
            "embedding",
            &key("openai", "https://b/v1", "sk-embed"),
        )
        .unwrap();
        let raw = std::fs::read_to_string(dir.path().join(AI_FILE)).unwrap();
        assert!(!raw.contains("sk-chat"));
        assert!(!raw.contains("sk-embed"));
        assert_eq!(
            load_role(dir.path(), &vault, "chat")
                .unwrap()
                .unwrap()
                .api_key
                .as_str(),
            "sk-chat"
        );
        assert_eq!(
            load_role(dir.path(), &vault, "embedding")
                .unwrap()
                .unwrap()
                .api_key
                .as_str(),
            "sk-embed"
        );
    }

    #[test]
    fn clearing_one_role_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            "chat",
            &key("deepseek", "https://a/v1", "sk-chat"),
        )
        .unwrap();
        save_stored(
            dir.path(),
            &vault,
            "fast",
            &key("openai", "https://b/v1", "sk-fast"),
        )
        .unwrap();
        clear_stored(dir.path(), &vault, "fast").unwrap();
        assert!(load_role(dir.path(), &vault, "fast").unwrap().is_none());
        assert_eq!(
            load_role(dir.path(), &vault, "chat")
                .unwrap()
                .unwrap()
                .api_key
                .as_str(),
            "sk-chat"
        );
    }
}
