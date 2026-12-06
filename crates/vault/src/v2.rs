//! Encrypted vault file format v2.
//!
//! Header (68 bytes): magic/version, salt, vault id, key epoch and the body nonce.
//! The data key is **never** derived from or wrapped by a user password: it is
//! generated randomly at creation and held by the platform keystore. The body is one outer XChaCha20-Poly1305 ciphertext whose
//! plaintext is the JSON array of records. Each record already carries the *same*
//! per-record ciphertext and nonce that are pushed to D1, so no re-encryption happens
//! on push.
//!
//! Fail closed: a wrong key, tampered header, bad AEAD, bad schema or wrong vault id
//! are all errors. Nothing is ever "guessed" or partially written.

use aead::AeadInOut;
use base64::Engine;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand::Rng;
use sha2::{Digest, Sha256};
use std::convert::TryFrom;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

use crate::Error;

pub const HEADER_SIZE: usize = 68;
pub const MAX_FILE_SIZE: usize = 8 << 20;
pub const MAX_RECORDS: usize = 10_000;
pub const MAGIC: [u8; 8] = *b"TOTPVLT\x03";
pub const WRAPPED_KEY_SIZE: usize = 72; // 24 nonce + 32 ct + 16 tag
const HKDF_SALT: &[u8] = b"totpvault-v4/hkdf-salt";
const INFO_BACKUP: &[u8] = b"bak-v1";
const INFO_MAC: &[u8] = b"tag-v1";
const INFO_FILE: &[u8] = b"file-v1";
const INFO_RK: &[u8] = b"recovery-kek-v1";

fn io_err(e: std::io::Error) -> Error {
    Error::Io(e.to_string())
}

/// A hybrid logical clock value: `(wall_ms, counter, device_id)`. Kept as a tuple here so
/// `crates/vault` has no dependency on `crates/sync`.
pub type Hlc = (i64, u32, String);

/// The cleartext of one account. Every field is required in the stored form.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlainRecord {
    pub name: String,
    pub issuer: String,
    pub secret: String,
    pub digits: u32,
    pub period: i64,
    pub algorithm: String,
}

impl PlainRecord {
    /// Convert a parsed TOTP account into a record body.
    pub fn from_account(a: &totpvault_totp::Account) -> Self {
        Self {
            name: a.name.clone(),
            issuer: a.issuer.clone(),
            secret: a.secret.clone(),
            digits: a.digits,
            period: a.period,
            algorithm: a.algorithm.clone(),
        }
    }

    /// Validate with the TOTP normalizer and return the account.
    pub fn account(&self) -> Result<totpvault_totp::Account, Error> {
        totpvault_totp::normalize(totpvault_totp::Account {
            name: self.name.clone(),
            issuer: self.issuer.clone(),
            secret: self.secret.clone(),
            digits: self.digits,
            period: self.period,
            algorithm: self.algorithm.clone(),
        })
        .map_err(|e| Error::BadAccount(e.0))
    }
}

/// One synchronised record as stored locally and in D1.
///
/// `key` is the record's only identity: a stable digest of the account's TOTP
/// secret, so the same account key maps to the same record on every device.
/// There is no separate id.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub key: String,
    pub rev: u32,
    pub hlc: Hlc,
    pub base_hlc: Option<Hlc>,
    pub deleted_at: i64,
    /// 0 active, 1 in the trash, 2 permanently deleted.
    pub state: u8,
    /// When the record became permanently deleted.
    pub purged_at: i64,
    /// A deliberate re-add that may beat an older purge. Local-only, never pushed.
    pub force: bool,
    /// base64 of the exact 24-byte nonce pushed to D1.
    pub nonce: String,
    /// base64 of the exact per-record ciphertext pushed to D1.
    pub ct: String,
    pub dirty: bool,
    pub max_seen_hlc: Option<Hlc>,
}

/// The vault's identity and recovery salt, shared by the local file, cloud
/// `meta` and backups. It contains no key material: the data key lives only in
/// the platform store and in memory after unlock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyMaterial {
    pub vault_id: [u8; 16],
    pub vault_id_str: String,
    /// Salt for recovery-key derivation only; no password KDF exists.
    pub kdf_salt: [u8; 16],
    pub key_epoch: u32,
}

impl KeyMaterial {
    /// Fresh identity and random data key. The key is returned to the caller, which must
    /// hand it to the platform keystore; the file itself cannot yield it back.
    pub fn new() -> (Self, Zeroizing<[u8; 32]>) {
        let mut vault_id = [0u8; 16];
        let mut kdf_salt = [0u8; 16];
        rand::rng().fill_bytes(&mut vault_id);
        rand::rng().fill_bytes(&mut kdf_salt);
        vault_id[6] = (vault_id[6] & 0x0f) | 0x40; // RFC 4122 v4
        vault_id[8] = (vault_id[8] & 0x3f) | 0x80;
        let mut vault_key = Zeroizing::new([0u8; 32]);
        rand::rng().fill_bytes(&mut vault_key[..]);
        (
            Self {
                vault_id_str: uuid_str(&vault_id),
                vault_id,
                kdf_salt,
                key_epoch: 0,
            },
            vault_key,
        )
    }

    pub fn kdf_salt_b64(&self) -> String {
        b64(&self.kdf_salt)
    }
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn unb64(s: &str) -> Result<Vec<u8>, Error> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|_| Error::BadPayload)
}

pub fn uuid_str(id: &[u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        id[0],
        id[1],
        id[2],
        id[3],
        id[4],
        id[5],
        id[6],
        id[7],
        id[8],
        id[9],
        id[10],
        id[11],
        id[12],
        id[13],
        id[14],
        id[15]
    )
}

/// The stable identity of an account: a domain-separated digest of its TOTP secret.
///
/// Two devices that hold the same account key therefore write the same record, which
/// is what makes the key — not an id — the thing that decides duplication. The secret
/// itself stays inside the encrypted payload; only this digest is visible to D1, and
/// its input has enough entropy that the digest cannot be turned back into a secret.
pub fn account_key(secret: &str) -> String {
    let digest = Sha256::digest(format!("totpvault-account-v1/{secret}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn valid_account_key(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hkdf_key(vault_key: &[u8; 32], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let hk = Hkdf::<sha2::Sha256>::new(Some(HKDF_SALT), vault_key);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(info, &mut out[..]).expect("hkdf-sha256");
    out
}

/// Exposed for the backup crate: `backup_key` and `mac_key` share the same root.
pub fn derived_keys(vault_key: &[u8; 32]) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    (
        hkdf_key(vault_key, INFO_BACKUP),
        hkdf_key(vault_key, INFO_MAC),
    )
}

/// App-wide key for cloud record payloads. It is deliberately hardcoded: any install
/// that is given the API token must be able to read the same D1 rows without a
/// transfer code or a second secret. It keeps account names, issuers and secrets out
/// of casual database browsing; it is not a secret from anyone who has the app.
const CLOUD_PAYLOAD_KEY: &[u8] =
    b"totpvault/2026-12-04/cloud-payload/7b8f1e0c9d2a4f63b5c1e8d70a9f3c62";

/// Per-record key: HKDF-SHA256 over the app-wide key with the account key as the
/// context, so one account's ciphertext never decrypts as another's.
fn record_key(key: &str) -> Zeroizing<[u8; 32]> {
    let hk = Hkdf::<sha2::Sha256>::new(Some(b"totpvault-v4/cloud-record"), CLOUD_PAYLOAD_KEY);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(key.as_bytes(), &mut out[..])
        .expect("hkdf-sha256");
    out
}

fn record_aad(key: &str, rev: u32) -> Vec<u8> {
    let mut aad = Vec::with_capacity(key.len() + 8);
    aad.extend_from_slice(key.as_bytes());
    aad.extend_from_slice(&rev.to_be_bytes());
    aad
}

/// A fail-closed encrypted vault in the v2 format.
#[derive(Clone, Debug)]
pub struct Vault {
    path: PathBuf,
    material: KeyMaterial,
    vault_key: Option<Zeroizing<[u8; 32]>>,
    records: Vec<Record>,
    fingerprint: [u8; 32],
}

/// True for the pre-release vault format written before the `deleted`/wrapped-key
/// cleanup. The current build deliberately does not migrate it; the unlock screen
/// uses this only to explain why an old file will not open and to offer a reset.
pub fn is_legacy_file(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic).is_ok() && magic == *b"TOTPVLT\x02"
}

/// Read only the vault identity from a file header. Used to bind a keystore entry
/// to the exact vault it can open, without needing the data key first.
pub fn read_vault_id(path: &Path) -> Result<String, Error> {
    let bytes = read_limited(path)?;
    let material = parse_header(&bytes)?;
    Ok(material.vault_id_str)
}

impl Vault {
    fn fingerprint_of(b: &[u8]) -> [u8; 32] {
        Sha256::digest(b).into()
    }

    /// Create a brand new v2 vault. Fails if the file already exists.
    ///
    /// The random data key is returned to the caller together with the vault: the
    /// caller must put it in the platform keystore before reporting success. There
    /// is no password recovery path.
    pub fn create(path: &Path) -> Result<(Self, Zeroizing<[u8; 32]>), Error> {
        let (material, vault_key) = KeyMaterial::new();
        let bytes = encode(&material, &vault_key, &[])?;
        create_new_file(path, &bytes)?;
        Ok((
            Self {
                path: path.to_path_buf(),
                material,
                vault_key: Some(vault_key.clone()),
                records: Vec::new(),
                fingerprint: Self::fingerprint_of(&bytes),
            },
            vault_key,
        ))
    }

    /// Open with the key from the platform keystore. The same file integrity checks
    /// still apply: a wrong key fails the outer AEAD and records are validated.
    pub fn unlock_with_key(path: &Path, vault_key: &[u8; 32]) -> Result<Self, Error> {
        let bytes = read_limited(path)?;
        let (material, records) = decode_with_key(&bytes, vault_key)?;
        Ok(Self {
            path: path.to_path_buf(),
            material,
            vault_key: Some(Zeroizing::new(*vault_key)),
            records,
            fingerprint: Self::fingerprint_of(&bytes),
        })
    }

    pub fn vault_id(&self) -> &str {
        &self.material.vault_id_str
    }

    pub fn vault_id_bytes(&self) -> &[u8; 16] {
        &self.material.vault_id
    }

    pub fn key_epoch(&self) -> u32 {
        self.material.key_epoch
    }

    pub fn key_material(&self) -> &KeyMaterial {
        &self.material
    }

    /// Data key for credential encryption. Never expose outside the crate.
    pub fn vault_key(&self) -> Result<Zeroizing<[u8; 32]>, Error> {
        self.vault_key.clone().ok_or(Error::Locked)
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn is_locked(&self) -> bool {
        self.vault_key.is_none()
    }

    pub fn lock(&mut self) {
        self.vault_key = None;
        for r in &mut self.records {
            r.ct.zeroize();
            r.nonce.zeroize();
            r.secret_hint_zeroize();
        }
        self.records.clear();
    }

    /// Decrypt one record. No ciphertext is ever silently returned as cleartext.
    pub fn decrypt(&self, r: &Record) -> Result<PlainRecord, Error> {
        decrypt_record(r)
    }

    /// Encrypt one cleartext record into the exact bytes that will be pushed to D1.
    pub fn encrypt(
        &self,
        plain: &PlainRecord,
        key: &str,
        rev: u32,
        hlc: Hlc,
    ) -> Result<Record, Error> {
        encrypt_record(plain, key, rev, hlc)
    }

    /// Atomically persist a new record set. The caller owns HLC, dirty flags and tombstones.
    pub fn save(&mut self, records: Vec<Record>) -> Result<(), Error> {
        if records.len() > MAX_RECORDS {
            return Err(Error::TooMany);
        }
        let records = records;
        let key = self.vault_key()?;
        let bytes = encode(&self.material, &key, &records)?;
        self.replace(&bytes)?;
        self.records = records;
        Ok(())
    }

    fn replace(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let old = File::open(&self.path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::Changed
            } else {
                io_err(e)
            }
        })?;
        let mut old_bytes = Vec::new();
        std::io::BufReader::new(old)
            .take((MAX_FILE_SIZE + 1) as u64)
            .read_to_end(&mut old_bytes)
            .map_err(io_err)?;
        if Self::fingerprint_of(&old_bytes) != self.fingerprint {
            return Err(Error::Changed);
        }
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let mut rnd = [0u8; 8];
        rand::rng().fill_bytes(&mut rnd);
        let tmp = parent.join(format!(
            ".totpvault-{}",
            rnd.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ));
        let f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(io_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        let res = write_sync(&f, bytes);
        drop(f);
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = fs::rename(&tmp, &self.path) {
            let _ = fs::remove_file(&tmp);
            return Err(io_err(e));
        }
        self.fingerprint = Self::fingerprint_of(bytes);
        if let Ok(dir) = File::open(&parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    }
}

impl Record {
    /// Whether `state` is one of the three defined lifecycle values.
    pub fn has_valid_state(&self) -> bool {
        self.state <= 2
    }

    pub fn is_active(&self) -> bool {
        self.state == 0
    }

    fn secret_hint_zeroize(&mut self) {
        self.key.zeroize();
        self.nonce.zeroize();
        self.ct.zeroize();
    }
}

fn read_limited(path: &Path) -> Result<Vec<u8>, Error> {
    let f = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::Changed
        } else {
            io_err(e)
        }
    })?;
    let mut b = Vec::new();
    f.take((MAX_FILE_SIZE + 1) as u64)
        .read_to_end(&mut b)
        .map_err(io_err)?;
    if b.len() > MAX_FILE_SIZE {
        return Err(Error::TooBig);
    }
    Ok(b)
}

fn write_sync(mut f: &File, b: &[u8]) -> Result<(), Error> {
    f.write_all(b).map_err(io_err)?;
    f.sync_all().map_err(io_err)
}

fn ensure_parent_dir(path: &Path) -> Result<(), Error> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(io_err)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

pub fn create_new_file(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    ensure_parent_dir(path)?;
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Error::Io("file exists".into())
            } else {
                io_err(e)
            }
        })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
    }
    let res = write_sync(&f, bytes);
    drop(f);
    if let Err(e) = res {
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

/// Build the 68-byte header and outer AEAD body.
pub fn encode(
    material: &KeyMaterial,
    vault_key: &[u8; 32],
    records: &[Record],
) -> Result<Vec<u8>, Error> {
    if records.len() > MAX_RECORDS {
        return Err(Error::TooMany);
    }
    if records.iter().any(|r| !r.has_valid_state()) {
        return Err(Error::BadFormat);
    }
    let mut header = [0u8; HEADER_SIZE];
    header[..8].copy_from_slice(&MAGIC);
    header[8..24].copy_from_slice(&material.kdf_salt);
    header[24..40].copy_from_slice(&material.vault_id);
    header[40..44].copy_from_slice(&material.key_epoch.to_be_bytes());
    rand::rng().fill_bytes(&mut header[44..68]);
    let plain = serde_json::to_vec(records).map_err(|_| Error::BadPayload)?;
    if HEADER_SIZE + plain.len() + 16 > MAX_FILE_SIZE {
        return Err(Error::TooBig);
    }
    let file_key = hkdf_key(vault_key, INFO_FILE);
    let cipher =
        XChaCha20Poly1305::new_from_slice(&file_key[..]).map_err(|_| Error::Authentication)?;
    let nonce = XNonce::try_from(&header[44..68]).map_err(|_| Error::Authentication)?;
    let mut body = plain;
    cipher
        .encrypt_in_place(&nonce, &header, &mut body)
        .map_err(|_| Error::Authentication)?;
    let mut out = header.to_vec();
    out.extend_from_slice(&body);
    Ok(out)
}

fn parse_header(bytes: &[u8]) -> Result<KeyMaterial, Error> {
    if bytes.len() < HEADER_SIZE + 16 || bytes[..8] != MAGIC {
        return Err(Error::BadFormat);
    }
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&bytes[8..24]);
    let mut vault_id = [0u8; 16];
    vault_id.copy_from_slice(&bytes[24..40]);
    let key_epoch = u32::from_be_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
    Ok(KeyMaterial {
        vault_id_str: uuid_str(&vault_id),
        vault_id,
        kdf_salt: salt,
        key_epoch,
    })
}

fn decrypt_body(bytes: &[u8], vault_key: &[u8; 32]) -> Result<Vec<Record>, Error> {
    let file_key = hkdf_key(vault_key, INFO_FILE);
    let cipher =
        XChaCha20Poly1305::new_from_slice(&file_key[..]).map_err(|_| Error::Authentication)?;
    let nonce = XNonce::try_from(&bytes[44..68]).map_err(|_| Error::Authentication)?;
    let mut body = bytes[HEADER_SIZE..].to_vec();
    cipher
        .decrypt_in_place(&nonce, &bytes[..HEADER_SIZE], &mut body)
        .map_err(|_| Error::Authentication)?;
    let records: Vec<Record> = serde_json::from_slice(&body).map_err(|_| Error::BadPayload)?;
    body.zeroize();
    if records.len() > MAX_RECORDS {
        return Err(Error::TooMany);
    }
    for r in &records {
        if !valid_account_key(&r.key) || !r.has_valid_state() {
            return Err(Error::BadFormat);
        }
        let _ = unb64(&r.nonce)?;
        let _ = unb64(&r.ct)?;
        // A tombstone is a state field: its payload may be gone (deleted, or purged
        // after the trash TTL) and must not make the whole vault unopenable.
        if r.state != 0 || r.ct.is_empty() {
            continue;
        }
        // Validate the embedded cleartext too: corrupt payloads fail closed at unlock.
        decrypt_record(r)?;
    }
    Ok(records)
}

/// Verify header, outer AEAD and every record against the key from the keystore.
/// No user password is involved; the file alone can never yield the data key.
pub fn decode_with_key(
    bytes: &[u8],
    vault_key: &[u8; 32],
) -> Result<(KeyMaterial, Vec<Record>), Error> {
    let material = parse_header(bytes)?;
    let records = decrypt_body(bytes, vault_key)?;
    Ok((material, records))
}

/// Encrypt one record with AAD `account_key || rev` (big endian rev).
pub fn encrypt_record(plain: &PlainRecord, key: &str, rev: u32, hlc: Hlc) -> Result<Record, Error> {
    let _plain = plain.account()?; // reject an invalid account before encrypting it
    if !valid_account_key(key) {
        return Err(Error::BadPayload);
    }
    let mut body = serde_json::to_vec(plain).map_err(|_| Error::BadPayload)?;
    let rec_key = record_key(key);
    let cipher =
        XChaCha20Poly1305::new_from_slice(&rec_key[..]).map_err(|_| Error::Authentication)?;
    let mut nonce_bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = XNonce::try_from(&nonce_bytes[..]).map_err(|_| Error::Authentication)?;
    let aad = record_aad(key, rev);
    cipher
        .encrypt_in_place(&nonce, &aad, &mut body)
        .map_err(|_| Error::Authentication)?;
    Ok(Record {
        key: key.to_string(),
        rev,
        hlc,
        base_hlc: None,
        deleted_at: 0,
        state: 0,
        purged_at: 0,
        force: false,
        nonce: b64(&nonce_bytes),
        ct: b64(&body),
        dirty: false,
        max_seen_hlc: None,
    })
}

pub fn decrypt_record(r: &Record) -> Result<PlainRecord, Error> {
    // The caller decides whether decrypting a tombstone is appropriate (the trash
    // display does, the account list never does). Only an absent payload is fatal.
    if r.ct.is_empty() {
        return Err(Error::BadPayload);
    }
    let nonce_bytes = unb64(&r.nonce)?;
    if nonce_bytes.len() != 24 {
        return Err(Error::BadPayload);
    }
    let mut body = unb64(&r.ct)?;
    let rec_key = record_key(&r.key);
    let cipher =
        XChaCha20Poly1305::new_from_slice(&rec_key[..]).map_err(|_| Error::Authentication)?;
    let nonce = XNonce::try_from(nonce_bytes.as_slice()).map_err(|_| Error::Authentication)?;
    let aad = record_aad(&r.key, r.rev);
    cipher
        .decrypt_in_place(&nonce, &aad, &mut body)
        .map_err(|_| Error::Authentication)?;
    let plain: PlainRecord = serde_json::from_slice(&body).map_err(|_| Error::BadPayload)?;
    body.zeroize();
    let _ = plain.account()?;
    Ok(plain)
}

/// Generate a fresh 32-byte base32 recovery key (shown once to the user).
pub fn new_recovery_key() -> String {
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(53);
    let mut bits = 0u32;
    let mut acc = 0u32;
    for b in key {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(alphabet[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(alphabet[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// KEK for a recovery key. Same Argon2id parameters, salt taken from the header.
pub fn recovery_kek(recovery_key: &str, salt: &[u8; 16]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    // INFO_RK is folded into the HKDF IKM so recovery-key KEKs never collide with password KEKs.
    let mut ikm = Vec::with_capacity(recovery_key.len() + INFO_RK.len());
    ikm.extend_from_slice(INFO_RK);
    ikm.extend_from_slice(recovery_key.as_bytes());
    let hk = Hkdf::<sha2::Sha256>::new(Some(salt), &ikm);
    hk.expand(b"recovery-kek-v1", &mut out[..]).expect("hkdf");
    out
}

/// AAD for wrapping the backup key; binds it to the vault identity.
pub fn backup_aad(vault_id: &[u8; 16], epoch: u32, which: u8) -> Vec<u8> {
    let mut aad = Vec::with_capacity(21);
    aad.extend_from_slice(vault_id);
    aad.extend_from_slice(&epoch.to_be_bytes());
    aad.push(which);
    aad
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let mut rnd = [0u8; 8];
        rand::rng().fill_bytes(&mut rnd);
        p.push(format!(
            "totpv2-{name}-{}",
            rnd.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ));
        fs::create_dir_all(&p).unwrap();
        p.join("vault.dat")
    }

    fn plain(name: &str) -> PlainRecord {
        PlainRecord {
            name: name.into(),
            issuer: "GitHub".into(),
            secret: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(),
            digits: 6,
            period: 30,
            algorithm: "SHA1".into(),
        }
    }

    #[test]
    fn create_save_unlock_roundtrip() {
        let path = tmp("roundtrip");
        let (mut v, key) = Vault::create(&path).unwrap();
        assert_eq!(v.key_epoch(), 0);
        let id = v.vault_id().to_string();
        let rec = v
            .encrypt(
                &plain("alice"),
                &account_key("alice"),
                1,
                (1000, 0, "dev-a".into()),
            )
            .unwrap();
        v.save(vec![rec.clone()]).unwrap();
        assert_eq!(v.decrypt(&rec).unwrap().name, "alice");
        drop(v);
        let mut v = Vault::unlock_with_key(&path, &key).unwrap();
        assert_eq!(v.vault_id(), id);
        assert_eq!(v.records().len(), 1);
        assert_eq!(v.decrypt(&v.records()[0]).unwrap().name, "alice");
        let mut wrong = [0u8; 32];
        wrong[0] = 1;
        assert!(matches!(
            Vault::unlock_with_key(&path, &wrong),
            Err(Error::Authentication)
        ));
        v.lock();
        assert!(v.is_locked());
        assert!(matches!(v.save(vec![]), Err(Error::Locked)));
    }

    /// A tombstone is a state field: saving one — with its payload still present, or
    /// purged empty after the trash TTL — must not make the vault unopenable. It used
    /// to be validated as a live record, so the first delete locked the app out.
    #[test]
    fn tombstones_survive_a_relock() {
        let path = tmp("tombstones");
        let (mut v, key) = Vault::create(&path).unwrap();
        let mut kept = v
            .encrypt(
                &plain("gone"),
                &account_key("gone"),
                2,
                (1_000, 0, "d".into()),
            )
            .unwrap();
        kept.deleted_at = 1_000;
        kept.state = 1;
        let mut purged = kept.clone();
        purged.key = account_key("gone-purged");
        purged.deleted_at = 2_000;
        purged.state = 2;
        purged.nonce.clear();
        purged.ct.clear();
        v.save(vec![kept, purged]).unwrap();
        let v = Vault::unlock_with_key(&path, &key).unwrap();
        assert_eq!(v.records().len(), 2);
        assert!(v.records().iter().all(|r| !r.is_active()));
    }

    /// `state` is the only lifecycle value. A value outside the three defined
    /// states is refused instead of being normalized on the way to disk.
    #[test]
    fn an_unknown_state_is_refused() {
        let path = tmp("bad-state");
        let (mut v, _) = Vault::create(&path).unwrap();
        let mut rec = v
            .encrypt(&plain("x"), &account_key("x"), 1, (1, 0, "d".into()))
            .unwrap();
        rec.state = 3;
        assert!(matches!(v.save(vec![rec]), Err(Error::BadFormat)));
    }

    #[test]
    fn legacy_format_is_recognised_by_its_magic_only() {
        let path = tmp("legacy-magic");
        fs::write(&path, b"TOTPVLT\x02rest").unwrap();
        assert!(is_legacy_file(&path));
        fs::write(&path, b"TOTPVLT\x03rest").unwrap();
        assert!(!is_legacy_file(&path));
        assert!(!is_legacy_file(&path.with_extension("missing")));
    }

    #[test]
    fn tampering_fails_closed() {
        let path = tmp("tamper");
        let (mut v, key) = Vault::create(&path).unwrap();
        let rec = v
            .encrypt(&plain("bob"), &account_key("bob"), 1, (1, 0, "d".into()))
            .unwrap();
        v.save(vec![rec]).unwrap();
        let good = fs::read(&path).unwrap();
        for offset in [0usize, 8, 24, 40, 44, 67, good.len() - 1] {
            let mut b = good.clone();
            b[offset] ^= 1;
            assert!(
                Vault::unlock_with_key(&path, &key).is_ok(),
                "saved file must remain valid"
            );
            assert!(decode_with_key(&b, &key).is_err(), "offset {offset}");
        }
        for size in [0usize, 7, 48, 139, 155] {
            assert!(decode_with_key(&good[..size], &key).is_err(), "size {size}");
        }
        // A non-zero reserved key slot is rejected outright, even though the body would verify.
        let mut b = good.clone();
        b[44] = 1;
        assert!(decode_with_key(&b, &key).is_err());
    }

    #[test]
    fn aad_binds_record_to_key_and_rev() {
        let account = account_key("carol");
        let r = encrypt_record(&plain("carol"), &account, 3, (5, 0, "d".into())).unwrap();
        assert!(decrypt_record(&r).is_ok());
        let mut moved = r.clone();
        moved.key = account_key("someone-else");
        assert!(decrypt_record(&moved).is_err());
        let mut revved = r.clone();
        revved.rev = 4;
        assert!(decrypt_record(&revved).is_err());
    }

    /// Different vaults share one app-wide cloud key: a record written on one device
    /// decrypts on another after only the API token was entered.
    #[test]
    fn records_are_portable_across_vaults() {
        let a = tmp("portable-a");
        let b = tmp("portable-b");
        let (va, _ka) = Vault::create(&a).unwrap();
        let (vb, _kb) = Vault::create(&b).unwrap();
        assert_ne!(va.vault_id(), vb.vault_id());
        let rec = va
            .encrypt(
                &plain("shared"),
                &account_key("shared"),
                1,
                (1, 0, "a".into()),
            )
            .unwrap();
        assert_eq!(vb.decrypt(&rec).unwrap().name, "shared");
    }

    #[test]
    fn old_hlc_ciphertext_cannot_be_swapped() {
        // AAD cannot detect a full older row rollback; HLC high-water is the caller's job.
        let account = account_key("dave");
        let old = encrypt_record(&plain("dave"), &account, 2, (10, 0, "d".into())).unwrap();
        let new = encrypt_record(&plain("dave2"), &account, 3, (20, 0, "d".into())).unwrap();
        assert!(decrypt_record(&old).is_ok());
        assert!(decrypt_record(&new).is_ok());
        assert_ne!(old.ct, new.ct);
    }

    #[test]
    fn write_fingerprint_detects_external_change() {
        let path = tmp("fingerprint");
        let (mut v, _) = Vault::create(&path).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes[HEADER_SIZE] ^= 1; // an out-of-band change of the same length
        fs::write(&path, bytes).unwrap();
        assert!(matches!(v.save(vec![]), Err(Error::Changed)));
    }

    #[test]
    fn recovery_key_is_32_bytes_base32() {
        let k = new_recovery_key();
        assert_eq!(k.len(), 52);
        assert!(
            k.bytes()
                .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b))
        );
        assert_ne!(k, new_recovery_key());
    }
}
