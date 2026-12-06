//! Self-contained backup container `BKV1`.
//!
//! The plaintext header carries vault id, salt/epoch and the backup key wrapped by a
//! random recovery key only. There is no password slot: restoration needs the backup
//! plus that one secret, no network, no old device, no cloud.

use aead::AeadInOut;
use base64::Engine;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::Rng;
use std::convert::TryFrom;
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

use super::v2::{
    self, KeyMaterial, Record, WRAPPED_KEY_SIZE, backup_aad, create_new_file, derived_keys,
    recovery_kek,
};
use crate::Error;

pub const MAGIC: [u8; 8] = *b"TOTPBAK\x02";
pub const HEADER_SIZE: usize = 140;
pub const MAX_BACKUP_SIZE: usize = 8 << 20;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Payload {
    vault_id: String,
    kdf_salt: String,
    key_epoch: u32,
    /// Raw data key, itself protected by the outer backup_key. This is what lets a
    /// recovery key restore a vault on a different device.
    vault_key: String,
    records: Vec<Record>,
}

/// Everything needed to reconstruct a valid v2 vault file.
#[derive(Clone, Debug)]
pub struct Restored {
    pub material: KeyMaterial,
    pub records: Vec<Record>,
    pub vault_key: Zeroizing<[u8; 32]>,
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn unb64(s: &str) -> Result<Vec<u8>, Error> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|_| Error::BadPayload)
}

fn wrap_key(
    kek: &[u8; 32],
    key: &[u8; 32],
    vault_id: &[u8; 16],
    epoch: u32,
    which: u8,
) -> Result<[u8; WRAPPED_KEY_SIZE], Error> {
    let cipher = XChaCha20Poly1305::new_from_slice(kek).map_err(|_| Error::Authentication)?;
    let mut nonce_bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = XNonce::try_from(&nonce_bytes[..]).map_err(|_| Error::Authentication)?;
    let mut body = key.to_vec();
    cipher
        .encrypt_in_place(&nonce, &backup_aad(vault_id, epoch, which), &mut body)
        .map_err(|_| Error::Authentication)?;
    let mut out = [0u8; WRAPPED_KEY_SIZE];
    out[..24].copy_from_slice(&nonce_bytes);
    out[24..].copy_from_slice(&body);
    body.zeroize();
    Ok(out)
}

fn unwrap_key(
    kek: &[u8; 32],
    wrapped: &[u8],
    vault_id: &[u8; 16],
    epoch: u32,
    which: u8,
) -> Result<Zeroizing<[u8; 32]>, Error> {
    if wrapped.len() != WRAPPED_KEY_SIZE {
        return Err(Error::BadFormat);
    }
    let cipher = XChaCha20Poly1305::new_from_slice(kek).map_err(|_| Error::Authentication)?;
    let nonce = XNonce::try_from(&wrapped[..24]).map_err(|_| Error::Authentication)?;
    let mut body = wrapped[24..].to_vec();
    cipher
        .decrypt_in_place(&nonce, &backup_aad(vault_id, epoch, which), &mut body)
        .map_err(|_| Error::Authentication)?;
    if body.len() != 32 {
        body.zeroize();
        return Err(Error::BadFormat);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&body);
    body.zeroize();
    Ok(key)
}

/// Export a backup protected only by the recovery key.
pub fn export(vault: &v2::Vault, recovery_key: &str) -> Result<Vec<u8>, Error> {
    export_inner(vault, recovery_key)
}

/// Kept as the single call site for the app. The data key is already in memory; no
/// password exists to supply.
pub fn export_with_key(
    vault: &v2::Vault,
    vault_key: &[u8; 32],
    recovery_key: &str,
) -> Result<Vec<u8>, Error> {
    if vault
        .vault_key()
        .map(|k| k[..] != vault_key[..])
        .unwrap_or(true)
    {
        return Err(Error::Authentication);
    }
    export_inner(vault, recovery_key)
}

fn export_inner(vault: &v2::Vault, recovery_key: &str) -> Result<Vec<u8>, Error> {
    let key = vault.vault_key()?;
    let m = vault.key_material();
    let (backup_key, _mac_key) = derived_keys(&key);
    let rk_kek = recovery_kek(recovery_key, &m.kdf_salt);
    let wrap_rk = wrap_key(&rk_kek, &backup_key, &m.vault_id, m.key_epoch, 2)?;
    let payload = Payload {
        vault_id: m.vault_id_str.clone(),
        kdf_salt: b64(&m.kdf_salt),
        key_epoch: m.key_epoch,
        vault_key: b64(&key[..]),
        // A backup is an account backup, not a second copy of the trash. Purged and
        // trashed records are deliberately left out: restoring an old file must not
        // resurrect a key the user permanently deleted.
        records: vault
            .records()
            .iter()
            .filter(|r| r.is_active())
            .cloned()
            .collect(),
    };
    let plain = serde_json::to_vec(&payload).map_err(|_| Error::BadPayload)?;
    let mut header = [0u8; HEADER_SIZE];
    header[..8].copy_from_slice(&MAGIC);
    header[8..24].copy_from_slice(&m.vault_id);
    header[24..40].copy_from_slice(&m.kdf_salt);
    header[40..44].copy_from_slice(&m.key_epoch.to_be_bytes());
    header[44..116].copy_from_slice(&wrap_rk);
    rand::rng().fill_bytes(&mut header[116..140]);
    let cipher =
        XChaCha20Poly1305::new_from_slice(&backup_key[..]).map_err(|_| Error::Authentication)?;
    let nonce = XNonce::try_from(&header[116..140]).map_err(|_| Error::Authentication)?;
    let mut body = plain;
    cipher
        .encrypt_in_place(&nonce, &header, &mut body)
        .map_err(|_| Error::Authentication)?;
    let mut out = header.to_vec();
    out.extend_from_slice(&body);
    if out.len() > MAX_BACKUP_SIZE {
        return Err(Error::TooBig);
    }
    Ok(out)
}

/// Restore from a backup; `secret` is always the recovery key.
pub fn restore_bytes(bytes: &[u8], secret: &str) -> Result<Restored, Error> {
    if bytes.len() < HEADER_SIZE + 16 || bytes[..8] != MAGIC || bytes.len() > MAX_BACKUP_SIZE {
        return Err(Error::BadFormat);
    }
    let mut vault_id = [0u8; 16];
    vault_id.copy_from_slice(&bytes[8..24]);
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&bytes[24..40]);
    let epoch = u32::from_be_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);

    // The only wrapping is the recovery-key KEK (which=2).
    let rk_kek = recovery_kek(secret, &salt);
    let backup_key = unwrap_key(&rk_kek, &bytes[44..116], &vault_id, epoch, 2)?;

    let cipher =
        XChaCha20Poly1305::new_from_slice(&backup_key[..]).map_err(|_| Error::Authentication)?;
    let nonce = XNonce::try_from(&bytes[116..140]).map_err(|_| Error::Authentication)?;
    let mut body = bytes[HEADER_SIZE..].to_vec();
    cipher
        .decrypt_in_place(&nonce, &bytes[..HEADER_SIZE], &mut body)
        .map_err(|_| Error::Authentication)?;
    let payload: Payload = serde_json::from_slice(&body).map_err(|_| Error::BadPayload)?;
    body.zeroize();
    if payload.vault_id != v2::uuid_str(&vault_id)
        || unb64(&payload.kdf_salt)? != salt
        || payload.key_epoch != epoch
    {
        return Err(Error::BadFormat);
    }
    let raw_key = unb64(&payload.vault_key)?;
    if raw_key.len() != 32 {
        return Err(Error::BadFormat);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&raw_key);
    let material = KeyMaterial {
        vault_id,
        vault_id_str: payload.vault_id,
        kdf_salt: salt,
        key_epoch: epoch,
    };
    // A backup restores accounts, not a second copy of the trash. Drop non-active
    // rows (including an old backup's tombstones) before anything is written.
    let mut records = payload.records;
    records.retain(|r| r.is_active());
    // Verify every record's per-row AEAD before returning anything.
    for r in &records {
        if !r.ct.is_empty() {
            v2::decrypt_record(r)?;
        }
    }
    Ok(Restored {
        material,
        records,
        vault_key: key,
    })
}

/// Restore with an explicit recovery key, independent of how long the secret is.
pub fn restore_with_recovery_key(bytes: &[u8], recovery_key: &str) -> Result<Restored, Error> {
    restore_bytes(bytes, recovery_key)
}

/// Write restored material as a normal, keystore-only v2 file. The caller must put
/// `restored.vault_key` into the platform keystore; it is not recoverable from here.
pub fn write_v2(path: &Path, restored: &Restored) -> Result<(), Error> {
    let bytes = v2::encode(&restored.material, &restored.vault_key, &restored.records)?;
    create_new_file(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::{PlainRecord, Vault, account_key};
    use std::fs;
    use std::path::PathBuf;

    const RK: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGHIJKLMNOPQRSTUV";

    fn tmp(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let mut rnd = [0u8; 8];
        rand::rng().fill_bytes(&mut rnd);
        p.push(format!(
            "totpbak-{name}-{}",
            rnd.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ));
        fs::create_dir_all(&p).unwrap();
        p.join("vault.dat")
    }

    fn sample() -> PlainRecord {
        PlainRecord {
            name: "backup@example.com".into(),
            issuer: "Example".into(),
            secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        }
    }

    #[test]
    fn backup_is_self_contained_offline() {
        let path = tmp("restore");
        let (mut v, _key) = Vault::create(&path).unwrap();
        let id = v.vault_id().to_string();
        let rec = v
            .encrypt(
                &sample(),
                &account_key(&sample().secret),
                1,
                (10, 0, "d".into()),
            )
            .unwrap();
        v.save(vec![rec]).unwrap();
        let bytes = export(&v, RK).unwrap();
        drop(v);
        fs::remove_file(&path).unwrap();

        let restored = restore_bytes(&bytes, RK).unwrap();
        assert_eq!(restored.material.vault_id_str, id);
        assert_eq!(restored.records.len(), 1);
        write_v2(&path, &restored).unwrap();
        let v = Vault::unlock_with_key(&path, &restored.vault_key).unwrap();
        assert_eq!(
            v.decrypt(&v.records()[0]).unwrap().name,
            "backup@example.com"
        );
    }

    #[test]
    fn recovery_key_restores_the_same_backup() {
        let path = tmp("rk");
        let (v, _key) = Vault::create(&path).unwrap();
        let bytes = export(&v, RK).unwrap();
        let restored = restore_with_recovery_key(&bytes, RK).unwrap();
        assert_eq!(restored.material.vault_id_str, v.vault_id());
        assert!(restore_bytes(&bytes, "wrong recovery key").is_err());
    }

    #[test]
    fn keystore_vault_backup_restores_with_recovery_key_only() {
        let path = tmp("key-export");
        let (v, _key) = Vault::create(&path).unwrap();
        let key = v.vault_key().unwrap();
        let bytes = export_with_key(&v, &key, RK).unwrap();
        let restored = restore_bytes(&bytes, RK).unwrap();
        assert_eq!(restored.material.vault_id_str, v.vault_id());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn backup_tampering_fails_closed() {
        let path = tmp("tamper");
        let (v, _key) = Vault::create(&path).unwrap();
        let bytes = export(&v, RK).unwrap();
        for offset in [0usize, 24, 44, 116, 139, bytes.len() - 1] {
            let mut b = bytes.clone();
            b[offset] ^= 1;
            assert!(restore_bytes(&b, RK).is_err(), "offset {offset}");
        }
        assert!(restore_bytes(&bytes[..HEADER_SIZE], RK).is_err());
    }
}
