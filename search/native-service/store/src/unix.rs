//! Compatible with the beta's unix_local.unlock. The passphrase is read in
//! the unlock process only. Workers receive a raw key on their private pipe.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{DirBuilder, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use zeroize::Zeroizing;

const SIZE: usize = 32;
type Key = Zeroizing<Vec<u8>>;
static SESSION: OnceLock<(PathBuf, Key)> = OnceLock::new();

pub(super) fn private_dir(home: &Path, initialize: bool) -> Result<File> {
    ensure!(
        home.is_absolute() && home.file_name().is_some(),
        "Invalid profile"
    );
    if initialize {
        DirBuilder::new().recursive(true).mode(0o700).create(home)?;
    }
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(home)?;
    let info = dir.metadata()?;
    // SAFETY: getuid has no arguments or pointer preconditions.
    ensure!(
        info.uid() == unsafe { libc::getuid() },
        "Choose a private profile"
    );
    if info.mode() & 0o777 != 0o700 {
        ensure!(initialize, "Choose a private profile");
        dir.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

fn salt_for(home: &Path, existing: bool) -> Result<[u8; SIZE]> {
    let path = home.join("library.salt");
    let mut salt = [0u8; SIZE];
    match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(mut file) => {
            let info = file.metadata()?;
            ensure!(
                info.is_file() && info.len() == SIZE as u64,
                "Damaged library salt"
            );
            file.read_exact(&mut salt)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            ensure!(
                !existing,
                "Library salt missing. Restore it from your backup."
            );
            getrandom::fill(&mut salt)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            file.write_all(&salt)?;
            file.sync_all()?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(salt)
}

fn derive(passphrase: &[u8], salt: &[u8; SIZE]) -> Result<Key> {
    let mut key = Zeroizing::new(vec![0; SIZE]);
    // Same parameters as hashlib.scrypt(n=1 << 17, r=8, p=1, dklen=32).
    let params = scrypt::Params::new(17, 8, 1, SIZE).expect("valid scrypt parameters");
    scrypt::scrypt(passphrase, salt, &params, &mut key)
        .map_err(|_| anyhow::anyhow!("Cannot derive library key"))?;
    Ok(key)
}

fn set(home: &Path, key: Key) -> Result<()> {
    if SESSION.set((home.to_owned(), key)).is_err() {
        bail!("A library is already unlocked");
    }
    Ok(())
}

/// Authenticate an existing catalog before reporting a successful unlock.
/// The caller retains ownership of the passphrase and should erase it on return.
pub fn unlock(home: &Path, passphrase: &[u8]) -> Result<()> {
    ensure!(!passphrase.is_empty(), "Enter a library passphrase");
    private_dir(home, true)?;
    let existing = home.join("catalog.db").try_exists()?;
    ensure!(
        existing || std::str::from_utf8(passphrase)?.chars().count() >= 10,
        "Use at least 10 characters for a new library"
    );
    let key = derive(passphrase, &salt_for(home, existing)?)?;
    if existing {
        super::open_catalog(home, false, &key)
            .context("Cannot unlock this library. Check your passphrase.")?;
    }
    set(home, key)
}

/// Consume the binary prefix only. Subsequent lines still belong to the
/// existing JSON or worker-lifetime protocol on the same stdin handle.
pub fn accept_key(home: &Path) -> Result<()> {
    let mut key = Zeroizing::new(vec![0; SIZE]);
    io::stdin()
        .lock()
        .read_exact(&mut key)
        .context("Missing library key")?;
    set(home, key)
}

fn session_key(home: &Path) -> Result<&'static Key> {
    let (profile, key) = SESSION.get().context("Unlock this library first")?;
    ensure!(profile == home, "Unlock this library first");
    Ok(key)
}

pub fn send_key(home: &Path, out: &mut impl Write) -> Result<()> {
    out.write_all(session_key(home)?)?;
    out.flush()?;
    Ok(())
}

pub(super) fn key_for(home: &Path, initialize: bool) -> Result<&'static Key> {
    let key = session_key(home)?;
    private_dir(home, initialize)?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn compatible_with_released_scrypt() -> Result<()> {
        // hashlib.scrypt(bytes(range(16)), salt=bytes(range(32)), n=1<<17,
        //                r=8, p=1, dklen=32, maxmem=192*1024*1024)
        let key = derive(
            &std::array::from_fn::<_, 16, _>(|i| i as u8),
            &std::array::from_fn(|i| i as u8),
        )?;
        assert_eq!(
            key.as_slice(),
            [
                171, 4, 114, 61, 143, 13, 90, 182, 14, 245, 138, 163, 40, 174, 83, 144, 99, 143,
                115, 10, 24, 164, 238, 29, 109, 86, 80, 206, 208, 56, 9, 74,
            ]
        );
        Ok(())
    }

    #[test]
    fn reject_missing_damaged_and_linked_salts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        let salt = home.join("library.salt");
        fs::write(home.join("catalog.db"), [])?;
        assert!(unlock(&home, b"example only").is_err());
        assert!(!salt.exists());
        fs::write(&salt, [0; 31])?;
        assert!(unlock(&home, b"example only").is_err());
        fs::remove_file(&salt)?;
        fs::write(home.join("other"), [0; 32])?;
        symlink(home.join("other"), &salt)?;
        assert!(unlock(&home, b"example only").is_err());
        symlink(&home, home.join("link"))?;
        assert!(private_dir(&home.join("link"), true).is_err());
        Ok(())
    }
}
