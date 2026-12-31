//! One private pipe for each child. No socket, command-line password or key file.
use eframe::egui;
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
};
use zeroize::Zeroizing;

pub struct Pipe {
    pub input: Option<ChildStdin>,
    pub replies: Receiver<Value>,
}

impl Pipe {
    fn spawn(ctx: &egui::Context, args: &[&str]) -> io::Result<Self> {
        let exe = std::env::current_exe()?.with_file_name("ShayFindService");
        let mut child = Command::new(exe)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = child.stdout.take().unwrap();
        let input = child.stdin.take();
        let (tx, replies) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(reply) = serde_json::from_str(&line) {
                    if tx.send(reply).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
            let _ = child.wait();
            drop(tx);
            ctx.request_repaint();
        });
        Ok(Self { input, replies })
    }

    pub fn unlock(ctx: &egui::Context, password: Zeroizing<String>) -> io::Result<Self> {
        let mut child = Self::spawn(ctx, &["--unlock"])?;
        let input = child.input.as_mut().unwrap();
        input.write_all(&(password.len() as u32).to_le_bytes())?;
        input.write_all(password.as_bytes())?;
        Ok(child)
    }

    pub fn installer(ctx: &egui::Context, id: &str) -> io::Result<Self> {
        Self::spawn(ctx, &["--install-packs", id])
    }

    pub fn send(&mut self, request: Value) -> io::Result<()> {
        writeln!(self.input.as_mut().unwrap(), "{request}")
    }
}

pub fn choose(folder: bool) -> Option<String> {
    #[cfg(target_os = "macos")]
    let chosen = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            if folder {
                "POSIX path of (choose folder with prompt \"Choose a local folder\")"
            } else {
                "POSIX path of (choose file with prompt \"Choose an example photo or video\")"
            },
        ])
        .output();
    #[cfg(target_os = "linux")]
    let chosen = if std::path::Path::new("/usr/bin/zenity").exists() {
        let mut cmd = Command::new("/usr/bin/zenity");
        cmd.arg("--file-selection");
        if folder {
            cmd.arg("--directory");
        }
        cmd.output()
    } else {
        Command::new("/usr/bin/kdialog")
            .arg(if folder {
                "--getexistingdirectory"
            } else {
                "--getopenfilename"
            })
            .output()
    };
    let out = chosen.ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    out.status
        .success()
        .then(|| path.trim_end_matches('\n').to_owned())
}
