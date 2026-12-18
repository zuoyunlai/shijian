//! 保险箱的加密原语：Argon2id 派生 KEK、AES-256-GCM 包裹/加解密。
//!
//! 所有密钥材料都装在 [`Zeroizing`] 里，离开作用域时会自动清零。

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

/// Argon2id 代价参数。默认 64 MiB / 3 轮 / 1 并行度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KdfParams {
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_cost: 65536,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

/// 保险箱操作错误。`Display` 为中文，前端横幅直接展示。
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("密码错误")]
    WrongPassword,
    #[error("数据已损坏")]
    Corrupt,
    #[error("保险箱已锁定")]
    Locked,
    #[error("尚未设置保险箱密码")]
    NotConfigured,
    #[error("恢复密钥强度不足：请使用应用生成的恢复密钥")]
    WeakRecoveryKey,
    #[error("改密未完成：{remaining} 个配置副本写入失败，请重试")]
    PartialPasswordChange { remaining: usize },
    #[error("此保险箱绑定了恢复密钥；改密会轮换主密钥，请输入恢复密钥以重绑新密钥")]
    RecoveryKeyRequired,
    #[error("恢复密钥不正确，无法重绑新密钥")]
    WrongRecoveryKey,
    #[error("上一轮密钥轮换尚未完成：请重新解锁以自动完成恢复，完成前不能再次改密")]
    RotationPending,
    #[error("读写失败：{0}")]
    Io(#[from] std::io::Error),
}

fn cipher(key: &[u8; 32]) -> Result<Aes256Gcm, VaultError> {
    // 32 字节恰好是 AES-256 的密钥长度，长度检查不会失败。
    Aes256Gcm::new_from_slice(key).map_err(|_| VaultError::Corrupt)
}

/// Fills `bytes` with OS entropy.
///
/// `rand` 0.10 removed `OsRng`, which is the source it used; calling
/// `getrandom` directly keeps a dependency out of the crypto path. Failure
/// aborts: the previous code went through `OsRng::fill_bytes`, which panics
/// when the OS cannot supply randomness, so this is the same contract rather
/// than a new one.
fn fill_entropy(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("系统随机数不可用");
}

fn random_nonce() -> [u8; 12] {
    let mut nonce = [0u8; 12];
    fill_entropy(&mut nonce);
    nonce
}

/// 用密码与 salt 派生 32 字节的密钥加密密钥（KEK）。
pub fn derive_kek(
    password: &str,
    salt: &[u8; 16],
    params: &KdfParams,
) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let argon2 = Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        // 参数来自 vault.json，非法只可能是文件损坏。
        Params::new(params.m_cost, params.t_cost, params.p_cost, Some(32))
            .map_err(|_| VaultError::Corrupt)?,
    );
    let mut kek = Zeroizing::new([0u8; 32]);
    argon2
        .hash_password_into(password.as_bytes(), salt, kek.as_mut_slice())
        .map_err(|_| VaultError::Corrupt)?;
    Ok(kek)
}

/// 生成 16 字节随机 salt，用于 Argon2id 派生。
pub fn random_salt() -> [u8; 16] {
    let mut salt = [0u8; 16];
    fill_entropy(&mut salt);
    salt
}

/// 生成 32 字节随机密钥（保险箱主密钥 VMK 或将来其他用途）。
pub fn random_key() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    fill_entropy(key.as_mut_slice());
    key
}

/// Generates a recovery key: 24 random bytes in a grouped, typeable form.
///
/// The alphabet avoids characters that are easy to confuse (0/O, 1/I/L), so a
/// key written on paper and typed back in is not a coin flip. The groups make
/// it easy to check a copy by eye.
pub fn generate_recovery_key() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut bytes = Zeroizing::new([0u8; 24]);
    fill_entropy(bytes.as_mut_slice());
    let mut out = String::with_capacity(24 + 5);
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 && index % 6 == 0 {
            out.push('-');
        }
        out.push(ALPHABET[(*byte as usize) % ALPHABET.len()] as char);
    }
    out
}

/// Normalizes a typed recovery key: uppercase letters and digits only.
///
/// The generated key is grouped with hyphens and uppercase, but users type it
/// from paper with spaces, lowercase letters or no hyphens at all; deriving
/// from the raw input made a correct key fail as "wrong password".
pub fn normalize_recovery_key(raw: &str) -> String {
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

/// A 12-byte GCM nonce.
///
/// `Nonce` is a 12-byte array wrapper; `From<[u8; 12]>` is the supported
/// conversion now that `from_slice` is deprecated, and it cannot fail.
fn nonce_from(bytes: [u8; 12]) -> Nonce<aes_gcm::aead::consts::U12> {
    Nonce::from(bytes)
}

/// 用 KEK 包裹主密钥，返回随机 nonce 与密文（存入 vault.json）。
pub fn wrap_key(kek: &[u8; 32], key: &[u8; 32]) -> Result<([u8; 12], Vec<u8>), VaultError> {
    let nonce = random_nonce();
    let wrapped = cipher(kek)?
        .encrypt(&nonce_from(nonce), key.as_slice())
        // 定长输入下加密不会失败；失败只可能是实现/内存异常。
        .map_err(|_| VaultError::Corrupt)?;
    Ok((nonce, wrapped))
}

/// 用 KEK 解开被包裹的主密钥。GCM 认证失败即密码错误。
pub fn unwrap_key(
    kek: &[u8; 32],
    nonce: &[u8; 12],
    wrapped: &[u8],
) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let plaintext = Zeroizing::new(
        cipher(kek)?
            .decrypt(&nonce_from(*nonce), wrapped)
            .map_err(|_| VaultError::WrongPassword)?,
    );
    if plaintext.len() != 32 {
        return Err(VaultError::Corrupt);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(plaintext.as_slice());
    Ok(key)
}

/// 用 32 字节密钥以 AES-256-GCM 加密，返回随机 nonce 与密文。
pub fn encrypt(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<([u8; 12], Vec<u8>), VaultError> {
    let nonce = random_nonce();
    let ciphertext = cipher(key)?
        .encrypt(
            &nonce_from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| VaultError::Corrupt)?;
    Ok((nonce, ciphertext))
}

/// AES-256-GCM 解密；密文被篡改或密钥/AAD 不匹配时返回 [`VaultError::Corrupt`]。
pub fn decrypt(
    key: &[u8; 32],
    aad: &[u8],
    nonce: &[u8; 12],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let plaintext = cipher(key)?
        .decrypt(
            &nonce_from(*nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| VaultError::Corrupt)?;
    Ok(Zeroizing::new(plaintext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_unwrap_roundtrip() {
        let kek = derive_kek("correct horse", &[7u8; 16], &KdfParams::default()).unwrap();
        let key = random_key();
        let (nonce, wrapped) = wrap_key(&kek, &key).unwrap();
        let back = unwrap_key(&kek, &nonce, &wrapped).unwrap();
        assert_eq!(back.as_ref(), key.as_ref());
    }

    #[test]
    fn wrong_password_and_tampering_fail() {
        let salt = [1u8; 16];
        let kek = derive_kek("pw", &salt, &KdfParams::default()).unwrap();
        let other = derive_kek("pw2", &salt, &KdfParams::default()).unwrap();
        let key = random_key();
        let (nonce, wrapped) = wrap_key(&kek, &key).unwrap();
        assert!(matches!(
            unwrap_key(&other, &nonce, &wrapped),
            Err(VaultError::WrongPassword)
        ));
        let mut bad = wrapped.clone();
        bad[0] ^= 1;
        assert!(unwrap_key(&kek, &nonce, &bad).is_err());
    }

    #[test]
    fn aad_binds_ciphertext() {
        let key = random_key();
        let (n, ct) = encrypt(&key, b"note-a", b"secret").unwrap();
        assert_eq!(&*decrypt(&key, b"note-a", &n, &ct).unwrap(), b"secret");
        assert!(matches!(
            decrypt(&key, b"note-b", &n, &ct),
            Err(VaultError::Corrupt)
        ));
    }
}
