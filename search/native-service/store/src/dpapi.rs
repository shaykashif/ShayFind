//! Current-user DPAPI with the same flags as privacy.py. This only handles
//! 32-byte keys generated for an isolated catalog, never user passphrases.
use anyhow::{Result, ensure};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
        CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

fn dpapi(data: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI reads the input for the duration of the call. No optional
    // entropy, description, prompting or machine-wide key scope is requested.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(!output.pbData.is_null(), "Empty DPAPI result");
    // SAFETY: the successful call allocated cbData bytes with LocalAlloc.
    // Copy into a zero-on-drop buffer and free the original exactly once.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

pub fn key_for(home: &Path, initialize: bool) -> Result<Zeroizing<Vec<u8>>> {
    let path = home.join("key.dpapi");
    if path.try_exists()? {
        let info = fs::symlink_metadata(&path)?;
        ensure!(
            info.is_file() && info.len() <= 65536,
            "Invalid catalog key file"
        );
        let key = dpapi(&fs::read(path)?, false)?;
        ensure!(key.len() == 32, "Invalid key length");
        return Ok(key);
    }
    ensure!(
        initialize && !home.join("catalog.db").try_exists()?,
        "Catalog key is missing"
    );
    let mut key = Zeroizing::new(vec![0; 32]);
    // SAFETY: key is writable and 32 bytes long. A null provider asks Windows
    // for its system RNG when BCRYPT_USE_SYSTEM_PREFERRED_RNG is set.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            key.as_mut_ptr(),
            32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    ensure!(status >= 0, "System RNG unavailable");
    let protected = dpapi(&key, true)?;
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    file.write_all(&protected)?;
    file.sync_all()?;
    Ok(key)
}
