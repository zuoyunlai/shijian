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
    /// The configuration file the current VMK came from. Recovery-key changes
    /// target this file only: a sync-conflict copy may belong to another vault
    /// and must not receive a recovery wrap for this VMK.
    active_config: Option<PathBuf>,
}

impl Vault {
    /// 指向 `root`，初始为锁定态，不读取任何文件。
    pub fn new(root: PathBuf) -> Vault {
        Vault {
            root,
            key: None,
            active_config: None,
        }
    }

    /// 在 `root/vault.json` 创建保险箱并立即解锁。
    ///
    /// R8：目录里已有任何 `vault*.json`（含网盘冲突副本）时拒绝，绝不覆盖既有
    /// 包裹的 VMK——新建 VMK 会让既有密文永久无法解开。
    pub fn configure(&mut self, password: &str) -> Result<(), VaultError> {
        if !file::find_configs(&self.root).is_empty() {
            return Err(VaultError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "vault.json 已存在，拒绝覆盖",
            )));
        }
        let path = self.root.join(VAULT_FILE);
        file::create(&path, password)?;
        self.unlock_at(&path, password)
    }

    /// 在 `root/vault.json` 创建保险箱并立即解锁，同时绑定一枚恢复密钥。
    ///
    /// 主密码与恢复密钥包裹的是同一把 VMK：主密码忘了，恢复密钥仍能打开
    /// 保险箱——否则「忘记密码」就是永久丢数据。
    pub fn configure_with_recovery(
        &mut self,
        password: &str,
        recovery_key: &str,
    ) -> Result<(), VaultError> {
        if !file::find_configs(&self.root).is_empty() {
            return Err(VaultError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "vault.json 已存在，拒绝覆盖",
            )));
        }
        let path = self.root.join(VAULT_FILE);
        file::create_with_recovery(&path, password, recovery_key)?;
        self.unlock_at(&path, password)
    }

    /// 用密码解开当前配置并持有 VMK。失败时不改动已有状态。
    ///
    /// 存在多个 `vault*.json`（网盘冲突）时按修改时间从新到旧尝试，使用第一个
    /// 能解开的文件；损坏或密码不符的副本会被跳过。
    pub fn unlock(&mut self, password: &str) -> Result<(), VaultError> {
        let configs = file::find_configs(&self.root);
        if configs.is_empty() {
            return Err(VaultError::NotConfigured);
        }
        let mut saw_wrong_password = false;
        let mut saw_corrupt = false;
        for path in configs {
            let file = match file::load(&path) {
                Ok(file) => file,
                Err(VaultError::Corrupt) => {
                    saw_corrupt = true;
                    continue;
                }
                Err(VaultError::NotConfigured) => continue,
                Err(err) => return Err(err),
            };
            // R7：先校验格式头，未知格式报 Corrupt，避免被误报成密码错误。
            if check_supported(&file).is_err() {
                saw_corrupt = true;
                continue;
            }
            match file::unwrap_vmk_with_recovery(&file, password) {
                Ok(vmk) => {
                    self.key = Some(vmk);
                    self.active_config = Some(path);
                    return Ok(());
                }
                Err(VaultError::WrongPassword) => saw_wrong_password = true,
                Err(VaultError::Corrupt) => saw_corrupt = true,
                Err(err) => return Err(err),
            }
        }
        if saw_wrong_password {
            Err(VaultError::WrongPassword)
        } else if saw_corrupt {
            Err(VaultError::Corrupt)
        } else {
            Err(VaultError::NotConfigured)
        }
    }

    /// 丢弃内存中的 VMK（[`Zeroizing`] 在 drop 时清零）。
    pub fn lock(&mut self) {
        self.key = None;
        self.active_config = None;
    }

    /// 重包裹 VMK 换用新密码。VMK 不变，已解锁状态保持有效。
    ///
    /// 冲突副本按修改时间从新到旧尝试，重包裹第一个能用旧密码解开的文件。
    pub fn change_password(&mut self, old: &str, new: &str) -> Result<(), VaultError> {
        let configs = file::find_configs(&self.root);
        if configs.is_empty() {
            return Err(VaultError::NotConfigured);
        }
        let mut last = VaultError::WrongPassword;
        let mut changed = 0usize;
        for path in configs {
            match file::change_password(&path, old, new) {
                // 旧密码能打开的每个副本都要重新包裹：留一个仍认旧密码的
                // 同步冲突副本，等于「新密码其实没保护住保险箱」。
                Ok(()) => changed += 1,
                Err(VaultError::WrongPassword) => last = VaultError::WrongPassword,
                Err(VaultError::Corrupt) => last = VaultError::Corrupt,
                Err(err) => return Err(err),
            }
        }
        if changed > 0 { Ok(()) } else { Err(last) }
    }

    /// Adds (or replaces) a recovery key on the configuration file that opened
    /// this vault. Requires an unlocked vault, because the VMK must be wrapped.
    ///
    /// Only the active file is touched: `vault*.json` conflict copies can belong
    /// to a different vault, and wrapping the current VMK into one of those
    /// would make its notes unreachable.
    pub fn add_recovery_key(&mut self, recovery_key: &str) -> Result<(), VaultError> {
        // `*self.key()?` 会在栈上复制一份裸 `[u8; 32]`，离开作用域时不会被擦除；
        // 用 `Zeroizing` 包裹，崩溃转储与换页里都不会留下第二份 VMK（#4）。
        let vmk = zeroize::Zeroizing::new(*self.key()?);
        let path = self
            .active_config
            .clone()
            .ok_or(VaultError::NotConfigured)?;
        file::add_recovery_key(&path, &vmk, recovery_key)
    }

    pub fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    /// 当前目录下是否存在 `vault*.json`。
    pub fn is_configured(&self) -> bool {
        file::find_config(&self.root).is_some()
    }

    /// 是否存在多个保险箱配置副本（网盘同步冲突）。
    pub fn has_multiple_configs(&self) -> bool {
        file::find_configs(&self.root).len() > 1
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
        let text =
            String::from_utf8(std::mem::take(&mut *plaintext)).map_err(|_| VaultError::Corrupt)?;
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
        self.active_config = Some(path.to_path_buf());
        Ok(())
    }
}

fn check_supported(file: &VaultFile) -> Result<(), VaultError> {
    let supported =
        file.version == SUPPORTED_VERSION && file.kdf == KDF_ALG && file.wrap_alg == WRAP_ALG;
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

    /// Sets a file's modification time (the std API replaced `filetime`).
    fn set_mtime(path: &std::path::Path, time: std::time::SystemTime) -> std::io::Result<()> {
        let file = std::fs::File::options().write(true).open(path)?;
        file.set_times(std::fs::FileTimes::new().set_modified(time))
    }

    #[test]
    fn a_recovery_key_can_be_added_and_used_to_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = Vault::new(dir.path().to_path_buf());
        v.configure("pw").unwrap();
        v.add_recovery_key("ABCDEF-GHJKMNPQ-RSTUVW-234567").unwrap();
        v.lock();
        v.unlock("abcdefghjkmnpqrstuvw234567").unwrap();
        assert!(v.is_unlocked());
    }

    #[test]
    fn lock_gates_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let mut v = Vault::new(dir.path().to_path_buf());
        assert!(matches!(
            v.encrypt_text(b"id", "x"),
            Err(VaultError::Locked)
        ));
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
        Vault::new(dir.path().to_path_buf())
            .configure("pw")
            .unwrap();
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
    fn configure_refuses_any_vault_config_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        // A sync-conflict copy (not the canonical name) still blocks setup:
        // a new VMK would make its ciphertext unrecoverable.
        std::fs::write(root.join("vault-2025.json"), b"{}").unwrap();
        let mut v = Vault::new(root);
        assert!(v.configure("pw").is_err());
        assert!(!v.is_unlocked());
    }

    #[test]
    fn unlock_skips_corrupt_newest_and_uses_decryptable_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        Vault::new(root.clone()).configure("pw").unwrap();

        let corrupt = root.join("vault (conflict).json");
        std::fs::write(&corrupt, b"not json").unwrap();
        let base =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let mtime = |secs: u64| base + std::time::Duration::from_secs(secs);
        set_mtime(&corrupt, mtime(20)).unwrap();
        set_mtime(&root.join(VAULT_FILE), mtime(10)).unwrap();

        let mut v = Vault::new(root.clone());
        v.unlock("pw").unwrap();
        assert!(v.is_unlocked());
        assert!(v.has_multiple_configs());

        // Wrong password is still reported as such, not as corruption.
        let mut wrong = Vault::new(root);
        assert!(matches!(
            wrong.unlock("bad"),
            Err(VaultError::WrongPassword)
        ));
    }

    #[test]
    fn unlock_uses_the_copy_that_matches_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        Vault::new(root.clone()).configure("ours").unwrap();

        // A newer vault copy wrapped with a different password.
        let other = root.join("vault-other.json");
        file::create(&other, "theirs").unwrap();
        let base =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let mtime = |secs: u64| base + std::time::Duration::from_secs(secs);
        set_mtime(&other, mtime(20)).unwrap();
        set_mtime(&root.join(VAULT_FILE), mtime(10)).unwrap();

        let mut v = Vault::new(root);
        v.unlock("ours").unwrap();
        assert!(v.is_unlocked());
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
