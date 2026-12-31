//! Native MiniLM inference using the beta model, tokenizer and ONNX Runtime.
use anyhow::{Result, ensure};
use ort::{environment::Environment, ep, session::Session, value::Tensor};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokenizers::{PaddingParams, Tokenizer, TruncationParams};

pub const WIDTH: usize = 384;
pub const BATCH_SIZE: usize = 12;

// ORT permits one environment per process. MiniLM and CLIP can be loaded
// lazily in either order and use different sessions on the same runtime.
pub fn environment(library: &Path) -> Result<Environment> {
    static RUNTIME: Mutex<Option<(PathBuf, Environment)>> = Mutex::new(None);
    let mut runtime = RUNTIME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((loaded, env)) = runtime.as_ref() {
        ensure!(loaded == library, "cannot switch ONNX Runtime libraries");
        return Ok(env.clone());
    }
    ensure!(
        library.is_absolute() && library.is_file(),
        "expected absolute ORT library path"
    );
    let env = ort::init_from(library)?.with_telemetry(false).build()?;
    *runtime = Some((library.to_owned(), env.clone()));
    Ok(env)
}

pub struct Encoder {
    tokenizer: Tokenizer,
    session: Session,
}

impl Encoder {
    pub fn open(app: &Path) -> Result<Self> {
        Self::new(&mini(app), &runtime(app))
    }
    /// Both paths must refer to trusted, verified assets from the app bundle.
    pub fn new(model_dir: &Path, ort_library: &Path) -> Result<Self> {
        Self::configured(model_dir, ort_library, 5, false)
    }

    /// The index worker exits after a scan, so its scratch buffers can be
    /// reused across files without retaining them in the query service.
    pub fn for_index(model_dir: &Path, ort_library: &Path, threads: usize) -> Result<Self> {
        Self::configured(model_dir, ort_library, threads, true)
    }

    fn configured(model_dir: &Path, ort_library: &Path, threads: usize, indexing: bool) -> Result<Self> {
        let env = environment(ort_library)?;
        let session = Session::builder(&env)?
            .with_execution_providers([ep::CPU::default().with_arena_allocator(indexing).build()])
            .map_err(ort::Error::<()>::from)?
            // Indexing sees many different batch lengths and token counts.
            // Reuse the CPU arena, without caching per-shape allocation plans.
            .with_memory_pattern(!indexing)
            .map_err(ort::Error::<()>::from)?
            .with_inter_threads(1)
            .map_err(ort::Error::<()>::from)?
            .with_intra_threads(threads)
            .map_err(ort::Error::<()>::from)?
            .with_config_entry("session.intra_op.allow_spinning", "0")
            .map_err(ort::Error::<()>::from)?
            .commit_from_file(model_dir.join("model_quantized.onnx"))?;
        tokenizers::utils::parallelism::set_parallelism(false);
        let mut tokenizer = Tokenizer::from_file(model_dir.join("tokenizer.json"))
            .map_err(anyhow::Error::from_boxed)?;
        // The model JSON contains fixed padding/truncation defaults. Override
        // both, matching what semantic.Encoder does before the first call.
        let multilingual = model_dir.file_name().is_some_and(|s| s == "multi");
        tokenizer.with_padding(Some(PaddingParams {
            pad_id: u32::from(multilingual),
            ..Default::default()
        }));
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: 160,
                ..Default::default()
            }))
            .map_err(anyhow::Error::from_boxed)?;
        Ok(Self { tokenizer, session })
    }

    /// Embed one file's passages (or a single query). Quantization depends on
    /// batch composition, so do not combine passages across file boundaries.
    pub fn embed(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut result = Vec::with_capacity(texts.len());
        for inputs in texts.chunks(BATCH_SIZE) {
            let batch = self
                .tokenizer
                .encode_batch(inputs.iter().map(String::as_str).collect(), true)
                .map_err(anyhow::Error::from_boxed)?;
            let len = batch[0].len();
            let shape = [batch.len(), len];
            let tensor = |field: fn(&tokenizers::Encoding) -> &[u32]| {
                let values = batch
                    .iter()
                    .flat_map(field)
                    .map(|n| i64::from(*n))
                    .collect::<Vec<_>>();
                Tensor::from_array((shape, values))
            };
            let output = self.session.run(ort::inputs! {
                "input_ids" => tensor(tokenizers::Encoding::get_ids)?,
                "attention_mask" => tensor(tokenizers::Encoding::get_attention_mask)?,
                "token_type_ids" => tensor(tokenizers::Encoding::get_type_ids)?,
            })?;
            let (dims, values) = output[0].try_extract_tensor::<f32>()?;
            ensure!(
                **dims == [shape[0] as i64, len as i64, WIDTH as i64],
                "unexpected MiniLM output shape"
            );
            for (encoding, row) in batch.iter().zip(values.chunks_exact(len * WIDTH)) {
                let mut pooled = vec![0.0f32; WIDTH];
                let mut tokens = 0;
                for (&present, vec) in encoding
                    .get_attention_mask()
                    .iter()
                    .zip(row.chunks_exact(WIDTH))
                {
                    if present != 0 {
                        tokens += 1;
                        for (sum, &x) in pooled.iter_mut().zip(vec) {
                            *sum += x;
                        }
                    }
                }
                ensure!(tokens > 0, "missing special tokens");
                for x in &mut pooled {
                    *x /= tokens as f32;
                }
                let norm = squared_norm(&pooled).sqrt();
                ensure!(norm.is_finite(), "invalid MiniLM output");
                for x in &mut pooled {
                    *x /= norm.max(1e-10);
                }
                result.push(pooled);
            }
        }
        Ok(result)
    }
}

pub fn mini(app: &Path) -> std::path::PathBuf {
    #[cfg(target_os="macos")]
    if app.ends_with("Contents/MacOS") {
        return app.parent().unwrap().join("Resources/models/search/mini");
    }
    app.join("models/search/mini")
}

pub fn runtime(app: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    let name = "onnxruntime.dll";
    #[cfg(target_os = "macos")]
    let name = "libonnxruntime.dylib";
    #[cfg(target_os = "linux")]
    let name = "libonnxruntime.so";
    app.join(name)
}

/// Text side of the optional CLIP ViT-B/32 model. The vision encoder used
/// during photo ingestion remains in the optional image decoder.
pub struct PhotoEncoder {
    tokenizer: Tokenizer,
    session: Session,
}

impl PhotoEncoder {
    pub fn new(app: &Path, folder: &Path) -> Result<Self> {
        let env = environment(&runtime(app))?;
        let session = Session::builder(&env)?
            .with_intra_threads(3)
            .map_err(ort::Error::<()>::from)?
            .with_config_entry("session.intra_op.allow_spinning", "0")
            .map_err(ort::Error::<()>::from)?
            .commit_from_file(folder.join("text_model_quantized.onnx"))?;
        let mut tokenizer = Tokenizer::from_file(folder.join("tokenizer.json"))
            .map_err(anyhow::Error::from_boxed)?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: 77,
                ..Default::default()
            }))
            .map_err(anyhow::Error::from_boxed)?;
        Ok(Self { tokenizer, session })
    }
    pub fn query(&mut self, q: &str) -> Result<Vec<f32>> {
        let encoding = self
            .tokenizer
            .encode(q, true)
            .map_err(anyhow::Error::from_boxed)?;
        let tokens = encoding
            .get_ids()
            .iter()
            .map(|&id| i64::from(id))
            .collect::<Vec<_>>();
        let ids = Tensor::from_array(([1, tokens.len()], tokens))?;
        let output = self.session.run(ort::inputs! {"input_ids"=>ids})?;
        let (shape, values) = output["text_embeds"].try_extract_tensor::<f32>()?;
        ensure!(**shape == [1, 512], "invalid CLIP shape");
        let norm = values.iter().map(|x| x * x).sum::<f32>().sqrt();
        ensure!(norm > 0.0 && norm.is_finite(), "invalid CLIP embedding");
        Ok(values.iter().map(|x| x / norm).collect())
    }
}

/// Vision side of the optional CLIP model, shared by photo, video and example search.
pub struct Vision(Session);
impl Vision {
    pub fn open(app: &Path, folder: &Path) -> Result<Self> {
        let env = environment(&runtime(app))?;
        Ok(Self(
            Session::builder(&env)?
                .with_intra_threads(3)
                .map_err(ort::Error::<()>::from)?
                .with_config_entry("session.intra_op.allow_spinning", "0")
                .map_err(ort::Error::<()>::from)?
                .commit_from_file(folder.join("vision_model_quantized.onnx"))?,
        ))
    }
    pub fn embed(&mut self, rgb: &[u8]) -> Result<Vec<f32>> {
        const PLANE: usize = 224 * 224;
        ensure!(rgb.len() == PLANE * 3, "invalid image dimensions");
        let mut normalized = vec![0f32; PLANE * 3];
        for (i, pixel) in rgb.chunks_exact(3).enumerate() {
            for c in 0..3 {
                let v = (f64::from(f32::from(pixel[c]) / 255.0)
                    - [0.48145466, 0.4578275, 0.40821073][c]) as f32;
                normalized[c * PLANE + i] =
                    (f64::from(v) / [0.26862954, 0.26130258, 0.27577711][c]) as f32;
            }
        }
        let pixels = Tensor::from_array(([1, 3, 224, 224], normalized))?;
        let outputs = self.0.run(ort::inputs! {"pixel_values"=>pixels})?;
        let (shape, data) = outputs["image_embeds"].try_extract_tensor::<f32>()?;
        ensure!(**shape == [1, 512], "invalid vision embedding");
        unit(data)
    }
}

pub fn unit(v: &[f32]) -> Result<Vec<f32>> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    ensure!(
        norm.is_finite() && norm > 0.,
        "zero or non-finite embedding"
    );
    Ok(v.iter().map(|x| x / norm).collect())
}

// For the contiguous 384-element float32 axis, the beta's NumPy path sums
// four groups of 96, each in eight lanes. Preserve the addition order so a
// normalized index remains byte-identical across the two implementations.
fn squared_norm(v: &[f32]) -> f32 {
    let mut sums = [0.0; 4];
    for (sum, block) in sums.iter_mut().zip(v.chunks_exact(96)) {
        let mut lanes = [0.0f32; 8];
        for values in block.chunks_exact(8) {
            for (a, &x) in lanes.iter_mut().zip(values) {
                *a += x * x;
            }
        }
        let [a, b, c, d, e, f, g, h] = lanes;
        *sum = ((a + b) + (c + d)) + ((e + f) + (g + h));
    }
    (sums[0] + sums[1]) + (sums[2] + sums[3])
}
