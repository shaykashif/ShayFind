use anyhow::{Context, Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use std::{
    fs::File,
    io::{BufReader, Cursor},
    path::Path,
};

mod camera;
const PIXELS: u64 = 90_000_000;
const MAX_FILE: u64 = 512 << 20;

fn raw(ext: &str) -> bool {
    matches!(
        ext,
        "arw"
            | "cr2"
            | "cr3"
            | "dng"
            | "nef"
            | "nrw"
            | "orf"
            | "pef"
            | "raf"
            | "raw"
            | "rw2"
            | "srw"
            | "3fr"
            | "rwl"
            | "sr2"
    )
}

pub fn needs_pack(ext: &str) -> bool {
    raw(ext) || matches!(ext, "heic" | "heif")
}

fn bounds(w: u32, h: u32) -> Result<()> {
    ensure!(
        w > 0 && h > 0 && w.max(h) <= 100_000 && u64::from(w) * u64::from(h) <= PIXELS,
        "invalid photo size"
    );
    Ok(())
}

fn avif(bytes: &[u8]) -> Result<RgbImage> {
    use avif_decode::{Decoder, Image};
    macro_rules! convert {
        ($img:expr, $pixel:ident, $channels:expr) => {{
            let (buf, w, h) = $img.into_contiguous_buf();
            bounds(w.try_into()?, h.try_into()?)?;
            let data = buf
                .into_iter()
                .flat_map(|$pixel| $channels)
                .collect::<Vec<u8>>();
            RgbImage::from_raw(w as u32, h as u32, data).context("invalid AVIF pixels")
        }};
    }
    match Decoder::from_avif(bytes)?.to_image()? {
        Image::Rgb8(i) => convert!(i, p, [p.r, p.g, p.b]),
        Image::Rgba8(i) => convert!(i, p, [p.r, p.g, p.b]),
        Image::Rgb16(i) => convert!(i, p, [(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8]),
        Image::Rgba16(i) => convert!(i, p, [(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8]),
        Image::Gray8(i) => convert!(i, p, [p.value(); 3]),
        Image::Gray16(i) => convert!(i, p, [(p.value() >> 8) as u8; 3]),
    }
}

fn raster(input: impl std::io::BufRead + std::io::Seek) -> Result<RgbImage> {
    let mut reader = ImageReader::new(input).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(512 << 20);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    bounds(w, h)?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder)?;
    if let Some(o) = orientation {
        img.apply_orientation(o)
    }
    Ok(img.into_rgb8())
}

pub fn decode(path: &Path, pack: Option<&Path>) -> Result<RgbImage> {
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ensure!(
        path.metadata()?.len() <= MAX_FILE,
        "image file exceeds limit"
    );
    let img = if raw(&ext) {
        camera::raw(path, pack.context("Photos required")?)?
    } else if matches!(ext.as_str(), "heic" | "heif") {
        camera::heif(path, pack.context("Photos required")?)?
    } else if ext == "avif" {
        avif(&std::fs::read(path)?)?
    } else {
        raster(BufReader::new(File::open(path)?))?
    };
    bounds(img.width(), img.height())?;
    if img.width().max(img.height()) <= 3500 {
        return Ok(img);
    }
    Ok(DynamicImage::ImageRgb8(img)
        .resize(3500, 3500, image::imageops::FilterType::CatmullRom)
        .into_rgb8())
}

pub fn metadata(path: &Path) -> Result<String> {
    use exif::{In, Tag, Value};
    let exif = exif::Reader::new().read_from_container(&mut BufReader::new(File::open(path)?))?;
    let mut fields = Vec::new();
    for (name, tag) in [
        ("Make", Tag::Make),
        ("Model", Tag::Model),
        ("LensModel", Tag::LensModel),
        ("DateTimeOriginal", Tag::DateTimeOriginal),
        ("FocalLength", Tag::FocalLength),
        ("FNumber", Tag::FNumber),
        ("ISOSpeedRatings", Tag::PhotographicSensitivity),
        ("ExposureTime", Tag::ExposureTime),
    ] {
        if let Some(field) = exif.get_field(tag, In::PRIMARY) {
            let text = match &field.value {
                Value::Ascii(v) if !v.is_empty() => String::from_utf8_lossy(&v[0]).to_string(),
                Value::Rational(r) if r.len() == 1 && r[0].denom != 0 => {
                    let (mut a, mut b) = (r[0].num, r[0].denom);
                    while b != 0 {
                        (a, b) = (b, a % b)
                    }
                    let (n, d) = (r[0].num / a, r[0].denom / a);
                    if d == 1 {
                        n.to_string()
                    } else {
                        format!("{n}/{d}")
                    }
                }
                _ => field.display_value().to_string(),
            };
            fields.push(format!(
                "{name} {}",
                text.chars().take(120).collect::<String>()
            ))
        }
    }
    Ok(fields.join("  "))
}

// Center crop and bicubic filter in two byte-quantized passes. Keep the
// fractional crop offset for odd dimensions, as in the original processor.
fn weights(size: usize, side: usize) -> Vec<Vec<(usize, i32)>> {
    let scale = side as f64 / 224.;
    let filter = scale.max(1.);
    (0..224)
        .map(|i| {
            let center = (size - side) as f64 / 2. + (i as f64 + 0.5) * scale;
            let start = (center - 2. * filter + 0.5) as usize;
            let end = size.min((center + 2. * filter + 0.5) as usize);
            let taps = (start..end)
                .map(|x| {
                    let t = ((x as f64 + 0.5 - center) / filter).abs();
                    let weight = if t < 1. {
                        (1.5 * t - 2.5) * t * t + 1.
                    } else if t < 2. {
                        ((-0.5 * t + 2.5) * t - 4.) * t + 2.
                    } else {
                        0.
                    };
                    (x, weight)
                })
                .collect::<Vec<_>>();
            let total = taps.iter().map(|x| x.1).sum::<f64>();
            taps.into_iter()
                .map(|(x, w)| (x, (w / total * 4194304.).round() as i32))
                .collect()
        })
        .collect()
}

fn sample(row: &[u8], step: usize, weights: &[(usize, i32)]) -> [u8; 3] {
    let mut sums = [1i32 << 21; 3];
    for &(i, c) in weights {
        let p = &row[i * step..];
        for channel in 0..3 {
            sums[channel] += i32::from(p[channel]) * c;
        }
    }
    sums.map(|v| (v >> 22).clamp(0, 255) as u8)
}

pub fn crop(img: &RgbImage) -> Vec<u8> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let side = w.min(h);
    let xs = weights(w, side);
    let ys = weights(h, side);
    let mut horizontal = Vec::with_capacity(224 * 3 * h);
    for row in img.as_raw().chunks_exact(3 * w) {
        for col in &xs {
            horizontal.extend(sample(row, 3, col))
        }
    }
    let mut out = Vec::with_capacity(224 * 224 * 3);
    for row in &ys {
        for x in 0..224 {
            out.extend(sample(&horizontal[x * 3..], 224 * 3, row))
        }
    }
    out
}

#[test]
fn preserves_flat_colors_and_crop_center() {
    for (w, h) in [(1, 1), (101, 82), (512, 512), (400, 617)] {
        let img = RgbImage::from_pixel(w, h, image::Rgb([20, 128, 240]));
        assert_eq!(crop(&img), [20, 128, 240].repeat(224 * 224))
    }
}
