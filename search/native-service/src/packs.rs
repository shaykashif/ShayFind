//! Read-only checks shared by the native installer and service. Never load
//! a module, run an installer, or follow a link to decide availability.
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::path::Prefix;
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
pub(crate) const STORE: &str = "packs/win-x64-native-v1";
#[cfg(target_os = "linux")]
pub(crate) const STORE: &str = "packs/linux-x86_64-native-v1";
#[cfg(target_os = "macos")]
pub(crate) const STORE: &str = "packs/macos-arm64-native-v1";

// REPARSE_POINT, OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS.
#[cfg(windows)]
const UNSAFE: u32 = 0x441400;
const MAX_MARKER: u64 = 4 * 1024 * 1024;

fn metadata(path: &Path) -> Option<fs::Metadata> {
    let info = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    if info.file_attributes() & UNSAFE != 0 {
        return None;
    }
    (!info.is_symlink()).then_some(info)
}

// Inspect parents first, including the ancestors of the app and the profile.
// In particular, lstat of just a leaf could still traverse a linked directory.
fn root(path: &Path) -> Option<&Path> {
    if !path.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if !matches!(path.components().next()?, Component::Prefix(p)
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    {
        return None;
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        match part {
            Component::Prefix(_) | Component::RootDir => {}
            Component::Normal(_) if metadata(&current)?.is_dir() => {}
            _ => return None,
        }
    }
    Some(path)
}

fn directory(base: &Path, name: &str) -> Option<PathBuf> {
    let child = base.join(name);
    metadata(&child)?.is_dir().then_some(child)
}

fn reserved_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end_matches(' ');
    if !(3..=7).contains(&stem.len()) {
        return false;
    }
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "NUL" | "AUX" | "CONIN$" | "CONOUT$" => true,
        s => matches!(
            s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT")),
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        ),
    }
}

// Manifest paths originate from relative_to(...).as_posix(). Reject absolute
// paths, Windows device / alternate-stream spellings and parent traversal.
fn file_len(base: &Path, relative: &str) -> Option<u64> {
    #[cfg(unix)]
    if relative.contains('\\') {
        return None;
    }
    let mut path = base.to_owned();
    let mut parts = relative.split(['/', '\\']).peekable();
    while let Some(part) = parts.next() {
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || reserved_device(part)
            || part
                .chars()
                .any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '<' | '>' | '|' | '"'))
        {
            return None;
        }
        path.push(part);
        let info = metadata(&path)?;
        if parts.peek().is_none() {
            return info.is_file().then_some(info.len());
        }
        if !info.is_dir() {
            return None;
        }
    }
    None
}

#[cfg(windows)]
fn required(key: &str) -> &'static [&'static str] {
    match key {
        "photos" => &[
            "clip-vit/vision_model_quantized.onnx",
            "clip-vit/text_model_quantized.onnx",
            "clip-vit/tokenizer.json",
            "lib/raw_r.dll",
            "lib/vcomp140.dll",
            "lib/libheif-75127e764628a95f6db9f5070bfc87cb.dll",
            "lib/libde265-0-aa0625e0aec56a9d4310a2447674dd8a.dll",
            "lib/libgcc_s_seh-1-70f48b1fbf7790872df2fde4b79a7c3b.dll",
            "lib/libstdc++-6-110c9d51f08f0d1d0f38fa2f49cf7128.dll",
            "lib/libwinpthread-1-1be1ab2940d5d04137beed0ce27c7f8a.dll",
        ],
        "recordings" => &[
            "whisper-base/config.json",
            "whisper-base/model.bin",
            "whisper-base/tokenizer.json",
            "whisper-base/vocabulary.txt",
            "speaker/model.onnx",
            "ctranslate2/ctranslate2.dll",
            "ctranslate2/libiomp5md.dll",
            "faster_whisper/assets/silero_vad_v6.onnx",
            "ffmpeg/ffmpeg.exe",
        ],
        "languages" => &["multi/model_quantized.onnx", "multi/tokenizer.json"],
        "assistant" => &[
            "assistant/qwen2.5-1.5b-instruct-q4_k_m.gguf",
            "assistant/llama-completion.exe",
            "assistant/llama-completion-impl.dll",
            "assistant/llama.dll",
            "assistant/ggml.dll",
            "assistant/ggml-base.dll",
            "assistant/libomp.dll",
            "assistant/llama-common.dll",
        ],
        _ => &[],
    }
}

#[cfg(unix)]
fn required(key: &str) -> &'static [&'static str] {
    match key {
        "photos" => &[
            "clip-vit/vision_model_quantized.onnx",
            "clip-vit/text_model_quantized.onnx",
            "clip-vit/tokenizer.json",
            #[cfg(target_os = "macos")]
            "lib/libraw_r.25.0.0.dylib",
            #[cfg(target_os = "macos")]
            "lib/libheif.1.23.0.dylib",
            #[cfg(target_os = "macos")]
            "lib/libde265.0.2.0.dylib",
            #[cfg(target_os = "linux")]
            "lib/libraw_r.so.25.0.0",
            #[cfg(target_os = "linux")]
            "lib/libheif-7a3e919c.so.1.23.0",
            #[cfg(target_os = "linux")]
            "lib/libde265-90fb0ce1.so.0.2.0",
        ],
        "recordings" => &[
            "whisper-base/config.json",
            "whisper-base/model.bin",
            "whisper-base/tokenizer.json",
            "whisper-base/vocabulary.txt",
            "speaker/model.onnx",
            "faster_whisper/assets/silero_vad_v6.onnx",
            "ffmpeg/ffmpeg",
            #[cfg(target_os = "macos")]
            "ctranslate2/libctranslate2.4.9.5.dylib",
            #[cfg(target_os = "linux")]
            "ctranslate2/libctranslate2-8e20a9c9.so.4.9.5",
            #[cfg(target_os = "linux")]
            "ctranslate2/libgomp-e985bcbb.so.1.0.0",
        ],
        "languages" => &["multi/model_quantized.onnx", "multi/tokenizer.json"],
        "assistant" => &[
            "assistant/qwen2.5-1.5b-instruct-q4_k_m.gguf",
            "assistant/llama-completion",
            #[cfg(target_os = "macos")]
            "assistant/libllama-completion-impl.dylib",
            #[cfg(target_os = "linux")]
            "assistant/libllama-completion-impl.so",
        ],
        _ => &[],
    }
}

fn present(base: &Path, key: &str) -> bool {
    let files = required(key);
    !files.is_empty()
        && files.iter().all(|name| {
            let size = file_len(base, name).unwrap_or(0);
            #[cfg(unix)]
            if size > 0 && matches!(*name, "assistant/llama-completion" | "ffmpeg/ffmpeg") {
                return metadata(&base.join(name))
                    .is_some_and(|f| f.permissions().mode() & 0o100 != 0);
            }
            if name.ends_with(".gguf") {
                size == 1_117_320_736
            } else {
                size > 0
            }
        })
}

fn installed(store: &Path, key: &str) -> Option<()> {
    let folder = directory(store, if key == "photos" { "photos-vit" } else { key })?;
    if file_len(&folder, "installed.json")? > MAX_MARKER || !present(&folder, key) {
        return None;
    }
    // Even if replaced after the probe, don't open a reparse target.
    #[cfg(windows)]
    const FLAGS: u32 = 0x0020_0000 | 0x0010_0000; // OPEN_REPARSE_POINT | OPEN_NO_RECALL
    #[cfg(unix)]
    const FLAGS: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FLAGS)
        .open(folder.join("installed.json"))
        .ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    #[cfg(windows)]
    if info.file_attributes() & UNSAFE != 0 {
        return None;
    }
    let mut data = Vec::new();
    file.take(MAX_MARKER + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_MARKER {
        return None;
    }
    let marker: Value = serde_json::from_slice(&data).ok()?;
    if marker.get("pack")?.as_str()? != key {
        return None;
    }
    let files = marker.get("files")?.as_object()?;
    for (name, size) in files {
        if file_len(&folder, name)? != size.as_u64()? {
            return None;
        }
    }
    required(key)
        .iter()
        .all(|name| files.contains_key(*name))
        .then_some(())
}

pub fn location(home: &Path, app: &Path, key: &str) -> Option<PathBuf> {
    if app.join("TEXT-ONLY.txt").is_file() {
        return None;
    }
    let bundled = root(app)
        .and_then(|p| directory(p, "models"))
        .and_then(|p| directory(&p, "search"));
    if let Some(base) = bundled.filter(|base| present(base, key)) {
        return Some(base);
    }
    let store = home.join(STORE);
    root(&store)?;
    installed(&store, key)?;
    directory(&store, if key == "photos" { "photos-vit" } else { key })
}

pub fn flags(home: &Path, app: &Path) -> Value {
    let ready = |key| location(home, app, key).is_some();
    json!({"photos":ready("photos"),"recordings":ready("recordings"),
           "languages":ready("languages"),"assistant":ready("assistant")})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let p = std::env::temp_dir().join(format!("shay-packs-{}-{time}", std::process::id()));
            fs::create_dir(&p).unwrap();
            Self(p.canonicalize().unwrap())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make(base: &Path, key: &str) -> Value {
        let mut files = json!({});
        for name in required(key) {
            let file = base.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"test").unwrap();
            #[cfg(unix)]
            if *name == "ffmpeg/ffmpeg" {
                fs::set_permissions(base.join(name), fs::Permissions::from_mode(0o700)).unwrap();
            }
            files[*name] = json!(4);
        }
        json!({"pack":key,"files":files})
    }

    #[test]
    fn checks_installed_marker_and_sizes() {
        let dir = Fixture::new();
        let home = dir.0.join("profile");
        let app = dir.0.join("app");
        let base = home.join(STORE).join("photos-vit");
        let mut manifest = make(&base, "photos");
        let marker = base.join("installed.json");
        assert_eq!(flags(&home, &app)["photos"], false);
        fs::write(&marker, manifest.to_string()).unwrap();
        assert_eq!(flags(&home, &app)["photos"], true);
        fs::write(base.parent().unwrap().join("outside"), b"test").unwrap();
        manifest["files"]["../outside"] = json!(4);
        fs::write(&marker, manifest.to_string()).unwrap();
        assert_eq!(flags(&home, &app)["photos"], false);
        fs::write(&marker, make(&base, "photos").to_string()).unwrap();
        fs::write(base.join("clip-vit/tokenizer.json"), b"larger").unwrap();
        assert_eq!(flags(&home, &app)["photos"], false);
    }

    #[test]
    fn bundled_models_require_complete_sets() {
        let dir = Fixture::new();
        let app = dir.0.join("app");
        let home = dir.0.join("empty");
        let base = app.join("models/search");
        make(&base, "recordings");
        make(&base, "assistant");
        assert_eq!(flags(&home, &app)["recordings"], true);
        assert_eq!(flags(&home, &app)["assistant"], false);
        fs::remove_file(base.join("speaker/model.onnx")).unwrap();
        assert_eq!(flags(&home, &app)["recordings"], false);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_linked_storage_markers_and_native_libraries() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;
        let dir = Fixture::new();
        let home = dir.0.join("profile");
        let app = dir.0.join("app");
        let folder = home.join(STORE).join("photos-vit");
        let manifest = make(&folder, "photos");
        let marker = folder.join("installed.json");
        fs::write(&marker, manifest.to_string())?;
        assert_eq!(flags(&home, &app)["photos"], true);
        let alternate = dir.0.join("other");
        symlink(&home, &alternate)?;
        assert_eq!(flags(&alternate, &app)["photos"], false);
        for target in [marker, folder.join("lib")] {
            let renamed = dir.0.join("real");
            fs::rename(&target, &renamed)?;
            symlink(&renamed, &target)?;
            assert_eq!(flags(&home, &app)["photos"], false);
            fs::remove_file(&target)?;
            fs::rename(&renamed, &target)?;
        }
        Ok(())
    }
}
