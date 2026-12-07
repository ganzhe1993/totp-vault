use super::transport::str_field;
use super::*;

// ---------------------------------------------------------------- credential store

#[derive(Serialize, Deserialize)]
struct CredFile {
    nonce: String,
    ct: String,
}

fn cred_key(vault: &Vault) -> Result<Zeroizing<[u8; 32]>, String> {
    let key = vault.vault_key().map_err(|e| e.to_string())?;
    let hk = Hkdf::<Sha256>::new(Some(b"totpvault-v4/credentials"), &key[..]);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(b"cloud-credential-v1", &mut out[..])
        .map_err(|_| "hkdf".to_string())?;
    Ok(out)
}

/// AAD for the credential envelope. Deliberately **not** the absolute file path:
/// iOS gives an app a new data-container UUID after a reinstall or a backup restore,
/// so the files move while their contents stay valid. A path-bound AAD made the
/// moved `credentials.enc` undecryptable while `vault.dat` (whose AAD is its own
/// header) still opened — the vault looked intact and the cloud screen claimed sync
/// had never been set up. The vault id binds the file to one vault, and the key is
/// already derived from that vault's key.
fn credentials_aad(vault: &Vault) -> Vec<u8> {
    let mut aad = b"totpvault-v4/cloud-credentials/".to_vec();
    aad.extend_from_slice(vault.vault_id().as_bytes());
    aad
}

pub fn save_credentials(
    path: &Path,
    vault: &Vault,
    creds: &Credentials,
    token: &str,
) -> Result<(), String> {
    let plain = serde_json::to_vec(&json!({
        "account_id": creds.account_id,
        "database_id": creds.database_id,
        "database_name": creds.database_name,
        "token": token,
    }))
    .map_err(|e| e.to_string())?;

    let key = cred_key(vault)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| "cipher".to_string())?;
    let mut nonce_bytes = [0u8; 24];
    rand::Rng::fill_bytes(&mut rand::rng(), &mut nonce_bytes);
    let nonce = XNonce::try_from(&nonce_bytes[..]).map_err(|_| "nonce".to_string())?;
    let mut body = plain;
    cipher
        .encrypt_in_place(&nonce, &credentials_aad(vault), &mut body)
        .map_err(|_| "encrypt".to_string())?;
    let out = CredFile {
        nonce: b64(&nonce_bytes),
        ct: b64(&body),
    };
    let bytes = serde_json::to_vec(&out).map_err(|e| e.to_string())?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    fs::write(path, &bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub struct StoredSecrets {
    pub credentials: Credentials,
    pub token: String,
}

pub fn load_secrets(path: &Path, vault: &Vault) -> Result<StoredSecrets, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let file: CredFile = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let key = cred_key(vault)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| "cipher".to_string())?;
    let nonce_bytes = unb64(&file.nonce).map_err(|e| e.to_string())?;
    let nonce = XNonce::try_from(nonce_bytes.as_slice()).map_err(|_| "nonce".to_string())?;
    let mut body = unb64(&file.ct).map_err(|e| e.to_string())?;
    cipher
        .decrypt_in_place(&nonce, &credentials_aad(vault), &mut body)
        .map_err(|_| "authentication".to_string())?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    body.zeroize();
    Ok(StoredSecrets {
        credentials: Credentials {
            account_id: str_field(&v, "account_id")
                .map_err(|e| e.to_string())?
                .into(),
            database_id: str_field(&v, "database_id")
                .map_err(|e| e.to_string())?
                .into(),
            database_name: str_field(&v, "database_name")
                .map_err(|e| e.to_string())?
                .into(),
        },
        token: str_field(&v, "token").map_err(|e| e.to_string())?.into(),
    })
}

pub fn delete_credentials(path: &Path) {
    let _ = fs::remove_file(path);
}
