//! AI 聊天角色的 API 密钥：复用保险箱 VMK 加密落盘。
//!
//! 磁盘格式是信封 `{"version":1,"nonce":"...","ciphertext":"..."}`，明文为
//! `{"provider":...,"baseUrl":...,"apiKey":...}`，AAD 固定为 `b"ai-config"`，
//! 与便签密文互不可替换。

use std::io;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::vault::Vault;
use crate::vault::crypto::VaultError;

/// 密钥文件，与便签目录同在数据根下。
pub const AI_FILE: &str = "ai.json.enc";

const VERSION: u32 = 1;
const AAD: &[u8] = b"ai-config";

/// 聊天角色当前使用的密钥（仅存于内存或加密文件）。
#[derive(Clone)]
pub struct AiKey {
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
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
    #[error("AI 密钥未配置")]
    NotConfigured,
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

/// 用保险箱 VMK 加密并原子写入 `root/ai.json.enc`。
pub fn save_stored(root: &Path, vault: &Vault, key: &AiKey) -> Result<(), AiKeyError> {
    let plain = PlainKey {
        provider: key.provider.clone(),
        base_url: key.base_url.clone(),
        api_key: key.api_key.clone(),
    };
    let json = serde_json::to_vec(&plain).map_err(|err| AiKeyError::Io(io::Error::other(err)))?;
    let (nonce, ciphertext) = vault.encrypt_bytes(AAD, &json).map_err(map_vault_error)?;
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
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

/// 读取并解密密钥。文件不存在 → `Ok(None)`；保险箱锁定 → [`AiKeyError::Locked`]。
pub fn load_stored(root: &Path, vault: &Vault) -> Result<Option<AiKey>, AiKeyError> {
    let raw = match std::fs::read(root.join(AI_FILE)) {
        Ok(raw) => raw,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let file: AicFile = serde_json::from_slice(&raw).map_err(|_| AiKeyError::Corrupt)?;
    if file.version != VERSION {
        return Err(AiKeyError::Corrupt);
    }
    let ciphertext = STANDARD
        .decode(file.ciphertext)
        .map_err(|_| AiKeyError::Corrupt)?;
    let plaintext = vault
        .decrypt_bytes(AAD, &file.nonce, &ciphertext)
        .map_err(map_vault_error)?;
    let plain: PlainKey = serde_json::from_slice(&plaintext).map_err(|_| AiKeyError::Corrupt)?;
    Ok(Some(AiKey {
        provider: plain.provider,
        base_url: plain.base_url,
        api_key: plain.api_key,
    }))
}

/// 删除密钥文件；文件本就不存在视为成功。
pub fn clear_stored(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(root.join(AI_FILE)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn map_vault_error(err: VaultError) -> AiKeyError {
    match err {
        VaultError::Locked => AiKeyError::Locked,
        VaultError::Io(err) => AiKeyError::Io(err),
        _ => AiKeyError::Corrupt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(provider: &str, base: &str, secret: &str) -> AiKey {
        AiKey {
            provider: provider.into(),
            base_url: base.into(),
            api_key: secret.into(),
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
            &key("deepseek", "https://api.deepseek.com/v1", "sk-test-secret"),
        )
        .unwrap();
        let raw = std::fs::read_to_string(dir.path().join(AI_FILE)).unwrap();
        assert!(!raw.contains("sk-test-secret"));
        assert!(!raw.contains("apiKey"));
        let back = load_stored(dir.path(), &vault).unwrap().unwrap();
        assert_eq!(back.api_key, "sk-test-secret");
    }

    #[test]
    fn stored_key_requires_unlocked_vault() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            &key("deepseek", "https://api.deepseek.com/v1", "k"),
        )
        .unwrap();
        vault.lock();
        assert!(matches!(
            load_stored(dir.path(), &vault),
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
            &key("deepseek", "https://api.deepseek.com/v1", "k"),
        )
        .unwrap();
        clear_stored(dir.path()).unwrap();
        assert!(!dir.path().join(AI_FILE).exists());
    }

    #[test]
    fn missing_file_loads_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        assert!(load_stored(dir.path(), &vault).unwrap().is_none());
    }

    #[test]
    fn corrupt_envelope_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        std::fs::write(dir.path().join(AI_FILE), b"not json").unwrap();
        assert!(matches!(
            load_stored(dir.path(), &vault),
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
            load_stored(dir.path(), &vault),
            Err(AiKeyError::Corrupt)
        ));
    }

    #[test]
    fn clear_missing_file_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        clear_stored(dir.path()).unwrap();
    }

    #[test]
    fn saving_twice_overwrites_the_stored_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new(dir.path().to_path_buf());
        vault.configure("pw").unwrap();
        save_stored(
            dir.path(),
            &vault,
            &key("deepseek", "https://api.deepseek.com/v1", "first"),
        )
        .unwrap();
        save_stored(
            dir.path(),
            &vault,
            &key("deepseek", "https://api.deepseek.com/v1", "second"),
        )
        .unwrap();
        let back = load_stored(dir.path(), &vault).unwrap().unwrap();
        assert_eq!(back.api_key, "second");
    }
}
