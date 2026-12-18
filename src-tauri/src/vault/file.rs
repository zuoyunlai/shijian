//! `vault.json` 的磁盘格式与密码生命周期：创建、加载、校验、重包裹、定位。
//!
//! 文件里只有公开参数与被包裹的主密钥（VMK），不含密码或 KEK。运行时的锁定状态
//! 属于 `vault::state`，不在本模块。

use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::crypto::{
    KdfParams, VaultError, derive_kek, normalize_recovery_key, random_key, random_salt, unwrap_key,
    wrap_key,
};

/// 数据目录根下的保险箱配置文件名。
pub const VAULT_FILE: &str = "vault.json";

const KDF_ALG: &str = "argon2id";
const WRAP_ALG: &str = "aes-256-gcm";
/// 包裹后的 VMK：32B 密钥 + 16B GCM tag。
const WRAPPED_KEY_LEN: usize = 32 + 16;

/// `vault.json` 的磁盘格式，键名与设计 §7.2 一致。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultFile {
    pub version: u32,
    pub kdf: String,
    pub kdf_params: KdfParams,
    /// base64(16B)
    pub salt: String,
    pub wrap_alg: String,
    /// base64(12B)
    pub wrap_nonce: String,
    /// base64(48B = 32B VMK + 16B tag)
    pub wrapped_key: String,
    /// A second wrapping of the same VMK, opened by a recovery key instead of
    /// the master password. It is the user's way back in when the password is
    /// forgotten — without it, a forgotten password is permanent data loss.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<RecoveryWrap>,
    /// 保险箱身份：同一套密文的所有配置副本共享同一个 id。目录里
    /// 来自另一套保险箱的冲突副本（不同 id / 不同 VMK）不会被改密或采用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<String>,
    /// 配置代次：每次改密或轮换恢复密钥都会 +1，并与 `.vault-meta.json`
    /// 中的权威代次比对，旧配置副本（云盘回滚/旧备份）无法再解锁。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

/// The recovery key's own wrapping of the VMK.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryWrap {
    /// base64(16B)
    pub salt: String,
    /// base64(12B)
    pub wrap_nonce: String,
    /// base64(48B = 32B VMK + 16B tag)
    pub wrapped_key: String,
    /// 派生恢复密钥 KEK 所用的 KDF 参数，独立于主密码的参数（V6）。
    ///
    /// 旧文件没有该字段（`None`），解开时回退到 `file.kdf_params`；修改主密码会
    /// 把旧文件的当前参数补记进来，使恢复密钥在主密码参数被重置后仍可用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf_params: Option<KdfParams>,
}

/// 生成随机 salt 与 VMK，用密码派生的 KEK 包裹后原子写入 `path`。
pub fn create(path: &Path, password: &str) -> Result<(), VaultError> {
    let vmk = random_key();
    seal(path, password, &vmk, KdfParams::default(), None)
}

/// Creates the vault with a master password **and** a recovery key.
///
/// Both wrap the same VMK, so either one can open the vault; losing the
/// password no longer means losing every encrypted note.
pub fn create_with_recovery(
    path: &Path,
    password: &str,
    recovery_key: &str,
) -> Result<(), VaultError> {
    let vmk = random_key();
    let params = KdfParams::default();
    let recovery = wrap_with_recovery_key(recovery_key, &vmk, &params)?;
    seal(path, password, &vmk, params, Some(recovery))
}

/// 恢复密钥归一化后的最短长度（生成的密钥恰好 24 位）。
const MIN_RECOVERY_KEY_LEN: usize = 24;
/// 恢复密钥生成字母表（排除易混淆的 0/O/1/I/L）。
const RECOVERY_ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// 校验恢复密钥强度：归一化后必须非空、达到最短长度，且全部字符出自生成字母表。
///
/// 只在包裹（创建/添加）时校验：解锁时不校验，避免旧库或历史密钥被锁在库外。
fn validate_recovery_key(normalized: &str) -> Result<(), VaultError> {
    if normalized.is_empty()
        || normalized.chars().count() < MIN_RECOVERY_KEY_LEN
        || !normalized.chars().all(|c| RECOVERY_ALPHABET.contains(c))
    {
        return Err(VaultError::WeakRecoveryKey);
    }
    Ok(())
}

/// Wraps the VMK under a recovery key of its own.
fn wrap_with_recovery_key(
    recovery_key: &str,
    vmk: &[u8; 32],
    params: &KdfParams,
) -> Result<RecoveryWrap, VaultError> {
    let salt = random_salt();
    // 规范化后的恢复密钥本身就是派生 KEK 的密钥材料，用 `Zeroizing` 持有，
    // 函数返回时自动擦除，不在堆上留下明文副本（#4）。
    let normalized = Zeroizing::new(normalize_recovery_key(recovery_key));
    // 全符号输入（"-----"）normalize 后为空，短弱密钥熵不足：都在派生前拒绝（V4）。
    validate_recovery_key(normalized.as_str())?;
    let kek = derive_kek(normalized.as_str(), &salt, params)?;
    let (nonce, wrapped) = wrap_key(&kek, vmk)?;
    Ok(RecoveryWrap {
        salt: STANDARD.encode(salt),
        wrap_nonce: STANDARD.encode(nonce),
        wrapped_key: STANDARD.encode(wrapped),
        // 恢复密钥自带参数：主密码改密重置 KDF 后仍能解开（V6）。
        kdf_params: Some(*params),
    })
}

/// 读取并解析 `path`。
///
/// 文件不存在 → [`VaultError::NotConfigured`]；JSON 损坏或 KDF 参数越界 →
/// [`VaultError::Corrupt`]。
pub fn load(path: &Path) -> Result<VaultFile, VaultError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(VaultError::NotConfigured);
        }
        Err(err) => return Err(VaultError::Io(err)),
    };
    let file: VaultFile = serde_json::from_slice(&bytes).map_err(|_| VaultError::Corrupt)?;
    // R6：参数来自不可信文件，先卡死范围，避免篡改的配置在解锁时耗尽内存。
    validate_kdf_params(&file.kdf_params)?;
    if let Some(params) = file
        .recovery
        .as_ref()
        .and_then(|wrap| wrap.kdf_params.as_ref())
    {
        validate_kdf_params(params)?;
    }
    Ok(file)
}

/// 用密码解出被包裹的 VMK。密码错误 → [`VaultError::WrongPassword`]。
pub fn unwrap_vmk(file: &VaultFile, password: &str) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let salt: [u8; 16] = decode_fixed(&file.salt)?;
    let nonce: [u8; 12] = decode_fixed(&file.wrap_nonce)?;
    let wrapped = STANDARD
        .decode(&file.wrapped_key)
        .map_err(|_| VaultError::Corrupt)?;
    if wrapped.len() != WRAPPED_KEY_LEN {
        return Err(VaultError::Corrupt);
    }
    let kek = derive_kek(password, &salt, &file.kdf_params)?;
    unwrap_key(&kek, &nonce, &wrapped)
}

/// Opens the vault with either the master password or the recovery key.
///
/// The master password is tried first; the recovery key only gets a turn when
/// it does not fit, so a wrong password never silently opens the vault
/// through the other door.
pub fn unwrap_vmk_with_recovery(
    file: &VaultFile,
    candidate: &str,
) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    match unwrap_vmk(file, candidate) {
        Ok(vmk) => Ok(vmk),
        Err(VaultError::WrongPassword) => unwrap_recovery_only(file, candidate),
        Err(err) => Err(err),
    }
}

/// Opens the vault through the recovery-key wrap only (never the password
/// wrap), so a rotation can verify the recovery key against the old VMK.
pub fn unwrap_recovery_only(
    file: &VaultFile,
    recovery_key: &str,
) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let Some(recovery) = &file.recovery else {
        return Err(VaultError::WrongPassword);
    };
    let salt: [u8; 16] = decode_fixed(&recovery.salt)?;
    let nonce: [u8; 12] = decode_fixed(&recovery.wrap_nonce)?;
    let wrapped = STANDARD
        .decode(&recovery.wrapped_key)
        .map_err(|_| VaultError::Corrupt)?;
    if wrapped.len() != WRAPPED_KEY_LEN {
        return Err(VaultError::Corrupt);
    }
    // 恢复密钥用自己记录的 KDF 参数派生，缺省（旧文件）回退到文件当前参数（V6）。
    // 该参数同样来自不可信文件，必须与顶层参数走同一套范围校验，
    // 否则被篡改的 tCost/mCost 会让一次解锁永远跑不完。
    let params = recovery.kdf_params.unwrap_or(file.kdf_params);
    validate_kdf_params(&params)?;
    // 同 wrap_with_recovery_key：规范化结果是密钥材料，用 `Zeroizing` 擦除（#4）。
    let normalized = Zeroizing::new(normalize_recovery_key(recovery_key));
    let kek = derive_kek(normalized.as_str(), &salt, &params)?;
    unwrap_key(&kek, &nonce, &wrapped)
}

/// 改密第一阶段：解出 VMK 并**在内存中**生成新文件内容，不写盘。
///
/// VMK 保持不变，因此已有密文无需重新加密；`old` 也可以是恢复密钥。逐个副本
/// 「解包→写盘」在第二个副本写失败时会留下分裂状态：一部分副本认新密码、其余
/// 仍认旧密码，用户既可能被旧副本挡在门外，也可能以为改成了而实际没有（#5）。
/// 因此先把每个能解开的副本都在内存里准备好，全部成功后再逐个原子写入。
#[cfg(test)]
pub fn prepare_password_change(path: &Path, old: &str, new: &str) -> Result<VaultFile, VaultError> {
    let file = load(path)?;
    let vmk = unwrap_vmk_with_recovery(&file, old)?;
    // The recovery key wraps the VMK independently of the master password, so
    // changing the password must carry it over untouched. 旧文件的 recovery 没有
    // 自带 kdf_params（V6 之前），它是按改密前的 file.kdf_params 派生的：在主
    // 密码参数被重置为默认值之前，把原参数补记到 recovery 上，改密后恢复密钥才
    // 能继续解开。
    let recovery = file.recovery.map(|mut recovery| {
        if recovery.kdf_params.is_none() {
            recovery.kdf_params = Some(file.kdf_params);
        }
        recovery
    });
    let mut next = build_file(new, &vmk, KdfParams::default(), recovery)?;
    next.vault_id = file.vault_id.clone();
    next.generation = file.generation;
    Ok(next)
}

/// 改密第二阶段：把第一阶段准备好的内容原子写入该副本。
#[cfg(test)]
pub fn commit_password_change(path: &Path, prepared: &VaultFile) -> Result<(), VaultError> {
    store(path, prepared)
}

/// Wraps the currently unlocked VMK under a new recovery key.
///
/// Used to add a recovery key to an existing vault, or to rotate it. The
/// caller must already hold the VMK; `Vault` chooses the configuration file.
#[cfg(test)]
pub fn add_recovery_key(path: &Path, vmk: &[u8; 32], recovery_key: &str) -> Result<(), VaultError> {
    add_recovery_key_at(path, vmk, recovery_key, None)
}

/// 同 [`add_recovery_key`]，可选写入新的配置代次（轮换恢复密钥时调用）。
pub fn add_recovery_key_at(
    path: &Path,
    vmk: &[u8; 32],
    recovery_key: &str,
    generation: Option<u64>,
) -> Result<(), VaultError> {
    let mut file = load(path)?;
    file.recovery = Some(wrap_with_recovery_key(recovery_key, vmk, &file.kdf_params)?);
    if let Some(generation) = generation {
        file.generation = Some(generation);
    }
    store(path, &file)
}

/// Builds a rotated vault config for `new_password` and `new_vmk`.
///
/// `old_file` only supplies the vault identity, whether a recovery key was
/// bound, and its legacy KDF parameters (used when the recovery wrap lacked
/// its own). If a recovery key is bound, the caller must supply it so the new
/// VMK can be wrapped for recovery too; otherwise the recovery key would stop
/// working after the rotation.
pub fn build_rotated_file(
    old_file: &VaultFile,
    new_password: &str,
    new_vmk: &[u8; 32],
    recovery_key: Option<&str>,
    old_vmk: &[u8; 32],
) -> Result<VaultFile, VaultError> {
    let recovery = if old_file.recovery.is_some() {
        let Some(recovery_key) = recovery_key.map(str::trim).filter(|key| !key.is_empty()) else {
            return Err(VaultError::RecoveryKeyRequired);
        };
        let opened = unwrap_recovery_only(old_file, recovery_key)
            .map_err(|_| VaultError::WrongRecoveryKey)?;
        let mut diff = 0u8;
        for index in 0..32 {
            diff |= opened[index] ^ old_vmk[index];
        }
        if diff != 0 {
            return Err(VaultError::WrongRecoveryKey);
        }
        Some(wrap_with_recovery_key(
            recovery_key,
            new_vmk,
            &old_file.kdf_params,
        )?)
    } else {
        None
    };
    let mut file = build_file(new_password, new_vmk, KdfParams::default(), recovery)?;
    file.vault_id = old_file.vault_id.clone();
    file.generation = old_file.generation;
    Ok(file)
}

/// Writes a prepared vault config atomically (used by rotation commit/resume).
pub(crate) fn write_config(path: &Path, file: &VaultFile) -> Result<(), VaultError> {
    store(path, file)
}

/// 生成新的保险箱身份（16 字节随机数的十六进制形式）。
pub fn new_vault_id() -> String {
    let key = random_key();
    let mut id = String::with_capacity(32);
    for byte in key.iter().take(16) {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

/// 给面向旧版本写出的配置文件补上身份与代次（不加密封装）。
pub fn stamp_identity(path: &Path, vault_id: &str, generation: u64) -> Result<(), VaultError> {
    let mut file = load(path)?;
    file.vault_id = Some(vault_id.to_owned());
    file.generation = Some(generation);
    store(path, &file)
}

/// Every `vault*.json` in `dir`, newest first. Sync-conflict copies from cloud
/// drives can leave more than one; the vault tries them in this order and uses
/// the first one the password opens.
pub fn find_configs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut configs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| {
            let path = entry.path();
            let is_vault_json = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("vault") && name.ends_with(".json"));
            is_vault_json && path.is_file()
        })
        .filter_map(|entry| {
            let modified = entry.metadata().and_then(|meta| meta.modified()).ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    configs.sort_by_key(|a| std::cmp::Reverse(a.0));
    configs.into_iter().map(|(_, path)| path).collect()
}

/// 在目录中查找最新的 `vault*.json`（按修改时间）。不存在返回 `None`。
pub fn find_config(dir: &Path) -> Option<PathBuf> {
    find_configs(dir).into_iter().next()
}

/// 生成新 salt、派生 KEK、包裹 VMK，并原子写入。
fn seal(
    path: &Path,
    password: &str,
    vmk: &[u8; 32],
    params: KdfParams,
    recovery: Option<RecoveryWrap>,
) -> Result<(), VaultError> {
    let file = build_file(password, vmk, params, recovery)?;
    store(path, &file)
}

/// 用密码派生的 KEK 包裹 `vmk`，返回待写入的完整文件内容（不写盘）。
fn build_file(
    password: &str,
    vmk: &[u8; 32],
    params: KdfParams,
    recovery: Option<RecoveryWrap>,
) -> Result<VaultFile, VaultError> {
    let salt = random_salt();
    let kek = derive_kek(password, &salt, &params)?;
    let (nonce, wrapped) = wrap_key(&kek, vmk)?;
    Ok(VaultFile {
        version: 1,
        kdf: KDF_ALG.to_string(),
        kdf_params: params,
        salt: STANDARD.encode(salt),
        wrap_alg: WRAP_ALG.to_string(),
        wrap_nonce: STANDARD.encode(nonce),
        wrapped_key: STANDARD.encode(wrapped),
        recovery,
        vault_id: None,
        generation: None,
    })
}

/// Argon2id 参数范围校验（R6）。越界意味着文件被篡改或损坏。
fn validate_kdf_params(params: &KdfParams) -> Result<(), VaultError> {
    let in_range = (1024..=262_144).contains(&params.m_cost)
        && (1..=10).contains(&params.t_cost)
        && (1..=8).contains(&params.p_cost);
    if in_range {
        Ok(())
    } else {
        Err(VaultError::Corrupt)
    }
}

fn store(path: &Path, file: &VaultFile) -> Result<(), VaultError> {
    let bytes = serde_json::to_vec_pretty(file).map_err(|_| VaultError::Corrupt)?;
    atomic_write(path, &bytes)
}

/// 同目录临时文件 + rename，成功后不留下 `.tmp`。
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), VaultError> {
    let tmp = sibling_tmp(path);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        // 失败时尽力清理临时文件，避免残留。
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(VaultError::Io)
}

fn sibling_tmp(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

fn decode_fixed<const N: usize>(encoded: &str) -> Result<[u8; N], VaultError> {
    let bytes = STANDARD.decode(encoded).map_err(|_| VaultError::Corrupt)?;
    bytes.try_into().map_err(|_| VaultError::Corrupt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn create_unlock_and_rewrap() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create(&p, "pass1").unwrap();
        let f = load(&p).unwrap();
        let k1 = unwrap_vmk(&f, "pass1").unwrap();
        let next = prepare_password_change(&p, "pass1", "pass2").unwrap();
        commit_password_change(&p, &next).unwrap();
        let f2 = load(&p).unwrap();
        assert!(unwrap_vmk(&f2, "pass1").is_err());
        let k2 = unwrap_vmk(&f2, "pass2").unwrap();
        assert_eq!(k1.as_ref(), k2.as_ref()); // VMK 不变，便签无需重加密
    }

    const RECOVERY: &str = "ABCDEF-GHJKMNPQ-RSTUVW-234567";

    #[test]
    fn recovery_key_accepts_lowercase_and_missing_hyphens() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create_with_recovery(&p, "master", RECOVERY).unwrap();
        let file = load(&p).unwrap();

        // The user types the key from paper; case, spaces and grouping do not
        // change which key it is.
        let typed = "abcdef ghjkmnpq rstuvw 234567";
        let vmk = unwrap_vmk_with_recovery(&file, typed).unwrap();
        assert_eq!(vmk.as_ref(), unwrap_vmk(&file, "master").unwrap().as_ref());
        assert!(matches!(
            unwrap_vmk_with_recovery(&file, "WRONG-KEY-0000"),
            Err(VaultError::WrongPassword)
        ));
    }

    #[test]
    fn recovery_key_can_reset_the_master_password() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create_with_recovery(&p, "forgotten", RECOVERY).unwrap();

        // The recovery key is accepted as the "old" password.
        let next = prepare_password_change(&p, RECOVERY, "new-master").unwrap();
        commit_password_change(&p, &next).unwrap();
        let file = load(&p).unwrap();
        let vmk = unwrap_vmk(&file, "new-master").unwrap();
        assert!(unwrap_vmk(&file, "forgotten").is_err());
        // The recovery key still wraps the same VMK after the reset.
        assert_eq!(
            unwrap_vmk_with_recovery(&file, RECOVERY).unwrap().as_ref(),
            vmk.as_ref()
        );
    }

    #[test]
    fn oversized_recovery_kdf_params_are_rejected_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create_with_recovery(&p, "master", RECOVERY).unwrap();
        let mut file = load(&p).unwrap();
        file.recovery.as_mut().unwrap().kdf_params = Some(KdfParams {
            m_cost: 65_536,
            t_cost: 10_000_000,
            p_cost: 1,
        });
        std::fs::write(&p, serde_json::to_vec(&file).unwrap()).unwrap();
        // 顶层参数仍然合法，恢复密钥自己的 KDF 参数越界也必须在派生之前拒绝。
        assert!(matches!(load(&p), Err(VaultError::Corrupt)));
    }

    #[test]
    fn a_recovery_key_can_be_added_to_an_existing_vault() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create(&p, "master").unwrap();
        let before = load(&p).unwrap();
        let vmk = unwrap_vmk(&before, "master").unwrap();
        assert!(before.recovery.is_none());

        add_recovery_key(&p, &vmk, RECOVERY).unwrap();
        let after = load(&p).unwrap();
        assert!(after.recovery.is_some());
        assert!(unwrap_vmk(&after, "master").is_ok());
        assert_eq!(
            unwrap_vmk_with_recovery(&after, RECOVERY).unwrap().as_ref(),
            vmk.as_ref()
        );
    }

    #[test]
    fn a_blank_or_short_recovery_key_is_rejected_before_deriving() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create(&p, "master").unwrap();
        let vmk = unwrap_vmk(&load(&p).unwrap(), "master").unwrap();

        // 只有分隔符：归一化后为空串，不能当成一把恢复密钥。
        for weak in ["", "-----", "   ", "abc", "abcde"] {
            assert!(
                matches!(
                    add_recovery_key(&p, &vmk, weak),
                    Err(VaultError::WeakRecoveryKey)
                ),
                "弱恢复密钥必须先被拒绝：{weak:?}"
            );
        }
        // 拒绝发生在写入前：保险箱仍是原来的样子，主密码照常可用。
        let after = load(&p).unwrap();
        assert!(after.recovery.is_none());
        assert!(unwrap_vmk(&after, "master").is_ok());
    }

    #[test]
    fn missing_and_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            load(&dir.path().join(VAULT_FILE)),
            Err(VaultError::NotConfigured)
        ));
        std::fs::write(dir.path().join(VAULT_FILE), b"nope").unwrap();
        assert!(matches!(
            load(&dir.path().join(VAULT_FILE)),
            Err(VaultError::Corrupt)
        ));
    }

    #[test]
    fn oversized_m_cost_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        // 手写一份结构合法、但 mCost 超上限（1 GiB）的 vault.json：
        // 不校验的话，解锁路径会按这个参数尝试分配巨量内存。
        let tampered = serde_json::json!({
            "version": 1,
            "kdf": "argon2id",
            "kdfParams": { "mCost": 1_048_576, "tCost": 3, "pCost": 1 },
            "salt": STANDARD.encode([0u8; 16]),
            "wrapAlg": "aes-256-gcm",
            "wrapNonce": STANDARD.encode([0u8; 12]),
            "wrappedKey": STANDARD.encode([0u8; 48]),
        });
        std::fs::write(&p, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(matches!(load(&p), Err(VaultError::Corrupt)));
    }

    #[test]
    fn out_of_range_kdf_params_are_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        let out_of_range = [
            KdfParams {
                m_cost: 1023,
                t_cost: 3,
                p_cost: 1,
            },
            KdfParams {
                m_cost: 262_145,
                t_cost: 3,
                p_cost: 1,
            },
            KdfParams {
                m_cost: 65_536,
                t_cost: 0,
                p_cost: 1,
            },
            KdfParams {
                m_cost: 65_536,
                t_cost: 11,
                p_cost: 1,
            },
            KdfParams {
                m_cost: 65_536,
                t_cost: 3,
                p_cost: 0,
            },
            KdfParams {
                m_cost: 65_536,
                t_cost: 3,
                p_cost: 9,
            },
        ];
        for params in out_of_range {
            let file = VaultFile {
                version: 1,
                kdf: "argon2id".to_string(),
                kdf_params: params,
                salt: STANDARD.encode([0u8; 16]),
                wrap_alg: "aes-256-gcm".to_string(),
                wrap_nonce: STANDARD.encode([0u8; 12]),
                wrapped_key: STANDARD.encode([0u8; 48]),
                recovery: None,
                vault_id: None,
                generation: None,
            };
            std::fs::write(&p, serde_json::to_vec(&file).unwrap()).unwrap();
            assert!(
                matches!(load(&p), Err(VaultError::Corrupt)),
                "params {params:?} 应被拒绝"
            );
        }
    }

    #[test]
    fn file_keys_and_lengths_match_design() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create(&p, "pw").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        for key in [
            "version",
            "kdf",
            "kdfParams",
            "salt",
            "wrapAlg",
            "wrapNonce",
            "wrappedKey",
        ] {
            assert!(text.contains(&format!("\"{key}\"")), "缺少键 {key}");
        }
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let decoded = |key: &str| STANDARD.decode(json[key].as_str().unwrap()).unwrap();
        assert_eq!(decoded("salt").len(), 16);
        assert_eq!(decoded("wrapNonce").len(), 12);
        assert_eq!(decoded("wrappedKey").len(), 48);
    }

    #[test]
    fn create_is_atomic_and_leaves_no_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(VAULT_FILE);
        create(&p, "pw").unwrap();
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from(VAULT_FILE)]);
    }

    #[test]
    fn find_config_picks_latest_vault_json() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_config(dir.path()), None);

        let older = dir.path().join("vault-2025.json");
        let latest = dir.path().join("vault.json");
        let unrelated = dir.path().join("notes.json");
        for file in [&older, &latest, &unrelated] {
            std::fs::write(file, b"{}").unwrap();
        }
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mtime = |secs: u64| base + Duration::from_secs(secs);
        set_mtime(&older, mtime(0)).unwrap();
        set_mtime(&latest, mtime(10)).unwrap();
        // 非 vault*.json 的文件更新，也不能被选中。
        set_mtime(&unrelated, mtime(20)).unwrap();

        assert_eq!(find_config(dir.path()), Some(latest));
    }

    /// Sets a file's modification time (the std API replaced `filetime`).
    fn set_mtime(path: &Path, time: SystemTime) -> std::io::Result<()> {
        let file = std::fs::File::options().write(true).open(path)?;
        file.set_times(std::fs::FileTimes::new().set_modified(time))
    }
}
