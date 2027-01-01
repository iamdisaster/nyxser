//! Master-key vault for local Nyxser data.

use std::fs;
use std::io::Write;
use std::path::Path;

use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use rand::RngCore;
use scrypt::{scrypt, Params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"NYX1";
const VERIFIER: &[u8] = b"nyxser-vault-v1";
const MIN_KEY_LEN: usize = 8;
/// Half the length of a PeerId in hex, so the two cannot be confused.
const HIDDEN_NAME_LEN: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultFile {
    pub version: u32,
    pub enabled: bool,
    #[serde(default)]
    pub kdf: String,
    #[serde(default)]
    pub salt: String,
    #[serde(default)]
    pub log_n: u8,
    #[serde(default)]
    pub r: u32,
    #[serde(default)]
    pub p: u32,
    #[serde(default)]
    pub verifier: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultStatus {
    pub state: String,
    pub enabled: bool,
}

pub fn vault_path(root: &Path) -> std::path::PathBuf {
    root.join("vault.json")
}

pub fn read_vault(root: &Path) -> Result<Option<VaultFile>, String> {
    let path = vault_path(root);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("cannot read vault: {e}"))?;
    let vault = serde_json::from_str(&raw).map_err(|e| format!("invalid vault: {e}"))?;
    Ok(Some(vault))
}

pub fn status(root: &Path, unlocked: bool) -> Result<VaultStatus, String> {
    match read_vault(root)? {
        None => Ok(VaultStatus {
            state: "setup".to_string(),
            enabled: false,
        }),
        Some(vault) if vault.enabled && !unlocked => Ok(VaultStatus {
            state: "locked".to_string(),
            enabled: true,
        }),
        Some(vault) => Ok(VaultStatus {
            state: "open".to_string(),
            enabled: vault.enabled,
        }),
    }
}

pub fn skip(root: &Path) -> Result<(), String> {
    if read_vault(root)?.is_some() {
        return Err("master key setup is already finished".to_string());
    }
    write_vault(
        root,
        &VaultFile {
            version: 1,
            enabled: false,
            kdf: String::new(),
            salt: String::new(),
            log_n: 0,
            r: 0,
            p: 0,
            verifier: String::new(),
        },
    )
}

pub fn create(root: &Path, master_key: &str, confirm: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    if read_vault(root)?.is_some() {
        return Err("master key setup is already finished".to_string());
    }
    let master_key = master_key.trim();
    if master_key.len() < MIN_KEY_LEN {
        return Err(format!("master key must be at least {MIN_KEY_LEN} characters"));
    }
    if master_key != confirm.trim() {
        return Err("master key confirmation does not match".to_string());
    }

    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let log_n = 15;
    let r = 8;
    let p = 1;
    let key = derive(master_key, &salt, log_n, r, p)?;
    let verifier = seal(&key, b"vault-verifier", VERIFIER)?;
    write_vault(
        root,
        &VaultFile {
            version: 1,
            enabled: true,
            kdf: "scrypt".to_string(),
            salt: hex::encode(salt),
            log_n,
            r,
            p,
            verifier: hex::encode(verifier),
        },
    )?;
    Ok(key)
}

pub fn unlock(root: &Path, master_key: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let vault = read_vault(root)?.ok_or_else(|| "master key is not set".to_string())?;
    if !vault.enabled {
        return Err("master key is not enabled".to_string());
    }
    let salt = hex::decode(vault.salt.trim()).map_err(|_| "invalid vault salt".to_string())?;
    let key = derive(master_key.trim(), &salt, vault.log_n, vault.r, vault.p)?;
    let verifier = hex::decode(vault.verifier.trim()).map_err(|_| "invalid vault verifier".to_string())?;
    let opened = open(&key, b"vault-verifier", &verifier).map_err(|_| "wrong master key".to_string())?;
    if opened != VERIFIER {
        return Err("wrong master key".to_string());
    }
    Ok(key)
}

/// The name on disk for the entry `name` in the directory `dir`. The extension
/// stays, except for exchanged files, where it would tell what kind they are.
pub fn hidden_name(key: &[u8; 32], dir: &str, name: &str) -> String {
    let name_key = Zeroizing::new(blake3::derive_key("nyxser file names v1", key));
    let hash = blake3::keyed_hash(&name_key, format!("{dir}/{name}").as_bytes()).to_hex();
    let extension = match name.find('.') {
        Some(dot) if !dir.starts_with("files") => &name[dot..],
        _ => "",
    };
    format!("{}{extension}", &hash[..HIDDEN_NAME_LEN])
}

pub fn is_hidden_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    stem.len() == HIDDEN_NAME_LEN && stem.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

pub fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = ChaCha20Poly1305::new(key.into());
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            nonce,
            chacha20poly1305::aead::Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| "cannot encrypt local data".to_string())?;
    let mut out = Vec::with_capacity(4 + 12 + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() < 4 + 12 + 16 || !sealed.starts_with(MAGIC) {
        return Err("local data is not encrypted".to_string());
    }
    let cipher = ChaCha20Poly1305::new(key.into());
    let nonce = Nonce::from_slice(&sealed[4..16]);
    cipher
        .decrypt(
            nonce,
            chacha20poly1305::aead::Payload {
                msg: &sealed[16..],
                aad,
            },
        )
        .map_err(|_| "cannot decrypt local data".to_string())
}

fn derive(
    master_key: &str,
    salt: &[u8],
    log_n: u8,
    r: u32,
    p: u32,
) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(log_n, r, p).map_err(|_| "invalid vault parameters".to_string())?;
    let mut key = Zeroizing::new([0u8; 32]);
    scrypt(master_key.as_bytes(), salt, &params, key.as_mut())
        .map_err(|_| "cannot derive master key".to_string())?;
    Ok(key)
}

pub fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder
            .create(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("cannot protect {}: {e}", dir.display()))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    Ok(())
}

pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid file path {}", path.display()))?;
    ensure_private_dir(parent)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let write_res = (|| -> Result<(), std::io::Error> {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)?
        };
        #[cfg(not(unix))]
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;

        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("cannot write {}: {err}", path.display()));
    }
    Ok(())
}

fn write_vault(root: &Path, vault: &VaultFile) -> Result<(), String> {
    ensure_private_dir(root)?;
    let raw = serde_json::to_string_pretty(vault).map_err(|e| e.to_string())?;
    atomic_write_private(&vault_path(root), raw.as_bytes())
        .map_err(|e| format!("cannot write vault: {e}"))
}

#[cfg(test)]
mod tests {
    use super::{create, hidden_name, is_hidden_name, open, seal, unlock};

    #[test]
    fn master_key_round_trip_and_rejects_wrong_key() {
        let root = std::env::temp_dir().join(format!(
            "nyxser-vault-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let key = create(&root, "correct horse", "correct horse").unwrap();
        let sealed = seal(&key, b"contacts/a.json", b"secret").unwrap();
        assert_eq!(open(&key, b"contacts/a.json", &sealed).unwrap(), b"secret");
        assert!(unlock(&root, "wrong-key").is_err());
        let opened = unlock(&root, "correct horse").unwrap();
        assert_eq!(open(&opened, b"contacts/a.json", &sealed).unwrap(), b"secret");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn hidden_names_depend_on_key_directory_and_name() {
        let peer = "ab".repeat(32);
        let name = format!("{peer}.jsonl");
        let hidden = hidden_name(&[1; 32], "messages/me", &name);
        assert!(hidden.ends_with(".jsonl"));
        assert!(is_hidden_name(&hidden));
        assert!(!hidden.contains(&peer[..8]));
        assert_eq!(hidden, hidden_name(&[1; 32], "messages/me", &name));
        assert_ne!(hidden, hidden_name(&[2; 32], "messages/me", &name));
        assert_ne!(hidden, hidden_name(&[1; 32], "messages/you", &name));

        let photo = hidden_name(&[1; 32], "files/me", "1234_holiday.jpg");
        assert!(is_hidden_name(&photo));
        assert!(!photo.contains('.'));

        for readable in [
            name.as_str(),
            peer.as_str(),
            "0a1b2c3d-0000-4000-8000-000000000000_holiday.jpg",
        ] {
            assert!(!is_hidden_name(readable), "{readable}");
        }
    }
}
