//! Native ONNX sessions for Silero VAD and anonymous per-recording speakers.
use crate::features;
use anyhow::{Result, ensure};
use ort::{session::Session, value::Tensor};
use std::{ops::Range, path::Path};

pub struct Models {
    vad: Session,
    voice: Session,
}
fn unit(v: &mut [f32]) -> Result<()> {
    let x = v.iter().map(|s| s * s).sum::<f32>().sqrt();
    ensure!(x.is_finite() && x > 0., "invalid speaker feature");
    for s in v {
        *s /= x;
    }
    Ok(())
}

impl Models {
    pub fn open(app: &Path, pack: &Path) -> Result<Self> {
        let env = shay_embedding::environment(&shay_embedding::runtime(app))?;
        let load = |model: &str, threads: usize| -> Result<Session> {
            Ok(Session::builder(&env)?
                .with_intra_threads(threads)
                .map_err(ort::Error::<()>::from)?
                .with_config_entry("session.intra_op.allow_spinning", "0")
                .map_err(ort::Error::<()>::from)?
                .commit_from_file(pack.join(model))?)
        };
        Ok(Self {
            vad: load("faster_whisper/assets/silero_vad_v6.onnx", 1)?,
            voice: load("speaker/model.onnx", 3)?,
        })
    }

    pub fn ranges(&mut self, x: &[f32]) -> Result<Vec<Range<usize>>> {
        // Independent windows with overlapping 64-sample context, batched as
        // the v6 Silero graph expects. The graph itself unrolls the recurrence.
        let frames = x.len() / 512 + 1;
        let mut input = vec![0f32; frames * 576];
        for (i, row) in input.as_chunks_mut::<576>().0.iter_mut().enumerate() {
            let start = i * 512;
            if i > 0 {
                row[..64].copy_from_slice(&x[start - 64..start]);
            }
            let n = (x.len() - start).min(512);
            row[64..64 + n].copy_from_slice(&x[start..start + n]);
        }
        let state = || Tensor::from_array(([1usize, 1, 128], vec![0f32; 128]));
        let out = self.vad.run(ort::inputs! {
            "input"=>Tensor::from_array(([frames,576],input))?,
            "h"=>state()?, "c"=>state()?
        })?;
        let (_, probs) = out[0].try_extract_tensor::<f32>()?;
        ensure!(probs.len() == frames, "unexpected VAD output");
        Ok(intervals(probs, x.len()))
    }

    pub fn speaker(
        &mut self,
        samples: &[f32],
        centers: &mut Vec<Vec<f32>>,
    ) -> Result<Option<usize>> {
        if samples.len() < 12000 {
            return Ok(None);
        }
        let mel = features::speaker(samples);
        let out = self.voice.run(ort::inputs! {
            "input_features"=>Tensor::from_array(([1,mel.len()/80,80],mel))?
        })?;
        let (_, values) = out[0].try_extract_tensor::<f32>()?;
        ensure!(values.len() == 256, "unexpected speaker output");
        let mut vector = values.to_vec();
        unit(&mut vector)?;
        let mut best = (-2., 0);
        for (i, c) in centers.iter().enumerate() {
            let score = c.iter().zip(&vector).map(|(a, b)| a * b).sum::<f32>();
            if score > best.0 {
                best = (score, i);
            }
        }
        if best.0 < 0.38 && centers.len() < 32 {
            centers.push(vector);
            Ok(Some(centers.len()))
        } else {
            let c = &mut centers[best.1];
            for (u, v) in c.iter_mut().zip(vector) {
                *u = 0.8 * *u + 0.2 * v;
            }
            unit(c)?;
            Ok(Some(best.1 + 1))
        }
    }
}

fn intervals(probs: &[f32], len: usize) -> Vec<Range<usize>> {
    const PAD: usize = 6400; // 400 ms
    let mut speech = None;
    let mut quiet = None;
    let mut regions = vec![];
    for (i, &p) in probs.iter().enumerate() {
        let t = 512 * i;
        if p >= 0.5 {
            speech.get_or_insert(t);
            quiet = None;
        } else if p < 0.35
            && let Some(begin) = speech
        {
            let end = *quiet.get_or_insert(t);
            if t - end >= 32000 {
                regions.push(begin.saturating_sub(PAD)..(end + PAD).min(len));
                quiet = None;
                speech = None;
            }
        }
    }
    if let Some(begin) = speech
        && begin < len
    {
        regions.push(begin.saturating_sub(PAD)..len);
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silence_padding() {
        let mut p = vec![0.; 200];
        p[12] = 0.7;
        p[130] = 0.7;
        assert_eq!(intervals(&p, 200 * 512), [0..13056, 60160..73472]);
        assert!(intervals(&[0.; 95], 95 * 512).is_empty());
    }
}
