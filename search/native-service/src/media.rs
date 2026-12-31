//! File decoding stays in the short-lived indexer or the isolated example reader.
use crate::{packs, walker};
use anyhow::{Context, Result, ensure};
use image::{RgbImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use shay_embedding::{Vision, unit};
use std::path::{Path, PathBuf};
mod photos;

#[derive(Default)]
pub struct Part {
    pub text: String,
    pub page: Option<i64>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub words: Option<String>,
    pub visual: Option<Vec<f32>>,
    pub preview: Option<Vec<u8>>,
}

impl Part {
    pub fn text(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
    fn passage((text, page): (String, Option<i64>)) -> Self {
        Self {
            text,
            page,
            ..Self::default()
        }
    }
}

pub struct Media<'a> {
    app: &'a Path,
    photos: Option<PathBuf>,
    recordings: Option<PathBuf>,
    vision: Option<Vision>,
}

fn preview(img: &RgbImage) -> Result<Vec<u8>> {
    let edge = img.width().max(img.height());
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 75);
    if edge <= 120 {
        encoder.encode_image(img)?
    } else {
        let scale = |x: u32| ((x * 120 + edge / 2) / edge).max(1);
        encoder.encode_image(&image::imageops::resize(
            img,
            scale(img.width()),
            scale(img.height()),
            FilterType::Lanczos3,
        ))?;
    }
    Ok(out)
}
fn rgb(f: shay_recordings::Frame) -> Result<RgbImage> {
    RgbImage::from_raw(f.width, f.height, f.rgb).context("invalid video frame")
}
fn ocr(img: &RgbImage) -> Result<String> {
    shay_documents::ocr(img.as_raw(), img.width(), img.height())
}

impl<'a> Media<'a> {
    pub fn new(home: &Path, app: &'a Path) -> Self {
        Self {
            app,
            photos: packs::location(home, app, "photos"),
            recordings: packs::location(home, app, "recordings"),
            vision: None,
        }
    }

    pub fn gap(&self, kind: &str) -> Option<&'static str> {
        match kind {
            "audio" | "video" if self.recordings.is_none() => Some("recordings"),
            "image" | "video" if self.photos.is_none() => Some("photos"),
            _ => None,
        }
    }

    fn vector(&mut self, img: &RgbImage) -> Result<Vec<f32>> {
        if self.vision.is_none() {
            let clip = self
                .photos
                .as_ref()
                .context("Photos required")?
                .join("clip-vit");
            self.vision = Some(Vision::open(self.app, &clip)?)
        }
        self.vision.as_mut().unwrap().embed(&photos::crop(img))
    }

    pub fn example(&mut self, path: &Path) -> Result<Vec<f32>> {
        ensure!(walker::allowed_file(path), "example unavailable");
        if crate::names::kind(path) == "image" {
            let img = photos::decode(path, self.photos.as_deref())?;
            return self.vector(&img);
        }
        let pack = self
            .recordings
            .clone()
            .context("Recordings required for clips")?;
        let mut total = vec![0f32; 512];
        shay_recordings::frames(path, &pack, 8, |f| {
            for (sum, v) in total.iter_mut().zip(self.vector(&rgb(f)?)?) {
                *sum += v
            }
            Ok(())
        })?;
        unit(&total)
    }

    pub fn extract(&mut self, path: &Path, kind: &str) -> Result<Vec<Part>> {
        ensure!(walker::allowed_file(path), "file unavailable");
        let ext = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match kind {
            "image" => {
                if self.photos.is_none() && photos::needs_pack(&ext) {
                    return Ok(vec![]);
                }
                let img = photos::decode(path, self.photos.as_deref())?;
                let meta = if self.photos.is_some() {
                    photos::metadata(path).unwrap_or_default()
                } else {
                    String::new()
                };
                let text = format!("{meta}\n{}", ocr(&img)?);
                let mut parts: Vec<_> = shay_documents::passages(&text, None)
                    .into_iter()
                    .map(Part::passage)
                    .collect();
                if parts.is_empty() {
                    parts.push(Part::default());
                }
                if self.photos.is_some() {
                    parts[0].visual = Some(self.vector(&img)?)
                }
                parts[0].preview = Some(preview(&img)?);
                Ok(parts)
            }
            "video" | "audio" => {
                let Some(pack) = self.recordings.clone() else {
                    return Ok(vec![]);
                };
                let mut parts: Vec<_> = shay_recordings::speech(path, self.app, &pack)?
                    .into_iter()
                    .map(|s| Part {
                        text: s.text,
                        start: Some(s.start),
                        end: Some(s.end),
                        words: Some(s.words.to_string()),
                        ..Part::default()
                    })
                    .collect();
                if kind == "video" {
                    let mut cursor = 0;
                    let turns = parts.len();
                    shay_recordings::frames(path, &pack, usize::MAX, |f| {
                        let start = f.start;
                        let img = rgb(f)?;
                        let mut text = ocr(&img)?;
                        while cursor < turns && parts[cursor].end.unwrap() < start - 0.5 {
                            cursor += 1;
                        }
                        if cursor < turns && parts[cursor].start.unwrap() <= start + 2.0 {
                            text = format!("{text}\n{}", parts[cursor].text).trim().to_owned();
                        }
                        parts.push(Part {
                            text: text.chars().take(1200).collect(),
                            start: Some((start * 1000.).round() / 1000.),
                            visual: if self.photos.is_some() {
                                Some(self.vector(&img)?)
                            } else {
                                None
                            },
                            preview: Some(preview(&img)?),
                            ..Part::default()
                        });
                        Ok(())
                    })?;
                }
                Ok(parts)
            }
            _ if matches!(
                ext.as_str(),
                "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "pdf"
            ) =>
            {
                Ok(shay_documents::extract(path, self.app)?
                    .into_iter()
                    .map(Part::passage)
                    .collect())
            }
            _ => Ok(vec![]),
        }
    }
}
