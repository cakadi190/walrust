//! Encryption for this user's account. The key lives in the keyring of the desktop (GNOME
//! Keyring, KWallet), which opens when the user signs in. Without one it is in a file that
//! only this user can read: a copy of Walrust's folder is still useless, a copy of the
//! whole home folder is not.
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::HashMap;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

const SIZE: usize = 32;
/// The first byte of what is sealed says where the key is.
const IN_KEYRING: u8 = 1;
const IN_FILE: u8 = 2;

type Key = [u8; SIZE];

pub fn seal(data: &[u8]) -> io::Result<Vec<u8>> {
    // The tests leave the keyring of the user alone.
    let kept = if cfg!(test) { None } else { keyring(true)? };
    let (place, key) = match kept {
        Some(key) => (IN_KEYRING, key),
        None => (IN_FILE, file(true)?),
    };
    let mut nonce = [0; NONCE_LEN];
    random(&mut nonce)?;
    let mut sealed = data.to_vec();
    cipher(&key)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from([place]),
            &mut sealed,
        )
        .map_err(|_| io::Error::other("cannot encrypt"))?;
    Ok([&[place], nonce.as_slice(), &sealed].concat())
}

pub fn open(data: &[u8]) -> io::Result<Vec<u8>> {
    let lost = || io::Error::other("cannot decrypt");
    let (&place, rest) = data.split_first().ok_or_else(lost)?;
    let (nonce, sealed) = rest.split_first_chunk::<NONCE_LEN>().ok_or_else(lost)?;
    let key = match place {
        IN_KEYRING => keyring(false)?.ok_or_else(lost)?,
        IN_FILE => file(false)?,
        _ => return Err(lost()),
    };
    let mut sealed = sealed.to_vec();
    let plain = cipher(&key)?
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from([place]),
            &mut sealed,
        )
        .map_err(|_| lost())?;
    Ok(plain.to_vec())
}

fn cipher(key: &Key) -> io::Result<LessSafeKey> {
    let key = UnboundKey::new(&AES_256_GCM, key).map_err(|_| io::Error::other("bad key"))?;
    Ok(LessSafeKey::new(key))
}

fn random(into: &mut [u8]) -> io::Result<()> {
    let made = SystemRandom::new().fill(into);
    made.map_err(|_| io::Error::other("no random numbers"))
}

/// The key in the keyring; `None` if this desktop has no keyring. On its own thread, as
/// the library may not be called from inside an async runtime.
fn keyring(make: bool) -> io::Result<Option<Key>> {
    let asked = std::thread::spawn(move || ask_keyring(make));
    asked
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("the keyring did not answer")))
}

fn ask_keyring(make: bool) -> io::Result<Option<Key>> {
    use secret_service::{EncryptionType, blocking::SecretService};
    let Ok(service) = SecretService::connect(EncryptionType::Dh) else {
        return Ok(None);
    };
    let Ok(keys) = service.get_default_collection() else {
        return Ok(None);
    };
    // A keyring that stays locked is an error: a new key would not be the old one.
    let locked = |e: secret_service::Error| io::Error::other(e);
    let closed = |e: secret_service::Error| io::Error::new(io::ErrorKind::PermissionDenied, e);
    // Asks for its password, as after an automatic login it is still locked.
    if keys.is_locked().map_err(locked)? {
        keys.unlock().map_err(closed)?;
    }
    keys.ensure_unlocked().map_err(closed)?;
    let named = HashMap::from([("application", "walrust"), ("purpose", "master-key")]);
    let found = keys.search_items(named.clone()).map_err(locked)?;
    if let Some(item) = found.first() {
        if item.is_locked().map_err(locked)? {
            item.unlock().map_err(closed)?;
        }
        let key = item.get_secret().map_err(locked)?;
        return match key.try_into() {
            Ok(key) => Ok(Some(key)),
            Err(_) => Err(io::Error::other("the key in the keyring is damaged")),
        };
    }
    if !make {
        return Ok(None);
    }
    let mut key = [0; SIZE];
    random(&mut key)?;
    keys.create_item("Walrust", named, &key, false, "application/octet-stream")
        .map_err(locked)?;
    Ok(Some(key))
}

fn key_path() -> io::Result<PathBuf> {
    if cfg!(test) {
        let name = format!("walrust-test-key-{}", std::process::id());
        return Ok(std::env::temp_dir().join(name));
    }
    let config = crate::tool::base("XDG_CONFIG_HOME", ".config");
    let config = config.ok_or_else(|| io::Error::other("HOME is not set"))?;
    Ok(config.join("walrust/master.key"))
}

fn file(make: bool) -> io::Result<Key> {
    let path = key_path()?;
    let read = || {
        let key = std::fs::read(&path)?;
        key.try_into()
            .map_err(|_| io::Error::other("the key file is damaged"))
    };
    if !make || path.exists() {
        return read();
    }
    if let Some(folder) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let mut key = [0; SIZE];
    random(&mut key)?;
    let new = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path);
    match new {
        Ok(mut f) => {
            f.write_all(&key)?;
            f.sync_all()?;
            Ok(key)
        }
        // Another thread was quicker.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => read(),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sealed_opens_again_and_only_whole() {
        let sealed = seal(b"rahasia").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"rahasia"));
        assert_eq!(open(&sealed).unwrap(), b"rahasia");
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(open(&changed).is_err());
        assert!(open(&[]).is_err());
    }
}
