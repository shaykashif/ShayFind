//! Local desktop service. Indexing and inference run in short-lived children.
mod assistant;
mod broker;
mod engine;
mod file_rank;
#[cfg(windows)]
mod files;
#[cfg(unix)]
#[path = "unix_files.rs"]
mod files;
mod host;
mod index;
mod media;
mod names;
mod neighbors;
#[cfg(unix)]
mod profile;
use shay_installer::packs;
mod reader;
mod relevance;
#[allow(dead_code)]
#[path = "../../rust-prototype/src/bin/text.rs"]
mod text;
#[allow(dead_code)]
#[cfg(windows)]
#[path = "../../rust-prototype/src/scan/mod.rs"]
mod walker;
#[cfg(unix)]
#[path = "unix_walker.rs"]
mod walker;

use anyhow::{Context, Result, bail};
use std::{
    env,
    path::PathBuf,
    process::{Command, ExitCode},
};

fn background(path: PathBuf) -> Command {
    let cmd = Command::new(path);
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = cmd;
        cmd.creation_flags(0x08000000);
        cmd
    };
    cmd
}

fn run() -> Result<u8> {
    let app = env::current_exe()?
        .parent()
        .context("no app folder")?
        .to_owned();
    #[cfg(unix)]
    let home = profile::location().context("missing profile")?;
    #[cfg(windows)]
    let home = match env::var_os("SHAYFIND_TEST_HOME") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(env::var_os("LOCALAPPDATA").context("missing profile")?).join(
            if app.join("TEXT-ONLY.txt").is_file() {
                "ShayFind-TextPreview"
            } else {
                "ShayFind-NativeV3"
            },
        ),
    };
    if !home.is_absolute() {
        bail!("Expected an absolute profile")
    }
    let option = env::args().nth(1);
    #[cfg(unix)]
    match option.as_deref() {
        Some("--unlock") => {
            use std::io::Read;
            let mut input = std::io::stdin().lock();
            let mut size = [0; 4];
            input.read_exact(&mut size)?;
            let count = u32::from_le_bytes(size) as usize;
            anyhow::ensure!((1..=65536).contains(&count), "invalid passphrase size");
            let mut password = zeroize::Zeroizing::new(vec![0u8; count]);
            input.read_exact(&mut password)?;
            shay_store::unlock(&home, &password)?;
        }
        Some("--reader" | "--index" | "--updates") | None => shay_store::accept_key(&home)?,
        _ => {}
    }
    match option.as_deref() {
        Some("--install-packs") => {
            shay_installer::run(&env::args().skip(2).collect::<Vec<_>>(), &home)?;
            Ok(0)
        }
        Some("--reader") => {
            reader::serve(&app, &home)?;
            Ok(0)
        }
        Some("--index" | "--updates") => {
            let mut changes = Vec::new();
            if option.as_deref() == Some("--updates") {
                use std::io::{BufRead, Read};
                let mut line = String::new();
                std::io::stdin().lock().take(4096).read_line(&mut line)?;
                anyhow::ensure!(line.ends_with('\n'), "missing update frame");
                changes = serde_json::from_str::<Vec<PathBuf>>(&line)?;
                anyhow::ensure!(changes.len() <= 64, "too many updates");
            }
            std::thread::spawn(|| {
                let mut s = String::new();
                let _ = std::io::stdin().read_line(&mut s);
                std::process::exit(1);
            });
            index::run(&home, &app, &changes)
        }
        #[cfg(unix)]
        Some("--unlock") => {
            host::serve(home, app)?;
            Ok(0)
        }
        None => {
            host::serve(home, app)?;
            Ok(0)
        }
        _ => bail!("Unknown option"),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            if env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                eprintln!("{err:#}");
            }
            ExitCode::FAILURE
        }
    }
}
