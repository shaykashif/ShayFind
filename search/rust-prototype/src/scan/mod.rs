//! Windows metadata collection for the prototype. This module doesn't open file
//! contents. All returned paths must still be rechecked before reading or opening.
//! The caller must discard output on error, especially before pruning an index.
use std::io::{self, Write};
use std::path::Path;

#[cfg(not(windows))]
pub fn scan(_: &Path, _: &mut impl Write) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "requires Windows local file policy",
    ))
}

#[cfg(not(windows))]
pub fn allowed_file(_: &Path) -> bool {
    false
}

#[cfg(windows)]
#[allow(unused_imports)]
pub use local::{allowed_file, safe_file, safe_root, scan, visit};

#[cfg(windows)]
mod local {
    use super::*;
    use regex_lite::Regex;
    use std::path::PathBuf;
    use std::sync::LazyLock;

    // Keep these exclusions synchronized with search/privacy.py.
    const BLOCKED: &[&str] = &[
        "windows",
        "windows.old",
        "system32",
        "syswow64",
        "program files",
        "program files (x86)",
        "programdata",
        "system volume information",
        "recovery",
        "msocache",
        "perflogs",
        "windowsapps",
        "config.msi",
        "node_modules",
        "bower_components",
        "site-packages",
        "dist-packages",
        "venv",
        "vendor",
        "packages",
        "__pycache__",
        "target",
        "build",
        "dist",
        "bin",
        "obj",
        "cache",
        "caches",
        "deriveddata",
        "pods",
        "secrets",
        "credentials",
        "keychains",
        "keyrings",
        "passwords",
        "ntuser.dat",
        "desktop.ini",
        "thumbs.db",
        "pagefile.sys",
        "hiberfil.sys",
        "swapfile.sys",
        "login data",
        "web data",
        "cookies",
        "shadow",
    ];
    const NEVER: &[&str] = &[
        "pfx",
        "p12",
        "pem",
        "key",
        "ppk",
        "jks",
        "keystore",
        "kdbx",
        "kdb",
        "gpg",
        "asc",
        "ovpn",
        "rdp",
        "env",
        "netrc",
        "npmrc",
        "dpapi",
        "lnk",
        "url",
        "website",
        "scf",
        "library-ms",
        "search-ms",
        "searchconnector-ms",
        "settingcontent-ms",
        "exe",
        "com",
        "dll",
        "scr",
        "pif",
        "msi",
        "msp",
        "msix",
        "appx",
        "cpl",
        "sys",
        "hta",
        "application",
        "chm",
        "msc",
        "jar",
        "reg",
        "gadget",
    ];
    static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:^|[_. -])(?:passwords?|passwd|passphrases?|credentials?|secrets?|",
            r"api[ _-]?keys?|access[ _-]?keys?|private[ _-]?keys?|client[ _-]?secrets?|",
            r"(?:access|refresh|auth|api)?tokens?|id_(?:rsa|dsa|ecdsa|ed25519)|service[ _-]?accounts?|",
            r"recovery[ _-]?(?:keys?|codes?)|seed[ _-]?phrase)(?:$|[_. -])"
        )).expect("file policy")
    });

    fn allowed_name(part: &str) -> bool {
        // The policy's tokens and separators are all ASCII. Besides lowercasing
        // we need the Unicode case folds that expand into ASCII-only strings.
        let folded = if part.is_ascii() {
            part.to_ascii_lowercase()
        } else {
            let mut name = String::new();
            for c in part.chars() {
                match c {
                    'ß' | 'ẞ' => name.push_str("ss"),
                    'ſ' => name.push('s'),
                    'ﬀ' => name.push_str("ff"),
                    'ﬁ' => name.push_str("fi"),
                    'ﬂ' => name.push_str("fl"),
                    'ﬃ' => name.push_str("ffi"),
                    'ﬄ' => name.push_str("ffl"),
                    'ﬅ' | 'ﬆ' => name.push_str("st"),
                    _ => name.extend(c.to_lowercase()),
                }
            }
            name
        };
        let n = folded.as_str();
        !n.starts_with(['.', '$'])
            && !n.starts_with("~$")
            && !BLOCKED.contains(&n)
            && !n.starts_with("ntuser.dat.")
            && !n.starts_with("id_ed25519")
            && !n.starts_with("id_rsa")
            && !n
                .rsplit_once('.')
                .is_some_and(|(_, ext)| NEVER.contains(&ext))
            && !SENSITIVE.is_match(n)
    }

    fn valid_name(part: &str) -> bool {
        if part.is_empty()
            || part.ends_with([' ', '.'])
            || part.chars().any(|ch| {
                matches!(ch, '\0'..='\x1f' | '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return false;
        }
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ');
        if !(3..=7).contains(&stem.chars().count()) {
            return true;
        }
        let upper = stem.to_uppercase();
        !matches!(
            upper.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) && !upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
    }

    const HIDDEN: u32 = 0x2;
    const DIRECTORY: u32 = 0x10;
    // SYSTEM, DEVICE, REPARSE_POINT, OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS.
    const UNSAFE: u32 = 0x4 | 0x40 | 0x400 | 0x1000 | 0x40000 | 0x400000;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryDosDeviceW(device: *const u16, target: *mut u16, len: u32) -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetFileAttributesW(path: *const u16) -> u32;
        fn GetLongPathNameW(path: *const u16, out: *mut u16, len: u32) -> u32;
    }

    fn local_drive(path: &str) -> bool {
        let bytes = path.as_bytes();
        if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
            return false;
        }
        let drive = [bytes[0] as u16, b':' as u16, 0];
        let mut buf = [0u16; 1024];
        // SAFETY: NUL-terminated drive, target buffer length in UTF-16 units.
        if unsafe { QueryDosDeviceW(drive.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } == 0 {
            return false;
        }
        let prefix = String::from_utf16_lossy(&buf[..24]).to_ascii_lowercase();
        if !prefix.starts_with(r"\device\harddiskvolume") && !prefix.starts_with(r"\device\cdrom") {
            return false;
        }
        let root = [drive[0], drive[1], b'\\' as u16, 0];
        // SAFETY: root is a NUL-terminated local drive specifier.
        matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5)
    }

    fn permitted_temp(full: &str, index: usize) -> bool {
        let Some(local) = std::env::var_os("LOCALAPPDATA") else {
            return false;
        };
        let temp = PathBuf::from(local).join("Temp");
        let Some(temp) = temp.to_str() else {
            return false;
        };
        let temp = temp.replace('/', "\\").to_lowercase();
        index + 3 == temp.split('\\').count()
            && full
                .to_lowercase()
                .strip_prefix(&temp)
                .is_some_and(|suffix| suffix.starts_with('\\'))
    }

    fn validated(path: &Path) -> Option<(bool, String)> {
        let name = path.to_str()?;
        let normalized;
        let path = if name.contains('/') {
            normalized = name.replace('/', "\\");
            &normalized
        } else {
            name
        };
        if !local_drive(path) {
            return None;
        }
        let mut wide = Vec::<u16>::with_capacity(path.len() + 1);
        wide.extend(path[..2].encode_utf16());
        let mut count = 0;
        let mut is_dir = true;
        for part in path[3..].split('\\') {
            if !is_dir || !valid_name(part) {
                return None;
            }
            count += 1;
            wide.push(b'\\' as u16);
            wide.extend(part.encode_utf16());
            wide.push(0);
            // SAFETY: all parents checked in order, no interior NUL, ends in NUL.
            let attr = unsafe { GetFileAttributesW(wide.as_ptr()) };
            if attr == u32::MAX
                || attr & UNSAFE != 0
                || (attr & HIDDEN != 0 && !part.eq_ignore_ascii_case("appdata"))
            {
                return None;
            }
            wide.pop();
            is_dir = attr & DIRECTORY != 0;
        }
        // Reject 8.3 aliases for sensitive names, even when the input spelling
        // looks safe. Expand only after inspecting the whole chain.
        wide.push(0);
        let mut long = vec![0u16; 512];
        let full = loop {
            // SAFETY: input is NUL-terminated, output is sized in UTF-16 units.
            let n = unsafe { GetLongPathNameW(wide.as_ptr(), long.as_mut_ptr(), long.len() as u32) }
                as usize;
            if n == 0 || n == long.len() || n > 32768 {
                return None;
            }
            if n < long.len() {
                break String::from_utf16(&long[..n]).ok()?;
            }
            long.resize(n, 0);
        };
        let mut parts = full.split('\\');
        if !parts.next()?.eq_ignore_ascii_case(&path[..2]) {
            return None;
        }
        for (i, part) in parts.enumerate() {
            if !valid_name(part)
                || (if part.eq_ignore_ascii_case("appdata") {
                    !permitted_temp(&full, i + 1)
                } else {
                    !allowed_name(part)
                })
            {
                return None;
            }
            count -= 1;
        }
        (count == 0).then_some((is_dir, full))
    }

    fn checked(path: &Path) -> Option<bool> {
        validated(path).map(|(dir, _)| dir)
    }

    #[allow(dead_code)]
    pub fn safe_root(path: &Path) -> Option<PathBuf> {
        let (dir, full) = validated(path)?;
        dir.then(|| PathBuf::from(full))
    }

    #[allow(dead_code)]
    pub fn allowed_file(path: &Path) -> bool {
        checked(path) == Some(false)
    }

    #[allow(dead_code)]
    pub fn safe_file(path: &Path) -> Option<PathBuf> {
        let (dir, full) = validated(path)?;
        (!dir).then(|| PathBuf::from(full))
    }

    pub fn scan(root: &Path, out: &mut impl Write) -> io::Result<()> {
        visit(root, |path, size, ns| {
            serde_json::to_writer(&mut *out, &(path, size, ns))?;
            out.write_all(b"\n")
        })
    }

    pub fn visit(
        root: &Path,
        mut emit: impl FnMut(PathBuf, u64, i128) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut stack = vec![root.to_owned()];
        while let Some(dir) = stack.pop() {
            if checked(&dir) != Some(true) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "unsafe or missing scan directory",
                ));
            }
            // Preserve read_dir order + LIFO subdirectories, as ingest.walk does.
            for item in std::fs::read_dir(&dir)? {
                let item = item?;
                let path = item.path();
                match checked(&path) {
                    Some(true) => stack.push(path),
                    Some(false) => {
                        use std::os::windows::fs::MetadataExt;
                        let meta = item.metadata()?;
                        if !meta.is_file() || meta.file_attributes() & UNSAFE != 0 {
                            continue;
                        }
                        let ns = (meta.last_write_time() as i128 - 116_444_736_000_000_000) * 100;
                        emit(path, meta.file_size(), ns)?;
                    }
                    None => continue,
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn filename_filters() {
            for name in [
                "CON.txt",
                "LPT³.doc",
                "notes.",
                "foo ",
                "file:stream",
                "q\u{202e}txt",
            ] {
                assert!(!valid_name(name), "{name}");
            }
            for name in [
                "client_secret_123.json",
                "id_ed25519.pub",
                "paused.PEM",
                "Paßword.csv",
                "TOKENS.txt",
                "seEḊ-secret.json",
                "secretS",
                "serVice-account",
                "node_modules",
                ".hidden",
                "~$test",
                "api key.txt",
                "important.URL",
            ] {
                assert!(!allowed_name(name), "{name}");
            }
            for name in [
                "note.txt",
                "Photo.jpg",
                "projects",
                "東京",
                "encrypted-doc.md",
                "Tokenizer.py",
            ] {
                assert!(valid_name(name) && allowed_name(name), "{name}");
            }
        }
        #[test]
        fn reject_invalid_roots() {
            for spec in [
                r"\\server\share\folder",
                r"\\?\C:\notes",
                r"C:relative",
                r"folder",
                r"C:\",
            ] {
                assert!(checked(Path::new(spec)).is_none());
            }
        }
    }
}
