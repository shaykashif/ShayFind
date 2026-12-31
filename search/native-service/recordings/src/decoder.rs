//! FFmpeg receives only an inherited seekable descriptor. No user-controlled
//! filenames, nested documents, playlists or external protocols reach it.
use crate::Frame;
use anyhow::{Context, Result, bail, ensure};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const FORMATS: &str =
    "mov,mp4,m4a,3gp,3g2,mj2,m4v,matroska,webm,avi,asf,mpeg,mpegts,flv,flac,ogg,wav,mp3,aac,aiff";

struct Decoder {
    child: Child,
    output: BufReader<ChildStdout>,
    timestamps: Receiver<f64>,
    status: Option<JoinHandle<(bool, Option<f64>)>>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.status.take() {
            let _ = handle.join();
        }
    }
}

impl Decoder {
    fn new(path: &Path, pack: &Path, audio: bool) -> Result<Self> {
        ensure!(
            path.is_absolute() && pack.is_absolute(),
            "expected absolute paths"
        );
        let mut cmd = Command::new(
            pack.join("ffmpeg")
                .join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX)),
        );
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cmd.current_dir(pack.join("ffmpeg"))
            .stdin(Stdio::from(File::open(path)?))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("FFREPORT")
            .env_remove("AV_LOG_FORCE_COLOR")
            .args([
                "-nostdin",
                "-hide_banner",
                "-nostats",
                "-loglevel",
                "info",
                "-protocol_whitelist",
                "fd",
                "-format_whitelist",
                FORMATS,
                "-threads",
                "3",
                "-fd",
                "0",
                "-i",
                "fd:",
                "-sn",
                "-dn",
            ]);
        if audio {
            cmd.args([
                "-debug_ts",
                "-map",
                "0:a:0?",
                "-vn",
                "-af",
                "aresample=16000,ashowinfo",
                "-ac",
                "1",
                "-ar",
                "16000",
                "-f",
                "f32le",
                "pipe:1",
            ]);
        } else {
            cmd.args(["-map","0:v:0?","-an","-vf",
                r"select=isnan(prev_selected_t)+gte(t-prev_selected_t\,0.49),scale=w=min(iw\,1600):h=min(ih\,1600):force_original_aspect_ratio=decrease:flags=bilinear,format=rgb24,showinfo",
                "-fps_mode","passthrough","-threads","1","-c:v","ppm","-f","image2pipe","pipe:1"]);
        }
        let mut child = cmd.spawn()?;
        let output = BufReader::new(child.stdout.take().context("missing frame pipe")?);
        let errors = child.stderr.take().context("missing timestamps")?;
        let (sender, timestamps) = mpsc::channel();
        let status = Some(thread::spawn(move || {
            let mut missing = false;
            let mut sent = false;
            let mut audio_end = None;
            let marker = if audio {
                "[Parsed_ashowinfo_"
            } else {
                "[Parsed_showinfo_"
            };
            // Drain stderr even when decoding only a portion of a file.
            for line in BufReader::new(errors).split(b'\n').map_while(Result::ok) {
                let msg = String::from_utf8_lossy(&line);
                // Older libavcodec builds return a full AAC frame even when
                // the last packet is shorter. Retain its presentation end so
                // padding does not alter Whisper's final feature frames.
                if audio
                    && msg.starts_with("[aist#")
                    && msg.contains("/aac @")
                    && msg.contains("] demuxer -> ")
                {
                    let seconds = |key: &str| {
                        msg.split_once(key)?
                            .1
                            .split_whitespace()
                            .next()?
                            .parse::<f64>()
                            .ok()
                    };
                    audio_end = seconds(" pkt_pts_time:")
                        .zip(seconds(" duration_time:"))
                        .filter(|(pts, dur)| pts.is_finite() && dur.is_finite() && *dur > 0.)
                        .map(|(pts, dur)| pts + dur);
                }
                missing |= msg.starts_with("[out#")
                    && msg.contains("Output file does not contain any stream");
                if (!audio || !sent)
                    && msg.starts_with(marker)
                    && let Some((_, pts)) = msg.split_once(" pts_time:")
                    && let Some(seconds) = pts
                        .split_whitespace()
                        .next()
                        .and_then(|s| s.parse::<f64>().ok())
                    && seconds.is_finite()
                {
                    if sender.send(seconds).is_err() {
                        break;
                    }
                    sent = true;
                }
            }
            (missing && !sent, audio_end)
        }));
        Ok(Self {
            child,
            output,
            timestamps,
            status,
        })
    }

    fn timestamp(&self) -> Result<f64> {
        self.timestamps
            .recv_timeout(Duration::from_secs(15))
            .context("missing stream timestamp")
    }

    fn finish(mut self) -> Result<Option<f64>> {
        let ok = self.child.wait()?.success();
        let (missing, end) = self.status.take().unwrap().join().unwrap_or_default();
        ensure!(ok || missing, "unreadable recording");
        Ok(end)
    }
}

fn small(rgb: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0; 128 * 72 * 3];
    for y in 0..72 {
        let sy = ((y as f64 + 0.5) * height as f64 / 72.0 - 0.5).max(0.0);
        let (y0, y1) = (sy as usize, (sy as usize + 1).min(height - 1));
        for x in 0..128 {
            let sx = ((x as f64 + 0.5) * width as f64 / 128.0 - 0.5).max(0.0);
            let (x0, x1) = (sx as usize, (sx as usize + 1).min(width - 1));
            for c in 0..3 {
                let line = |row: usize| {
                    let sample = |col| f64::from(rgb[(row * width + col) * 3 + c]);
                    sample(x0) * (1.0 - sx.fract()) + sample(x1) * sx.fract()
                };
                out[(y * 128 + x) * 3 + c] =
                    (line(y0) * (1.0 - sy.fract()) + line(y1) * sy.fract()).round() as u8;
            }
        }
    }
    out
}

fn delta(x: &[u8], y: &[u8]) -> (f64, f64) {
    let mut sum = 0;
    let mut changed = 0;
    for (a, b) in x.iter().zip(y) {
        let d = a.abs_diff(*b);
        sum += usize::from(d);
        changed += usize::from(d > 20);
    }
    (sum as f64 / x.len() as f64, changed as f64 / x.len() as f64)
}

/// Decode scene changes in presentation order. Supply 8 for a query by
/// example or usize::MAX for indexing. A frame never exceeds 1600x1600 RGB.
pub fn frames(
    path: &Path,
    pack: &Path,
    mut limit: usize,
    mut emit: impl FnMut(Frame) -> Result<()>,
) -> Result<()> {
    let mut source = Decoder::new(path, pack, false)?;
    let mut previous: Option<Vec<u8>> = None;
    let mut selected: Option<Vec<u8>> = None;
    let mut last = -10.0;
    while limit != 0 {
        let mut header = String::new();
        let out = &mut source.output;
        if out.read_line(&mut header)? == 0 {
            return source.finish().map(|_| ());
        }
        ensure!(header == "P6\n", "invalid frame type");
        header.clear();
        out.read_line(&mut header)?;
        let mut dims = header.split_whitespace().map(str::parse::<usize>);
        let width = dims.next().context("missing frame width")??;
        let height = dims.next().context("missing frame height")??;
        ensure!(
            (1..=1600).contains(&width) && (1..=1600).contains(&height),
            "invalid frame size"
        );
        header.clear();
        out.read_line(&mut header)?;
        ensure!(header == "255\n", "invalid frame depth");
        let mut rgb = vec![0; width * height * 3];
        out.read_exact(&mut rgb)?;
        let start = source.timestamp()?.max(0.);
        let scaled = small(&rgb, width, height);
        let changed = previous.as_ref().is_none_or(|p| delta(p, &scaled).0 >= 23.);
        previous = Some(scaled.clone());
        if !changed {
            if start - last < 4.99 {
                continue;
            }
            if let Some(prior) = &selected {
                let (mean, fraction) = delta(prior, &scaled);
                if mean < 1.5 && fraction < 0.003 {
                    continue;
                }
            }
        }
        last = start;
        selected = Some(scaled);
        emit(Frame {
            start: (start * 1000.).round() / 1000.,
            rgb,
            width: width as u32,
            height: height as u32,
        })?;
        limit -= 1;
    }
    Ok(())
}

/// Bounded 120-second speech windows overlap by two seconds. The midpoint
/// ownership range keeps each decoded word in only one window.
pub fn windows(
    path: &Path,
    pack: &Path,
    mut emit: impl FnMut(f64, &[f32], f64, f64) -> Result<()>,
) -> Result<()> {
    const RATE: usize = 16000;
    const WINDOW: usize = RATE * 120;
    const OVERLAP: usize = RATE * 2;
    let mut source = Decoder::new(path, pack, true)?;
    let mut samples = Vec::with_capacity(WINDOW);
    let mut offset = None;
    let mut first = true;
    let mut block = [0u8; 32768];
    let mut carry = 0;
    loop {
        let read = source.output.read(&mut block[carry..])?;
        if read == 0 {
            break;
        }
        if offset.is_none() {
            offset = Some(source.timestamp()?);
        }
        let bytes = carry + read;
        for raw in block[..bytes].chunks_exact(4) {
            let v = f32::from_le_bytes(raw.try_into().unwrap());
            samples.push(if v.is_finite() { v.clamp(-1., 1.) } else { 0. });
            if samples.len() == WINDOW {
                let time = offset.unwrap();
                emit(time, &samples, if first { 0. } else { 1. }, 119.)?;
                samples.copy_within(WINDOW - OVERLAP.., 0);
                samples.truncate(OVERLAP);
                first = false;
                offset = Some(time + 118.);
            }
        }
        carry = bytes % 4;
        block.copy_within(bytes - carry..bytes, 0);
    }
    if carry != 0 {
        bail!("truncated audio");
    }
    let end = source.finish()?;
    if let (Some(end), Some(start)) = (end, offset) {
        let count = ((end - start) * RATE as f64).ceil() as usize;
        if count > 0 && count < samples.len() && samples.len() - count <= 4096 {
            samples.truncate(count);
        }
    }
    if !samples.is_empty() {
        emit(
            offset.unwrap(),
            &samples,
            if first { 0. } else { 1. },
            f64::INFINITY,
        )?;
    }
    Ok(())
}
