//! Where the client keeps state between launches: the cookie jar
//! ([`super::CookieJar::persist_to`]) and the history
//! ([`crate::Client::persist_history`]).
//!
//! A browser keeps both on disk; a native client has to choose.
//! [`EncryptedFile`] is the recommended storage: the data is encrypted
//! (AES-256-GCM) in a file, and the key lives in the operating system's
//! secure storage ([`EncryptedFile::with_keyring`], feature `keyring`), the
//! way browsers protect their own cookies.

use std::io;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};

/// A place to keep serialized state (the cookie jar, the history).
///
/// `load` runs once, when the storage is attached; `save` runs each time
/// the state changes (possibly from the transport's threads), including
/// when it's cleared.
pub trait Storage: Send + Sync + 'static {
    /// The saved state, or `None` when nothing was saved yet.
    fn load(&self) -> io::Result<Option<Vec<u8>>>;
    /// Replace the saved state.
    fn save(&self, data: &[u8]) -> io::Result<()>;
    /// Whether the data is encrypted at rest. The history only saves pages
    /// marked `encryptHistory` in an encrypted storage.
    fn is_encrypted(&self) -> bool {
        false
    }
}

/// The first bytes of an encrypted cookie file, with the format version.
const MAGIC: &[u8; 4] = b"IGC1";
const NONCE_LEN: usize = 12;

/// Cookies encrypted with AES-256-GCM in a file.
///
/// The file is written atomically (a temporary file renamed over it), only
/// readable by the user on Unix. A file that can't be decrypted (another
/// key, corruption) loads as an error, and the jar starts empty.
pub struct EncryptedFile {
    path: PathBuf,
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for EncryptedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedFile")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl EncryptedFile {
    /// Encrypt with a key the application keeps itself.
    pub fn new(path: impl Into<PathBuf>, key: [u8; 32]) -> Self {
        Self {
            path: path.into(),
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key)),
        }
    }

    /// A new random key, to keep somewhere safe.
    pub fn generate_key() -> [u8; 32] {
        Aes256Gcm::generate_key(OsRng).into()
    }

    /// Encrypt with a key kept in the operating system's secure storage
    /// (macOS Keychain, the Secret Service on Linux, Windows Credential
    /// Manager), under `service`. The key is created on first use, and
    /// shared by the files of the same service (cookies, history).
    ///
    /// Use a service name unique to the application, such as its bundle
    /// identifier. On Linux this needs a running Secret Service (GNOME
    /// Keyring, KWallet...).
    #[cfg(feature = "keyring")]
    pub fn with_keyring(path: impl Into<PathBuf>, service: &str) -> Result<Self, keyring::Error> {
        let entry = keyring::Entry::new(service, "storage-encryption-key")?;
        let key = match entry.get_password() {
            Ok(hex) => match decode_key(&hex) {
                Some(key) => key,
                None => store_new_key(&entry)?,
            },
            Err(keyring::Error::NoEntry) => store_new_key(&entry)?,
            Err(error) => return Err(error),
        };
        Ok(Self::new(path, key))
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn encrypt(&self, plain: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let sealed = self
            .cipher
            .encrypt(&nonce, plain)
            .map_err(|_| io::Error::other("couldn't encrypt the cookie jar"))?;
        let mut file = Vec::with_capacity(MAGIC.len() + NONCE_LEN + sealed.len());
        file.extend_from_slice(MAGIC);
        file.extend_from_slice(&nonce);
        file.extend_from_slice(&sealed);
        Ok(file)
    }

    fn decrypt(&self, file: &[u8]) -> io::Result<Vec<u8>> {
        let invalid =
            |message: &str| io::Error::new(io::ErrorKind::InvalidData, message.to_owned());
        let rest = file
            .strip_prefix(MAGIC.as_slice())
            .ok_or_else(|| invalid("not an inertia-gpui cookie file"))?;
        if rest.len() < NONCE_LEN {
            return Err(invalid("truncated cookie file"));
        }
        let (nonce, sealed) = rest.split_at(NONCE_LEN);
        self.cipher
            .decrypt(Nonce::from_slice(nonce), sealed)
            .map_err(|_| invalid("the cookie file can't be decrypted with this key"))
    }
}

impl Storage for EncryptedFile {
    fn is_encrypted(&self) -> bool {
        true
    }

    fn load(&self) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(&self.path) {
            Ok(file) => self.decrypt(&file).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn save(&self, data: &[u8]) -> io::Result<()> {
        let file = self.encrypt(data)?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        write_private(&temporary, &file)?;
        std::fs::rename(&temporary, &self.path)
    }
}

#[cfg(unix)]
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    std::fs::write(path, contents)
}

#[cfg(feature = "keyring")]
fn store_new_key(entry: &keyring::Entry) -> Result<[u8; 32], keyring::Error> {
    let key = EncryptedFile::generate_key();
    entry.set_password(&encode_key(&key))?;
    Ok(key)
}

#[cfg(any(feature = "keyring", test))]
fn encode_key(key: &[u8; 32]) -> String {
    key.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(any(feature = "keyring", test))]
fn decode_key(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut key = [0; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_path(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "inertia-gpui-storage-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        directory.join("cookies.bin")
    }

    #[test]
    fn round_trips_and_encrypts() {
        let path = temporary_path("round-trip");
        let storage = EncryptedFile::new(&path, EncryptedFile::generate_key());

        assert_eq!(storage.load().unwrap(), None);
        storage.save(b"session=secret").unwrap();
        assert_eq!(
            storage.load().unwrap().as_deref(),
            Some(&b"session=secret"[..])
        );

        let file = std::fs::read(&path).unwrap();
        assert!(file.starts_with(MAGIC));
        assert!(!file.windows(6).any(|window| window == b"secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn another_key_or_a_damaged_file_fails_to_load() {
        let path = temporary_path("wrong-key");
        EncryptedFile::new(&path, EncryptedFile::generate_key())
            .save(b"session=secret")
            .unwrap();

        let other = EncryptedFile::new(&path, EncryptedFile::generate_key());
        assert_eq!(other.load().unwrap_err().kind(), io::ErrorKind::InvalidData);

        std::fs::write(&path, b"IGC1short").unwrap();
        assert!(other.load().is_err());
    }

    #[test]
    fn keys_encode_as_hex() {
        let key = EncryptedFile::generate_key();
        assert_eq!(decode_key(&encode_key(&key)), Some(key));
        assert_eq!(decode_key("not hex"), None);
    }
}
