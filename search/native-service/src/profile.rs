use std::path::PathBuf;

pub fn location() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SHAYFIND_TEST_HOME") {
        return Some(dir.into());
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(home.join(if cfg!(target_os = "macos") {
        "Library/Application Support/ShayFind-NativeV4"
    } else {
        ".local/share/ShayFind-NativeV4"
    }))
}
