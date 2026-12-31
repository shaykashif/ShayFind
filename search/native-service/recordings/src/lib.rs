//! Local-only recording analysis. The caller checks the file policy before entry.
use anyhow::Result;
use serde_json::json;
use std::path::Path;
mod decoder;
mod features;
mod models;
mod whisper;
pub use decoder::frames;
use models::Models;
use whisper::{Whisper, Word};

pub struct Turn {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub words: serde_json::Value,
}

pub struct Frame {
    pub start: f64,
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn ms(s: f64) -> f64 {
    (s.max(0.) * 1000.).round() / 1000.
}

fn turn(
    x: &[f32],
    offset: f64,
    words: &[Word],
    centers: &mut Vec<Vec<f32>>,
    models: &mut Models,
) -> Result<Turn> {
    let begin = words[0].start;
    let end = words.last().unwrap().end.max(begin);
    let at = |time: f64| ((time * 16000.) as usize).min(x.len());
    let speaker = models.speaker(&x[at(begin)..at(end)], centers)?;
    let prefix = speaker
        .map(|n| format!("Speaker {n} · "))
        .unwrap_or_default();
    let text = words.iter().map(|w| w.text.as_str()).collect::<String>();
    let timing = words
        .iter()
        .map(|w| json!({"word":w.text.trim(),"start":ms(offset+w.start),"end":ms(offset+w.end)}))
        .collect();
    Ok(Turn {
        text: prefix + text.trim(),
        start: ms(offset + begin),
        end: ms(offset + end),
        words: serde_json::Value::Array(timing),
    })
}

/// VAD and Whisper use the same 16 kHz signal. Restore speech-to-file offsets
/// before assigning speaker IDs, word timestamps and overlap ownership.
pub fn speech(path: &Path, app: &Path, pack: &Path) -> Result<Vec<Turn>> {
    let mut engines = None;
    let mut centers = vec![];
    let mut turns = vec![];
    decoder::windows(path, pack, |offset, x, lower, upper| {
        if x.iter().all(|v| v.abs() < 0.0001) {
            return Ok(());
        }
        if engines.is_none() {
            engines = Some((Models::open(app, pack)?, Whisper::open(app, pack)?));
        }
        let (models, recognizer) = engines.as_mut().unwrap();
        let mut voiced = vec![];
        let mut spans = vec![];
        for section in models.ranges(x)? {
            let silence = section.start - voiced.len();
            voiced.extend_from_slice(&x[section]);
            spans.push((voiced.len(), silence));
        }
        if voiced.is_empty() {
            return Ok(());
        }
        for segment in recognizer.transcribe(&voiced)? {
            let mut buffer: Vec<Word> = vec![];
            for mut word in segment {
                let mid = ((word.start + word.end) * 8000.) as usize;
                let i = spans
                    .partition_point(|(end, _)| *end <= mid)
                    .min(spans.len() - 1);
                let shift = spans[i].1 as f64 / 16000.;
                word.start = ((word.start + shift) * 100.).round() / 100.;
                word.end = (((word.end + shift) * 100.).round() / 100.).max(word.start);
                if !(lower..upper).contains(&((word.start + word.end) / 2.)) {
                    continue;
                }
                if !buffer.is_empty()
                    && (word.end - buffer[0].start > 5.
                        || word.start - buffer.last().unwrap().end > 0.8)
                {
                    turns.push(turn(x, offset, &buffer, &mut centers, models)?);
                    buffer.clear();
                }
                buffer.push(word);
            }
            if !buffer.is_empty() {
                turns.push(turn(x, offset, &buffer, &mut centers, models)?);
            }
        }
        Ok(())
    })?;
    Ok(turns)
}
