//! 保险箱运行时状态：内存中的 VMK、解锁/锁定，以及用 VMK 加解密文本与字节。
//!
//! 磁盘格式与密码生命周期在 [`super::file`]；本模块只负责运行时状态。锁定即丢弃
//! [`Zeroizing`] 里的 VMK，之后所有加解密返回 [`VaultError::Locked`]。

use std::io;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

use super::crypto::{VaultError, decrypt, encrypt};
use super::file::{self, VAULT_FILE, VaultFile};

const SUPPORTED_VERSION: u32 = 1;
const KDF_ALG: &str = "argon2id";
const WRAP_ALG: &str = "aes-256-gcm";

/// 单个数据目录的保险箱运行时状态。构造时不读文件；`root` 固定为初始目录。
pub struct Vault {
    root: PathBuf,
    key: Option<Zeroizing<[u8; 32]>>,
}

impl Vault {
    /// 指向 `root`，初始为锁定态，不读取任何文件。
    pub fn new(root: PathBuf) -> Vault {
        Vault { root, key: None }
    }

    /// 在 `root/vault.json` 创建保险箱并立即解锁。
    ///
    /// R8：`vault.json` 已存在时拒绝（返回 [`VaultError::Io`]，kind 为
    /// [`io::ErrorKind::AlreadyExists`]），绝不覆盖既有包裹的 VMK。
    pub fn configure(&mut self, password: &str) -> Result<(), VaultError> {
        let path = self.root.join(VAULT_FILE);
        if path.exists() {
            return Err(VaultError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "vault.json 已存在，拒绝覆盖",
            )));
        }
        file::create(&path, password)?;
        self.unlock_at(&path, password)
    }

    /// 用密码解开当前配置并持有 VMK。失败时不改动已有状态。
    pub fn unlock(&mut self, password: &str) -> Result<(), VaultError> {
        let path = file::find_config(&self.root).ok_or(VaultError::NotConfigured)?;
        self.unlock_at(&path, password)
    }

    /// 丢弃内存中的 VMK（[`Zeroizing`] 在 drop 时清零）。
    pub fn lock(&mut self) {
        self.key = None;
    }

    /// 重包裹 VMK 换用新密码。VMK 不变，已解锁状态保持有效。
    pub fn change_password(&mut self, old: &str, new: &str) -> Result<(), VaultError> {
        let path = file::find_config(&self.root).ok_or(VaultError::NotConfigured)?;
        file::change_password(&path, old, new)
    }

    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    /// 当前目录下是否存在 `vault*.json`。
    pub fn is_configured(&self) -> bool {
        file::find_config(&self.root).is_some()
    }

    /// 加密 UTF-8 文本，返回 `(nonce_b64, ciphertext_b64)`。
    pub fn encrypt_text(&self, aad: &[u8], text: &str) -> Result<(String, String), VaultError> {
        let (nonce, ciphertext) = encrypt(self.key()?, aad, text.as_bytes())?;
        Ok((STANDARD.encode(nonce), STANDARD.encode(ciphertext)))
    }

    /// 解密文本；密文、AAD 或 nonce 不匹配 → [`VaultError::Corrupt`]。
    pub fn decrypt_text(
        &self,
        aad: &[u8],
        nonce_b64: &str,
        ct_b64: &str,
    ) -> Result<Zeroizing<String>, VaultError> {
        // 锁定优先于输入校验：锁定时任何调用都报 Locked。
        let key = self.key()?;
        let nonce = decode_nonce(nonce_b64)?;
        let ciphertext = STANDARD.decode(ct_b64).map_err(|_| VaultError::Corrupt)?;
        let mut plaintext = decrypt(key, aad, &nonce, &ciphertext)?;
        // 直接拿走 Vec 的分配再包进 Zeroizing<String>，避免多留一份明文。
        let text = String::from_utf8(std::mem::take(&mut *plaintext))
            .map_err(|_| VaultError::Corrupt)?;
        Ok(Zeroizing::new(text))
    }

    /// 加密任意字节，返回 `(nonce_b64, ciphertext)`。
    pub fn encrypt_bytes(&self, aad: &[u8], bytes: &[u8]) -> Result<(String, Vec<u8>), VaultError> {
        let (nonce, ciphertext) = encrypt(self.key()?, aad, bytes)?;
        Ok((STANDARD.encode(nonce), ciphertext))
    }

    /// 解密任意字节。
    pub fn decrypt_bytes(
        &self,
        aad: &[u8],
        nonce_b64: &str,
        ct: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        // 锁定优先于输入校验：锁定时任何调用都报 Locked。
        let key = self.key()?;
        let nonce = decode_nonce(nonce_b64)?;
        decrypt(key, aad, &nonce, ct)
    }

    /// 数据目录切换后调用：丢弃旧 VMK 并回到锁定态。
    ///
    /// `root` 由构造时固定；切换到新目录需用新目录构造新的 `Vault`，本方法保证
    /// 旧目录的 VMK 不会继续留在内存里。
    pub fn reseed(&mut self) {
        self.lock();
    }

    fn key(&self) -> Result<&[u8; 32], VaultError> {
        self.key.as_deref().ok_or(VaultError::Locked)
    }

    fn unlock_at(&mut self, path: &Path, password: &str) -> Result<(), VaultError> {
        let file = file::load(path)?;
        // R7：先校验格式头，未知格式报 Corrupt，避免被误报成密码错误。
        check_supported(&file)?;
        let vmk = file::unwrap_vmk(&file, password)?;
        self.key = Some(vmk);
        Ok(())
    }
}

fn check_supported(file: &VaultFile) -> Result<(), VaultError> {
    let supported = file.version == SUPPORTED_VERSION
        && file.kdf == KDF_ALG
        && file.wrap_alg == WRAP_ALG;
    if supported {
        Ok(())
    } else {
        Err(VaultError::Corrupt)
    }
}

fn decode_nonce(encoded: &str) -> Result<[u8; 12], VaultError> {
    let bytes = STANDARD.decode(encoded).map_err(|_| VaultError::Corrupt)?;
    bytes.try_into().map_err(|_| VaultError::Corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_gates_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = Vault::new(dir.path().to_path_buf());
        assert!(matches!(v.encrypt_text(b"id", "x"), Err(VaultError::Locked)));
        v.configure("pw").unwrap();
        assert!(v.is_unlocked());
        let (n, c) = v.encrypt_text(b"id", "hello").unwrap();
        assert!(matches!(
            v.decrypt_text(b"wrong", &n, &c),
            Err(VaultError::Corrupt)
        ));
        assert_eq!(&*v.decrypt_text(b"id", &n, &c).unwrap(), "hello");
        v.lock();
        assert!(!v.is_unlocked());
        assert!(matches!(
            v.decrypt_text(b"id", &n, &c),
            Err(VaultError::Locked)
        ));
    }

    #[test]
    fn unlock_existing_and_reseed() {
        let dir = tempfile::tempdir().unwrap();
        Vault::new(dir.path().to_path_buf()).configure("pw").unwrap();
        let mut v = Vault::new(dir.path().to_path_buf());
        assert!(!v.is_unlocked());
        assert!(matches!(v.unlock("bad"), Err(VaultError::WrongPassword)));
        v.unlock("pw").unwrap();
        v.reseed();
        assert!(!v.is_unlocked());
    }

    #[test]
    fn unlock_rejects_unknown_format_before_deriving_kek() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(VAULT_FILE);
        let mut json = serde_json::json!({
            "version": 2,
            "kdf": "argon2id",
            "kdfParams": { "mCost": 65_536, "tCost": 3, "pCost": 1 },
            "salt": STANDARD.encode([0u8; 16]),
            "wrapAlg": "aes-256-gcm",
            "wrapNonce": STANDARD.encode([0u8; 12]),
            "wrappedKey": STANDARD.encode([0u8; 48]),
        });
        let mut v = Vault::new(dir.path().to_path_buf());

        // 版本未知：即使密码错误也必须报 Corrupt（说明没有走到解包）。
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(matches!(v.unlock("anything"), Err(VaultError::Corrupt)));

        // 未知 KDF / 包裹算法同样拒绝。
        json["version"] = serde_json::json!(1);
        json["kdf"] = serde_json::json!("argon2d");
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(matches!(v.unlock("anything"), Err(VaultError::Corrupt)));

        json["kdf"] = serde_json::json!("argon2id");
        json["wrapAlg"] = serde_json::json!("chacha20poly1305");
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(matches!(v.unlock("anything"), Err(VaultError::Corrupt)));
        assert!(!v.is_unlocked());
    }

    #[test]
    fn configure_refuses_to_overwrite_existing_vault() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        Vault::new(root.clone()).configure("first").unwrap();
        let path = root.join(VAULT_FILE);
        let before = std::fs::read(&path).unwrap();

        let mut v = Vault::new(root.clone());
        assert!(v.configure("second").is_err());
        assert!(!v.is_unlocked());
        // vault.json 原封不动，原密码仍可解锁。
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let mut again = Vault::new(root);
        again.unlock("first").unwrap();
    }

    #[test]
    fn bytes_roundtrip_and_locked_gate() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = Vault::new(dir.path().to_path_buf());
        assert!(matches!(
            v.encrypt_bytes(b"file", b"data"),
            Err(VaultError::Locked)
        ));
        v.configure("pw").unwrap();
        let payload = [0u8, 1, 2, 255, 254, 0, 42];
        let (nonce, ciphertext) = v.encrypt_bytes(b"file", &payload).unwrap();
        assert_eq!(STANDARD.decode(&nonce).unwrap().len(), 12);
        assert_eq!(
            &*v.decrypt_bytes(b"file", &nonce, &ciphertext).unwrap(),
            &payload
        );
        assert!(matches!(
            v.decrypt_bytes(b"other", &nonce, &ciphertext),
            Err(VaultError::Corrupt)
        ));
        // 非法的 base64 nonce 也是 Corrupt。
        assert!(matches!(
            v.decrypt_bytes(b"file", "not base64!", &ciphertext),
            Err(VaultError::Corrupt)
        ));
    }

    #[test]
    fn text_uses_standard_base64_and_handles_unicode() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = Vault::new(dir.path().to_path_buf());
        v.configure("密码").unwrap();
        let (nonce, ciphertext) = v.encrypt_text(b"id", "你好，拾笺").unwrap();
        assert_eq!(STANDARD.decode(&nonce).unwrap().len(), 12);
        assert_eq!(
            &*v.decrypt_text(b"id", &nonce, &ciphertext).unwrap(),
            "你好，拾笺"
        );
    }
}
