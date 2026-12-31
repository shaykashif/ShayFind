//! Offline OCR through WinRT or system Tesseract. Only gray pixels go to
//! the OCR engine. Source filenames and image metadata never leave here.
use anyhow::{Result, ensure};
#[cfg(windows)]
use windows::{
    Foundation::Rect,
    Globalization::LanguageLayoutDirection,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrResult},
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

#[cfg(windows)]
struct Apartment;
#[cfg(windows)]
impl Drop for Apartment {
    fn drop(&mut self) {
        // Balanced with a successful RoInitialize on this worker thread.
        unsafe { RoUninitialize() }
    }
}

pub fn ocr(rgb: &[u8], width: u32, height: u32) -> Result<String> {
    ensure!(
        (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(3))
            == Some(rgb.len()),
        "Invalid RGB buffer"
    );
    if width.min(height) < 16 {
        return Ok(String::new());
    }
    let gray: Vec<u8> = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            ((19595 * u32::from(p[0]) + 38470 * u32::from(p[1]) + 7471 * u32::from(p[2]) + 32768)
                >> 16) as u8
        })
        .collect();
    recognize(gray, width as usize, height as usize)
}

pub fn recognize(gray: Vec<u8>, width: usize, height: usize) -> Result<String> {
    ensure!(
        width.checked_mul(height) == Some(gray.len()),
        "Invalid OCR buffer"
    );
    if width.min(height) < 16 {
        return Ok(String::new());
    }
    recognize_local(gray, width, height)
}

#[cfg(unix)]
fn recognize_local(gray: Vec<u8>, width: usize, height: usize) -> Result<String> {
    use std::path::Path;
    // Match the beta's fixed list. An executable in a library folder or
    // the caller's PATH must never be selected by the indexer.
    const SEARCH: &str = "/usr/bin:/usr/local/bin:/opt/homebrew/bin:/opt/local/bin:/snap/bin";
    let Some(exe) = SEARCH
        .split(':')
        .map(|p| Path::new(p).join("tesseract"))
        .find(|p| p.is_file())
    else {
        return Ok(String::new());
    };
    let (w, h) = dimensions(width, height, 3200);
    let pixels = resize(gray, width, height, w, h);
    // OCR is optional. Preserve the text layer and image embedding even if
    // the local engine is missing language data or fails on a page.
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["stdin", "stdout"])
        .env_clear()
        .env("PATH", SEARCH)
        .env("OMP_THREAD_LIMIT", "2")
        .current_dir("/");
    Ok(tesseract(cmd, &pixels, w, h, std::time::Duration::from_secs(20)).unwrap_or_default())
}

#[cfg(unix)]
fn tesseract(
    mut cmd: std::process::Command,
    pixels: &[u8],
    w: usize,
    h: usize,
    timeout: std::time::Duration,
) -> Result<String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    // Stream a binary grayscale PGM. Drain stdout concurrently so both a
    // blocked write and a very dense page are covered by the deadline.
    std::thread::scope(|s| {
        let writer = s.spawn(move || {
            write!(input, "P5\n{w} {h}\n255\n")?;
            input.write_all(pixels)
        });
        let reader = s.spawn(move || {
            let mut text = Vec::new();
            output.take(1 << 20).read_to_end(&mut text).map(|_| text)
        });
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    ensure!(status.success(), "Tesseract failed");
                    break;
                }
                Ok(None) if start.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    anyhow::bail!("Tesseract unavailable");
                }
            }
        }
        writer.join().unwrap()?;
        let bytes = reader.join().unwrap()?;
        Ok(String::from_utf8_lossy(&bytes).trim().into())
    })
}

#[cfg(windows)]
fn recognize_local(gray: Vec<u8>, width: usize, height: usize) -> Result<String> {
    // The indexer runs on an MTA worker. RoInitialize can be nested safely.
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let _apartment = Apartment;
    // Windows returns a null engine when no profile language supports OCR.
    let engine = match OcrEngine::TryCreateFromUserProfileLanguages() {
        Ok(engine) => engine,
        Err(e) if e.code() == windows::core::Error::empty().code() => return Ok(String::new()),
        Err(e) => return Err(e.into()),
    };
    let edge = OcrEngine::MaxImageDimension()?.min(3200) as usize;
    ensure!(edge > 0, "Invalid OCR image limit");
    let (w, h) = dimensions(width, height, edge);
    let pixels = resize(gray, width, height, w, h);
    let writer = DataWriter::new()?;
    writer.WriteBytes(&pixels)?;
    let data = writer.DetachBuffer()?;
    let bitmap =
        SoftwareBitmap::CreateCopyFromBuffer(&data, BitmapPixelFormat::Gray8, w as i32, h as i32)?;
    let output = engine.RecognizeAsync(&bitmap)?.join();
    bitmap.Close()?;
    let output = output?;
    let language = engine.RecognizerLanguage()?;
    let tag = language.LanguageTag()?.to_string();
    if language.LayoutDirection()? != LanguageLayoutDirection::Ltr
        || tag.starts_with("zh")
        || tag.starts_with("ja")
    {
        let mut lines = Vec::new();
        for line in output.Lines()? {
            lines.push(line.Text()?.to_string());
        }
        return Ok(lines.join("\n"));
    }
    layout(output)
}

#[cfg(windows)]
fn layout(result: OcrResult) -> Result<String> {
    let mut words = Vec::new();
    for line in result.Lines()? {
        for word in line.Words()? {
            let rect = word.BoundingRect()?;
            words.push((rect, word.Text()?.to_string()));
        }
    }
    Ok(rows(words))
}

#[cfg(windows)]
fn rows(mut words: Vec<(Rect, String)>) -> String {
    let center = |r: Rect| r.Y as f64 + r.Height as f64 / 2.;
    words.sort_by(|a, b| center(a.0).total_cmp(&center(b.0)));
    let mut text = String::new();
    let mut rest = words.as_mut_slice();
    while let Some((first, _)) = rest.first() {
        let top = center(*first);
        let end = rest
            .iter()
            .position(|(r, _)| center(*r) - top > 3f64.max(r.Height as f64 * 0.55))
            .unwrap_or(rest.len());
        let (line, other) = rest.split_at_mut(end);
        rest = other;
        line.sort_by(|a, b| a.0.X.total_cmp(&b.0.X));
        if !text.is_empty() {
            text.push('\n');
        }
        let mut right = None;
        for (r, word) in line {
            if let Some(last) = right {
                text.push(if r.X as f64 - last > r.Height as f64 * 1.5 {
                    '\t'
                } else {
                    ' '
                });
            }
            text.push_str(word);
            right = Some(r.X as f64 + r.Width as f64);
        }
    }
    text
}

fn dimensions(w: usize, h: usize, edge: usize) -> (usize, usize) {
    if w.max(h) < 1000 && w.max(h) * 2 <= edge {
        return (w * 2, h * 2);
    }
    if w.max(h) <= edge {
        return (w, h);
    }
    let aspect = w as f64 / h as f64;
    if w < h {
        (((edge as f64 * aspect).round() as usize).max(1), edge)
    } else {
        let y = edge as f64 / aspect;
        let lo = y.floor().max(1.);
        let hi = y.ceil();
        let best = if (edge as f64 / lo - aspect).abs() <= (edge as f64 / hi - aspect).abs() {
            lo
        } else {
            hi
        };
        (edge, best as usize)
    }
}

// Separable bicubic filtering of the gray thumbnail. Keep each pass in
// byte space, including the beta's fixed-point rounding at pixel edges.
struct Kernel {
    start: usize,
    weights: Vec<i32>,
}

fn kernels(before: usize, after: usize) -> Vec<Kernel> {
    let ratio = before as f64 / after as f64;
    let scale = ratio.max(1.);
    (0..after)
        .map(|to| {
            let center = (to as f64 + 0.5) * ratio;
            let start = (center - 2. * scale + 0.5) as usize;
            let end = before.min((center + 2. * scale + 0.5) as usize);
            let factors: Vec<f64> = (start..end)
                .map(|from| {
                    let x = ((from as f64 + 0.5 - center) / scale).abs();
                    if x < 1. {
                        ((1.5 * x - 2.5) * x) * x + 1.
                    } else if x < 2. {
                        ((-0.5 * x + 2.5) * x - 4.) * x + 2.
                    } else {
                        0.
                    }
                })
                .collect();
            let sum: f64 = factors.iter().sum();
            let weights = factors
                .iter()
                .map(|k| (k / sum * 4_194_304.).round() as i32)
                .collect();
            Kernel { start, weights }
        })
        .collect()
}

impl Kernel {
    fn apply(&self, row: &[u8], stride: usize) -> u8 {
        let mut sum = 1 << 21;
        for (j, weight) in self.weights.iter().enumerate() {
            sum += *weight * row[(self.start + j) * stride] as i32;
        }
        (sum >> 22).clamp(0, 255) as u8
    }
}

fn resize(mut pixels: Vec<u8>, w: usize, h: usize, width: usize, height: usize) -> Vec<u8> {
    if width != w {
        let columns = kernels(w, width);
        let mut tmp = Vec::with_capacity(width * h);
        for row in pixels.chunks_exact(w) {
            tmp.extend(columns.iter().map(|k| k.apply(row, 1)));
        }
        pixels = tmp;
    }
    if height == h {
        return pixels;
    }
    let mut output = Vec::with_capacity(width * height);
    for row in kernels(h, height) {
        output.extend((0..width).map(|col| row.apply(&pixels[col..], width)));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn column_alignment() {
        let word = |x, y, txt: &str| {
            (
                Rect {
                    X: x,
                    Y: y,
                    Width: 32.,
                    Height: 15.,
                },
                txt.to_owned(),
            )
        };
        assert_eq!(
            rows(vec![
                word(150., 2., "Total"),
                word(2., 8., "Game"),
                word(2., 33., "New"),
                word(38., 34., "York")
            ]),
            "Game\tTotal\nNew York"
        );
    }

    #[cfg(unix)]
    #[test]
    fn pixel_pipe_and_timeout() {
        use std::{process::Command, time::Duration};
        let echo = Command::new("/bin/cat");
        let bytes = tesseract(echo, b"abcd", 2, 2, Duration::from_secs(2)).unwrap();
        assert_eq!(bytes, "P5\n2 2\n255\nabcd");
        let mut blocked = Command::new("/bin/sleep");
        blocked.arg("10");
        assert!(
            tesseract(
                blocked,
                &vec![0; 4 << 20],
                2048,
                2048,
                Duration::from_millis(20)
            )
            .is_err()
        );
    }

    #[test]
    fn scaling() {
        assert_eq!(dimensions(650, 250, 3200), (1300, 500));
        assert_eq!(dimensions(1800, 90, 3200), (1800, 90));
        assert_eq!(dimensions(6400, 3100, 3200), (3200, 1550));
        assert_eq!(
            resize(vec![0, 255], 2, 1, 4, 2),
            [0, 53, 202, 255, 0, 53, 202, 255]
        );
        assert!(ocr(&[0; 5], 2, 1).is_err());
    }
}
