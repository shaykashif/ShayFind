//! POSIX path policy matching privacy.py and unix_local.py. Check parents
//! before touching a leaf so a link or a mount cannot opt in another tree.
use regex_lite::Regex;
use std::{
    fs::{self, Metadata},
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};
use unicode_casefold::UnicodeCaseFold;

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
const NEVER: &str = "pfx p12 pem key ppk jks keystore kdbx kdb gpg asc ovpn
rdp env netrc npmrc dpapi lnk url website scf library-ms search-ms
searchconnector-ms settingcontent-ms exe com dll scr pif msi msp msix
appx cpl sys hta application chm msc jar reg gadget";
const SYSTEM: &str = "etc usr boot dev run sys proc root opt sbin snap lib lib64
applications system library network volumes net cores lost+found";
const PACKAGES: &str = "app bundle framework keychain-db photoslibrary desktop";
static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?:^|[_. -])(?:passwords?|passwd|passphrases?|credentials?|secrets?|",
        r"api[ _-]?keys?|access[ _-]?keys?|private[ _-]?keys?|client[ _-]?secrets?|",
        r"(?:access|refresh|auth|api)?tokens?|id_(?:rsa|dsa|ecdsa|ed25519)|service[ _-]?accounts?|",
        r"recovery[ _-]?(?:keys?|codes?)|seed[ _-]?phrase)(?:$|[_. -])"
    ))
    .expect("file policy")
});

fn contains(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|item| item == word)
}

fn allowed_name(part: &str) -> bool {
    if part.is_empty()
        || part.chars().any(|c| {
            matches!(c,
        '\0'..='\x1f' | '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
        | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let folded: String = part.case_fold().collect();
    let name = folded.as_str();
    !name.starts_with(['.', '$'])
        && !name.starts_with("~$")
        && !BLOCKED.contains(&name)
        && !name.starts_with("ntuser.dat.")
        && !name.starts_with("id_ed25519")
        && !name.starts_with("id_rsa")
        && !name
            .rsplit_once('.')
            .is_some_and(|(_, e)| contains(NEVER, e) || contains(PACKAGES, e))
        && !(cfg!(target_os = "macos") && matches!(name, "library" | "icloud drive"))
        && !SENSITIVE.is_match(name)
}

#[cfg(target_os = "linux")]
mod mounts {
    use std::{
        cell::RefCell,
        collections::HashMap,
        ffi::OsString,
        fs, io,
        os::unix::ffi::OsStringExt,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };
    const LOCAL: &str = "ext2 ext3 ext4 xfs btrfs tmpfs zfs vfat exfat
        ntfs3 f2fs overlay ramfs iso9660 udf squashfs";
    type Table = HashMap<PathBuf, bool>;
    thread_local! {
        static CACHE: RefCell<Option<(Instant, Table)>> = const { RefCell::new(None) };
    }

    // mountinfo paths are byte strings with octal escapes. A different mount
    // with an invalid UTF-8 name must not make the entire scan fail.
    fn unescape(mut bytes: &[u8]) -> PathBuf {
        let mut path = Vec::with_capacity(bytes.len());
        while let Some((&first, rest)) = bytes.split_first() {
            if let [
                b'\\',
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                tail @ ..,
            ] = bytes
            {
                path.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                bytes = tail;
            } else {
                path.push(first);
                bytes = rest;
            }
        }
        PathBuf::from(OsString::from_vec(path))
    }

    fn parse(data: &[u8]) -> io::Result<Table> {
        let mut table = Table::new();
        for line in data.split(|b| *b == b'\n').filter(|v| !v.is_empty()) {
            let mut fields = line.split(|b| *b == b' ');
            let malformed = || io::Error::new(io::ErrorKind::InvalidData, "invalid mountinfo");
            let path = unescape(fields.nth(4).ok_or_else(malformed)?);
            fields.find(|field| *field == b"-").ok_or_else(malformed)?;
            let fs = fields.next().ok_or_else(malformed)?;
            let local = std::str::from_utf8(fs).is_ok_and(|s| super::contains(LOCAL, s));
            table.insert(path, local);
        }
        Ok(table)
    }

    pub fn local(path: &Path) -> io::Result<bool> {
        CACHE.with_borrow_mut(|cache| {
            if cache
                .as_ref()
                .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1))
            {
                *cache = Some((Instant::now(), parse(&fs::read("/proc/self/mountinfo")?)?));
            }
            let (_, table) = cache.as_ref().unwrap();
            Ok(table.get(path).copied().unwrap_or(path != Path::new("/")))
        })
    }

    #[test]
    fn distinguish_local_and_escaped_remote_mounts() {
        let table = parse(
            b"1 2 1:1 / / rw - ext4 /dev/sda rw\n\
            2 1 3:4 / /home/Some\\040Files rw shared:1 - fuse.sshfs host rw\n",
        )
        .unwrap();
        assert!(table[Path::new("/")]);
        assert!(!table[Path::new("/home/Some Files")]);
    }
}

fn checked(path: &Path) -> io::Result<Option<Metadata>> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir)
        || path.as_os_str().as_encoded_bytes().starts_with(b"//")
    {
        return Ok(None);
    }
    let Some(Component::Normal(top)) = parts.clone().next() else {
        return Ok(None);
    };
    let folded: String = top.to_string_lossy().case_fold().collect();
    if contains(SYSTEM, &folded)
        || (matches!(folded.as_str(), "private" | "var")
            && parts.clone().nth(1) != Some(Component::Normal("tmp".as_ref())))
    {
        return Ok(None);
    }
    #[cfg(target_os = "macos")]
    if !std::env::var_os("HOME")
        .is_some_and(|home| Path::new(&home).is_absolute() && path.starts_with(home))
    {
        return Ok(None);
    }
    let mut current = PathBuf::from("/");
    #[cfg(target_os = "linux")]
    if !mounts::local(&current)? {
        return Ok(None);
    }
    for part in parts {
        let Component::Normal(name) = part else {
            return Ok(None);
        };
        if !name.to_str().is_some_and(allowed_name) {
            return Ok(None);
        }
        current.push(name);
        #[cfg(target_os = "linux")]
        if !mounts::local(&current)? {
            return Ok(None);
        }
        let info = current.symlink_metadata()?;
        #[cfg(target_os = "macos")]
        if std::os::macos::fs::MetadataExt::st_flags(&info) & 0x40008000 != 0 {
            return Ok(None); // dataless or hidden
        }
        if current == path {
            return Ok((info.is_dir() || info.is_file()).then_some(info));
        }
        if !info.is_dir() {
            return Ok(None);
        }
    }
    Ok(None)
}

pub fn safe_root(path: &Path) -> Option<PathBuf> {
    checked(path).ok()??.is_dir().then(|| path.to_owned())
}

pub fn allowed_file(path: &Path) -> bool {
    checked(path)
        .ok()
        .flatten()
        .is_some_and(|info| info.is_file())
}

pub fn safe_file(path: &Path) -> Option<PathBuf> {
    allowed_file(path).then(|| path.to_owned())
}

pub fn visit(
    root: &Path,
    mut emit: impl FnMut(PathBuf, u64, i128) -> io::Result<()>,
) -> io::Result<()> {
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        if safe_root(&dir).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe or missing scan directory",
            ));
        }
        // Match the beta's read_dir order and LIFO subdirectories. Abort on
        // I/O errors so callers never prune after a partial scan.
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let Some(info) = checked(&path)? else {
                continue;
            };
            if info.is_dir() {
                stack.push(path);
            } else {
                let modified =
                    i128::from(info.mtime()) * 1_000_000_000 + i128::from(info.mtime_nsec());
                emit(path, info.len(), modified)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanning_and_rechecking_an_isolated_tree() -> io::Result<()> {
        use std::os::unix::{fs::symlink, net::UnixListener};
        #[cfg(target_os = "macos")]
        let base = PathBuf::from(std::env::var_os("HOME").unwrap());
        #[cfg(target_os = "linux")]
        let base = PathBuf::from("/tmp");
        let tmp = tempfile::Builder::new()
            .prefix("ShayFindWalk-")
            .tempdir_in(base)?;
        let root = tmp.path().join("Pictures and notes");
        fs::create_dir_all(root.join("Books"))?;
        let file = root.join("Books/東京.md");
        fs::write(&file, b"public")?;
        fs::write(root.join(".hidden"), b"hidden")?;
        fs::write(root.join("api-keys.csv"), b"hidden")?;
        fs::create_dir(root.join("program.APP"))?;
        fs::write(root.join("program.APP/body.txt"), b"hidden")?;
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("public.md"), b"outside")?;
        symlink(&outside, root.join("alias"))?;
        symlink(&file, root.join("alias.md"))?;
        let _socket = UnixListener::bind(root.join("socket"))?;
        assert!(safe_root(&root).is_some());
        assert!(safe_root(&root.join("alias")).is_none());
        assert!(!allowed_file(&root.join("alias/public.md")));
        assert!(safe_file(&file).is_some());
        let mut results = Vec::new();
        visit(&root, |p, size, mtime| {
            results.push((p, size, mtime));
            Ok(())
        })?;
        let meta = file.metadata()?;
        let ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
        assert_eq!(results, vec![(file.clone(), 6, ns)]);
        fs::remove_file(&file)?;
        symlink(outside.join("public.md"), &file)?;
        assert!(safe_file(&file).is_none());
        assert!(visit(&root.join("alias"), |_, _, _| Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn reject_sensitive_names_and_links() {
        for name in [
            ".hidden",
            "~$lock",
            "Paßword.csv",
            "toKens",
            "node_modules",
            "secret.json",
            "Foo.APp",
            "something.desktop",
            "keys.keychain-db",
            "photo.photoslibrary",
            "icloud\u{202e}txt",
            "abc:",
            "id_rsa.pub",
            "private-key",
            "x.exe",
            "x.pem",
        ] {
            assert!(!allowed_name(name), "{name}");
        }
        for name in ["Photo.jpg", "Notes", "東京", "Tokenizer.py", "dinner 🍣.md"] {
            assert!(allowed_name(name), "{name}");
        }
        for path in ["/", "relative", "/etc", "/usr", "/tmp/..", "//server/data"] {
            assert!(safe_root(Path::new(path)).is_none(), "{path}");
        }
    }

    #[test]
    fn matches_released_exclusions() {
        let source = include_str!("../../privacy.py");
        let blocked = source
            .split_once("_BLOCKED = {")
            .unwrap()
            .1
            .split('}')
            .next()
            .unwrap();
        assert!(
            blocked
                .split('"')
                .skip(1)
                .step_by(2)
                .eq(BLOCKED.iter().copied())
        );
        let never = source
            .split_once("_NEVER = tuple(")
            .unwrap()
            .1
            .split("\"\"\"")
            .nth(1)
            .unwrap();
        assert!(
            never
                .split_ascii_whitespace()
                .map(|s| &s[1..])
                .eq(NEVER.split_ascii_whitespace())
        );
    }
}
