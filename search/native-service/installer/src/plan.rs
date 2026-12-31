//! Freeze the same manifests as the published beta at compile time. A changed
//! digest must be reviewed before a new model or decoder can be installed.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const KEYS: [&str; 4] = ["photos", "recordings", "languages", "assistant"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    #[serde(alias = "name")]
    pub path: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

pub type Plan = BTreeMap<String, Vec<Item>>;
type Canonical = BTreeMap<String, Vec<BTreeMap<String, Value>>>;
const INVALID: &str = "Damaged model list. Reinstall ShayFind.";

fn pinned(data: &[u8], hash: &str) -> Result<Plan> {
    let entries: Canonical = serde_json::from_slice(data)?;
    let bytes = serde_json::to_vec(&entries)?;
    ensure!(hex(&Sha256::digest(&bytes)) == hash, INVALID);
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn plan() -> Result<Plan> {
    let mut result = pinned(
        include_bytes!("../../../pack_models.json"),
        "9a8cfda7ed63933ca94e30f90a2837a6fce6824e51de510c31beb22cabdba6e4",
    )?;
    let mut recordings: Vec<Item> = serde_json::from_slice(include_bytes!("recordings.json"))?;
    #[cfg(windows)]
    let mut sources = pinned(
        include_bytes!("../../../pack_wheels.json"),
        "9d232710c7ebfa559f19c8ffcf4a7aa299c494ad057bede11df2c61b10c328fb",
    )?;
    #[cfg(unix)]
    let mut sources = posix_sources(&mut result, &mut recordings)?;
    // Wheels are just pinned ZIP sources for native libraries, ONNX and
    // notices. No Python file, extension, metadata or installer is loaded.
    for (key, names) in [
        ("photos", ["pi-heif", "rawpy"]),
        ("recordings", ["ctranslate2", "faster-whisper"]),
    ] {
        let items = sources
            .remove(key)
            .ok_or_else(|| anyhow::anyhow!(INVALID))?;
        let group = result.get_mut(key).unwrap();
        for item in items {
            if names.contains(&item.path.as_str()) {
                group.push(item);
            }
        }
        ensure!(
            names
                .iter()
                .all(|name| group.iter().any(|item| item.path == *name)),
            INVALID
        );
    }
    result
        .get_mut("recordings")
        .unwrap()
        .append(&mut recordings);
    for key in KEYS {
        for item in &result[key] {
            super::https::address(&item.url)?;
            ensure!(
                item.size > 0
                    && item.sha256.len() == 64
                    && item.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                INVALID
            );
        }
    }
    Ok(result)
}

// Keep the Python beta's pinned llama.cpp builds and wheel manifest. Only
// extract the native components enumerated in archive.rs and posix.rs.
#[cfg(unix)]
fn posix_sources(models: &mut Plan, recordings: &mut [Item]) -> Result<Plan> {
    ensure!(
        cfg!(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "linux", target_arch = "x86_64")
        )),
        "This platform does not support optional models."
    );
    let data = include_str!("../../../posix_wheels.json").replace("\r\n", "\n");
    ensure!(
        hex(&Sha256::digest(data.as_bytes()))
            == "7f675ea69c2234fded9f2831dd25ab96e51cbc1ce3f8d7804719ef845b1b61df",
        INVALID
    );
    let mut systems: BTreeMap<String, Plan> = serde_json::from_str(&data)?;
    let (system, runtime, runtime_size, runtime_hash, ffmpeg, ffmpeg_size, ffmpeg_hash) = if cfg!(
        target_os = "macos"
    ) {
        (
            "macos-arm64",
            "macos-arm64",
            17968692,
            "c9f4df19633a383999d9821a9293bfccdfee9f6465f95b92e5dd751756788621",
            "40/5c/f3d8a657d362cc93b81aab8feda487317da5b5d31c0e1fdfd5e986e55d17/imageio_ffmpeg-0.6.0-py3-none-macosx_11_0_arm64.whl",
            21113891,
            "b1ae3173414b5fc5f538a726c4e48ea97edc0d2cdc11f103afee655c463fa742",
        )
    } else {
        (
            "linux-x86_64",
            "ubuntu-x64",
            24874296,
            "231c2c3a7c6390f41f88a6de35aaa21fc6e6fc969e66981aeb3eecc79ab25884",
            "a0/2d/43c8522a2038e9d0e7dbdf3a61195ecc31ca576fb1527a528c877e87d973/imageio_ffmpeg-0.6.0-py3-none-manylinux2014_x86_64.whl",
            29498237,
            "c7e46fcec401dd990405049d2e2f475e2b397779df2519b544b8aab515195282",
        )
    };
    let archive = models
        .get_mut("assistant")
        .unwrap()
        .iter_mut()
        .find(|v| v.path == "runtime.zip")
        .ok_or_else(|| anyhow::anyhow!(INVALID))?;
    *archive = Item {
        path: "runtime.tar.gz".into(),
        url: format!(
            "https://github.com/ggml-org/llama.cpp/releases/download/b13791/llama-b13791-bin-{runtime}.tar.gz"
        ),
        sha256: runtime_hash.into(),
        size: runtime_size,
    };
    for entry in recordings {
        if entry.path == "imageio-ffmpeg" {
            entry.url = format!("https://files.pythonhosted.org/packages/{ffmpeg}");
            entry.sha256 = ffmpeg_hash.into();
            entry.size = ffmpeg_size;
        } else if system == "linux-x86_64" && entry.path.starts_with("ffmpeg/COPYING.") {
            // GPLv2 and GPLv3 have identical digests on both pinned versions.
            entry.url = entry.url.replace("/n7.1/", "/n7.0.2/");
        }
    }
    systems
        .remove(system)
        .ok_or_else(|| anyhow::anyhow!(INVALID))
}

pub fn total(items: &[Item]) -> u64 {
    items.iter().map(|item| item.size).sum()
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(text, "{b:02x}").unwrap();
    }
    text
}
