use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes256Gcm, Nonce};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::Database;
use crate::{
    error::{AppError, AppResult},
    models::{normalize_server_url, SavedLoginCredentials},
};

pub(super) fn migrate_33(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.execute_batch("
        CREATE TABLE IF NOT EXISTS saved_logins (
            server_url TEXT PRIMARY KEY,
            identifier TEXT NOT NULL,
            password BLOB,
            remember_password INTEGER NOT NULL CHECK (remember_password IN (0, 1)),
            CHECK ((remember_password = 0 AND password IS NULL)
                OR (remember_password = 1 AND password IS NOT NULL))
        );
        CREATE TABLE IF NOT EXISTS credential_key (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            kind TEXT NOT NULL,
            material BLOB NOT NULL
        );
    ")?;
    migrate_notes_server_scopes(transaction)?;
    super::migrate_json_record(transaction, super::SETTINGS_KEY, |mut value| {
        let settings: super::AppSettingsBeforeCliControl = serde_json::from_value(value.clone())?;
        value["serverUrl"] = normalize_server_url(&settings.server_url)?.into();
        serde_json::from_value::<super::AppSettingsBeforeCliControl>(value.clone())?;
        Ok(value)
    })
}

// Notes scopes also contain the server URL. Keep existing notes and attachment
// caches reachable when canonical URL serialization changes their scope name.
fn migrate_notes_server_scopes(transaction: &Transaction<'_>) -> AppResult<()> {
    use sha2::{Digest, Sha256};
    let scopes = {
        let mut statement = transaction.prepare(
            "SELECT account_scope FROM notes UNION SELECT account_scope FROM note_tags
             UNION SELECT account_scope FROM note_attachments",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let db_path: String = transaction.query_row("PRAGMA database_list", [], |row| row.get(2))?;
    let directory = std::path::Path::new(&db_path).parent().unwrap_or(std::path::Path::new("."));
    for scope in scopes {
        let Some((server, user)) = scope.split_once('\n') else { continue };
        let normalized = format!("{}\n{}", normalize_server_url(server)?, user);
        if normalized == scope { continue; }
        let source = directory.join("notes-attachments").join(format!("{:x}", Sha256::digest(scope.as_bytes())));
        let target = directory.join("notes-attachments").join(format!("{:x}", Sha256::digest(normalized.as_bytes())));
        if source.is_dir() {
            std::fs::create_dir_all(&target)?;
            for entry in std::fs::read_dir(&source)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    let destination = target.join(entry.file_name());
                    if destination.exists() {
                        if std::fs::read(entry.path())? != std::fs::read(&destination)? {
                            return Err(AppError::message("conflicting notes attachment scopes"));
                        }
                    } else {
                        std::fs::copy(entry.path(), destination)?;
                    }
                }
            }
        }
        // Copy caches before the SQL commit and retain originals: rollback/retry
        // must never remove the cache referenced by the pre-migration database.
        for table in ["notes", "note_tags", "note_attachments"] {
            transaction.execute(
                &format!("UPDATE {table} SET account_scope = ?1 WHERE account_scope = ?2"),
                params![normalized, scope],
            )?;
        }
        transaction.execute(
            "DELETE FROM kv_store WHERE key IN (?1, ?2)",
            params![format!("notes_sync_cursor:{scope}"), format!("notes_sync_cursor:{normalized}")],
        )?;
    }
    Ok(())
}

impl Database {
    pub fn get_saved_login(&self, server_url: &str) -> AppResult<Option<SavedLoginCredentials>> {
        let server_url = normalize_server_url(server_url)?;
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        let row = transaction.query_row(
            "SELECT identifier, password, remember_password FROM saved_logins WHERE server_url = ?1",
            [&server_url],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<Vec<u8>>>(1)?, row.get::<_, bool>(2)?)),
        ).optional()?;
        let Some((identifier, encrypted, remember_password)) = row else { return Ok(None) };
        let password = if let Some(encrypted) = encrypted {
            match self.load_credential_key(&transaction)? {
                Some(key) => decrypt(&key, &server_url, &encrypted),
                None => {
                    // A lost DPAPI key invalidates every password, but never the accounts.
                    transaction.execute("UPDATE saved_logins SET password = NULL, remember_password = 0", [])?;
                    None
                }
            }
        } else {
            None
        };
        if remember_password && password.is_none() {
            transaction.execute(
                "UPDATE saved_logins SET password = NULL, remember_password = 0 WHERE server_url = ?1",
                [&server_url],
            )?;
        }
        transaction.commit()?;
        Ok(Some(SavedLoginCredentials {
            identifier,
            remember_password: remember_password && password.is_some(),
            password,
        }))
    }

    pub fn save_saved_login(&self, server_url: &str, credentials: &SavedLoginCredentials) -> AppResult<()> {
        let server_url = normalize_server_url(server_url)?;
        let mut connection = self.open()?;
        let transaction = connection.transaction()?;
        let password = if credentials.remember_password {
            if let Some(password) = credentials.password.as_deref() {
                let key = match self.load_credential_key(&transaction)? {
                    Some(key) => key,
                    None => {
                        let (kind, material, key) = self.create_credential_key()?;
                        transaction.execute("UPDATE saved_logins SET password = NULL, remember_password = 0", [])?;
                        transaction.execute(
                            "INSERT OR REPLACE INTO credential_key (id, kind, material) VALUES (1, ?1, ?2)",
                            params![kind, material],
                        )?;
                        key
                    }
                };
                Some(encrypt(&key, &server_url, password)?)
            } else { None }
        } else { None };
        transaction.execute(
            "INSERT INTO saved_logins (server_url, identifier, password, remember_password)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(server_url) DO UPDATE SET
             identifier = excluded.identifier, password = excluded.password,
             remember_password = excluded.remember_password",
            params![server_url, credentials.identifier.trim(), password, password.is_some()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn clear_saved_login(&self, server_url: &str) -> AppResult<()> {
        self.open()?.execute(
            "UPDATE saved_logins SET password = NULL, remember_password = 0 WHERE server_url = ?1",
            [normalize_server_url(server_url)?],
        )?;
        Ok(())
    }

    fn load_credential_key(&self, connection: &Connection) -> AppResult<Option<[u8; 32]>> {
        let stored = connection.query_row(
            "SELECT kind, material FROM credential_key WHERE id = 1", [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
        ).optional()?;
        let Some((kind, material)) = stored else { return Ok(None) };
        #[cfg(windows)]
        { Ok((kind == "dpapi").then(|| unprotect_key(&material)).flatten()) }
        #[cfg(all(target_os = "macos", not(test)))]
        { Ok((kind == "keychain").then(|| keychain::load_key(&material)).flatten()) }
        #[cfg(not(any(windows, all(target_os = "macos", not(test)))))]
        { Ok((kind == "hkdf" && material.len() == 32).then(|| self.derive_credential_key(&material))) }
    }

    fn create_credential_key(&self) -> AppResult<(&'static str, Vec<u8>, [u8; 32])> {
        let mut material = [0u8; 32];
        OsRng.fill_bytes(&mut material);
        #[cfg(windows)]
        { Ok(("dpapi", protect_key(&material)?, material)) }
        #[cfg(all(target_os = "macos", not(test)))]
        {
            // The key lives in the login Keychain; the database only keeps the item's account name.
            let mut account = [0u8; 16];
            OsRng.fill_bytes(&mut account);
            keychain::store_key(&account, &material)?;
            Ok(("keychain", account.to_vec(), material))
        }
        #[cfg(not(any(windows, all(target_os = "macos", not(test)))))]
        { Ok(("hkdf", material.to_vec(), self.derive_credential_key(&material))) }
    }

    // Tests on macOS use this path too so they never touch the user's Keychain.
    #[cfg(not(any(windows, all(target_os = "macos", not(test)))))]
    fn derive_credential_key(&self, salt: &[u8]) -> [u8; 32] {
        // Development fallback: bound to the app directory and local machine;
        // unlike DPAPI this does not provide an OS-protected secret.
        let directory = self.path.parent().unwrap_or(std::path::Path::new("."));
        let directory = std::fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf());
        let context = format!("{}\0{}", directory.display(), hostname::get().unwrap_or_default().to_string_lossy());
        let hkdf = hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), context.as_bytes());
        let mut key = [0u8; 32];
        hkdf.expand(b"CoLink saved login v33", &mut key).expect("valid HKDF output length");
        key
    }
}

fn encrypt(key: &[u8; 32], server_url: &str, password: &str) -> AppResult<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).expect("AES-256 key length");
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce), Payload {
        msg: password.as_bytes(), aad: server_url.as_bytes(),
    }).map_err(|_| AppError::Crypto("could not save login".into()))?;
    Ok([nonce.as_slice(), ciphertext.as_slice()].concat())
}

fn decrypt(key: &[u8; 32], server_url: &str, encrypted: &[u8]) -> Option<String> {
    if encrypted.len() < 28 { return None; }
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let plaintext = cipher.decrypt(Nonce::from_slice(&encrypted[..12]), Payload {
        msg: &encrypted[12..], aad: server_url.as_bytes(),
    }).ok()?;
    String::from_utf8(plaintext).ok()
}

#[cfg(windows)]
fn dpapi(input: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN},
    };
    let source = CRYPT_INTEGER_BLOB { cbData: input.len().try_into().ok()?, pbData: input.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI allocates output with LocalAlloc. Always release it with LocalFree.
    unsafe {
        let result = if protect {
            CryptProtectData(&source, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&source, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        let bytes = if result.is_ok() && !output.pbData.is_null() {
            Some(std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec())
        } else { None };
        if !output.pbData.is_null() { let _ = LocalFree(Some(HLOCAL(output.pbData.cast()))); }
        bytes
    }
}

#[cfg(windows)]
fn protect_key(key: &[u8; 32]) -> AppResult<Vec<u8>> {
    dpapi(key, true).ok_or_else(|| AppError::Crypto("could not protect login key".into()))
}

#[cfg(windows)]
fn unprotect_key(material: &[u8]) -> Option<[u8; 32]> {
    dpapi(material, false)?.try_into().ok()
}

#[cfg(all(target_os = "macos", not(test)))]
mod keychain {
    use security_framework::passwords::{get_generic_password, set_generic_password};

    use crate::error::{AppError, AppResult};

    const SERVICE: &str = "dev.colink.desktop.saved-login-key";

    fn account_name(account: &[u8]) -> String {
        account.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub(super) fn store_key(account: &[u8], key: &[u8; 32]) -> AppResult<()> {
        set_generic_password(SERVICE, &account_name(account), key)
            .map_err(|_| AppError::Crypto("could not protect login key".into()))
    }

    pub(super) fn load_key(account: &[u8]) -> Option<[u8; 32]> {
        get_generic_password(SERVICE, &account_name(account)).ok()?.try_into().ok()
    }
}

#[cfg(test)]
mod tests;
