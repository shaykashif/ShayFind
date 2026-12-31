//! Select specific native files from hash-verified ZIPs. Never derive
//! destinations from archive paths or execute an installation script.
use super::{MIB, check, output};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::atomic::AtomicBool,
};
use zip::ZipArchive;

pub type Mapping = Vec<(&'static str, String)>;

#[test]
#[cfg(windows)]
fn heif_maps_the_archive_paths_before_installation() {
    let mapping = files("pi-heif").unwrap();
    let libraries = mapping
        .iter()
        .filter(|(_, target)| target.ends_with(".dll"))
        .collect::<Vec<_>>();
    assert_eq!(libraries.len(), 5);
    for (source, target) in libraries {
        assert_eq!(
            source.strip_prefix("pi_heif-1.4.0.data/platlib/"),
            target.strip_prefix("lib/")
        );
    }
}

pub fn files(source: &str) -> Option<Mapping> {
    let mut out = vec![];
    #[cfg(unix)]
    out.extend(super::posix::libraries(source));
    let mut add = |name, target: &str| out.push((name, target.to_owned()));
    match source {
        "pi-heif" => {
            #[cfg(windows)]
            for name in [
                "pi_heif-1.4.0.data/platlib/libde265-0-aa0625e0aec56a9d4310a2447674dd8a.dll",
                "pi_heif-1.4.0.data/platlib/libgcc_s_seh-1-70f48b1fbf7790872df2fde4b79a7c3b.dll",
                "pi_heif-1.4.0.data/platlib/libheif-75127e764628a95f6db9f5070bfc87cb.dll",
                "pi_heif-1.4.0.data/platlib/libstdc++-6-110c9d51f08f0d1d0f38fa2f49cf7128.dll",
                "pi_heif-1.4.0.data/platlib/libwinpthread-1-1be1ab2940d5d04137beed0ce27c7f8a.dll",
            ] {
                let dll = name.rsplit('/').next().unwrap();
                add(name, &format!("lib/{dll}"));
            }
            add(
                "pi_heif-1.4.0.dist-info/licenses/LICENSE.txt",
                "licenses/pi-heif/LICENSE.txt",
            );
            add(
                "pi_heif-1.4.0.dist-info/licenses/LICENSES_bundled.txt",
                "licenses/pi-heif/LICENSES_bundled.txt",
            );
        }
        "rawpy" => {
            #[cfg(windows)]
            {
                add("rawpy/raw_r.dll", "lib/raw_r.dll");
                add("rawpy/vcomp140.dll", "lib/vcomp140.dll");
            }
            add(
                "rawpy-0.28.0.dist-info/licenses/LICENSE",
                "licenses/rawpy/LICENSE",
            );
            add(
                "rawpy-0.28.0.dist-info/licenses/LICENSE.LibRaw",
                "licenses/rawpy/LICENSE.LibRaw",
            );
        }
        "ctranslate2" => {
            #[cfg(windows)]
            {
                add("ctranslate2/ctranslate2.dll", "ctranslate2/ctranslate2.dll");
                add("ctranslate2/libiomp5md.dll", "ctranslate2/libiomp5md.dll");
            }
        }
        "faster-whisper" => {
            add(
                "faster_whisper/assets/silero_vad_v6.onnx",
                "faster_whisper/assets/silero_vad_v6.onnx",
            );
            add(
                "faster_whisper-1.2.1.dist-info/LICENSE",
                "licenses/faster-whisper/LICENSE",
            );
        }
        "imageio-ffmpeg" => {
            #[cfg(windows)]
            add(
                "imageio_ffmpeg/binaries/ffmpeg-win-x86_64-v7.1.exe",
                "ffmpeg/ffmpeg.exe",
            );
            #[cfg(target_os = "macos")]
            add(
                "imageio_ffmpeg/binaries/ffmpeg-macos-aarch64-v7.1",
                "ffmpeg/ffmpeg",
            );
            #[cfg(target_os = "linux")]
            add(
                "imageio_ffmpeg/binaries/ffmpeg-linux-x86_64-v7.0.2",
                "ffmpeg/ffmpeg",
            );
            add(
                "imageio_ffmpeg-0.6.0.dist-info/LICENSE",
                "licenses/imageio-ffmpeg/LICENSE",
            );
        }
        #[cfg(windows)]
        "runtime.zip" => {
            // Pinned llama.cpp b13791 CPU completion backend only.
            for name in [
                "llama-completion.exe",
                "llama-completion-impl.dll",
                "llama-common.dll",
                "llama.dll",
                "ggml.dll",
                "ggml-base.dll",
                "libomp.dll",
                "LICENSE-LLVM-OpenMP",
                "ggml-cpu-alderlake.dll",
                "ggml-cpu-cannonlake.dll",
                "ggml-cpu-cascadelake.dll",
                "ggml-cpu-cooperlake.dll",
                "ggml-cpu-haswell.dll",
                "ggml-cpu-icelake.dll",
                "ggml-cpu-ivybridge.dll",
                "ggml-cpu-piledriver.dll",
                "ggml-cpu-sandybridge.dll",
                "ggml-cpu-sapphirerapids.dll",
                "ggml-cpu-skylakex.dll",
                "ggml-cpu-sse42.dll",
                "ggml-cpu-x64.dll",
                "ggml-cpu-zen4.dll",
            ] {
                add(name, &format!("assistant/{name}"));
            }
        }
        _ => return None,
    }
    Some(out)
}

pub fn unpack(
    source: File,
    mapping: Mapping,
    stage: &Path,
    sizes: &mut BTreeMap<String, u64>,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut zip = ZipArchive::new(source)?;
    ensure!(
        zip.decompressed_size()
            .is_some_and(|n| n <= u128::from(512 * MIB)),
        "Unexpected archive size."
    );
    let mut buffer = vec![0u8; 256 * 1024];
    for (name, target) in mapping {
        check(cancel)?;
        let item = zip
            .by_name(name)
            .map_err(|_| anyhow::anyhow!("Missing native component in downloaded archive."))?;
        let size = item.size();
        ensure!(item.is_file() && size > 0, "Invalid runtime file.");
        extract(item, size, stage, &target, cancel, &mut buffer)?;
        sizes.insert(target, size);
    }
    Ok(())
}

pub(super) fn extract(
    item: impl Read,
    size: u64,
    stage: &Path,
    target: &str,
    cancel: &AtomicBool,
    buffer: &mut [u8],
) -> Result<()> {
    let mut out = output(stage, target)?;
    let mut reader = item.take(size + 1);
    let mut written = 0;
    loop {
        check(cancel)?;
        let n = reader.read(buffer)?;
        if n == 0 {
            break;
        }
        written += n as u64;
        ensure!(written <= size, "Unexpected archive size.");
        out.write_all(&buffer[..n])?;
    }
    ensure!(written == size, "Incomplete runtime.");
    #[cfg(unix)]
    if matches!(target, "ffmpeg/ffmpeg" | "assistant/llama-completion") {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
