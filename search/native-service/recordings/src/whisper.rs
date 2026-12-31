//! CTranslate2 CPU Whisper generation, multilingual token decoding and
//! cross-attention word alignment. All model access stays local.
use crate::features;
use anyhow::{Context, Result, ensure};
#[cfg(unix)]
use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_LOCAL, RTLD_NOW};
#[cfg(windows)]
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::{
    ffi::{CString, c_char, c_void},
    path::Path,
    ptr::NonNull,
};
use tokenizers::Tokenizer;

type Create = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Generate =
    unsafe extern "C" fn(*mut c_void, *mut f32, usize, *mut u32, *mut u32, *mut u32) -> i32;

pub struct Whisper {
    model: NonNull<c_void>,
    run: Generate,
    destroy: Destroy,
    tokenizer: Tokenizer,
    _adapter: Library,
    _runtime: Library,
}

impl Drop for Whisper {
    fn drop(&mut self) {
        // SAFETY: Created by sf_create and destroyed before unloading the libraries.
        unsafe { (self.destroy)(self.model.as_ptr()) };
    }
}

pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

const EOT: u32 = 50257;
const TS: u32 = 50364;

#[cfg(windows)]
fn libraries(app: &Path, pack: &Path) -> Result<(Library, Library)> {
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR
        | LOAD_LIBRARY_SEARCH_SYSTEM32
        | LOAD_LIBRARY_SEARCH_APPLICATION_DIR;
    unsafe {
        let runtime = Library::load_with_flags(pack.join("ctranslate2/ctranslate2.dll"), flags)
            .context("loading CTranslate2")?;
        let adapter = Library::load_with_flags(app.join("ShayFindWhisper.dll"), flags)
            .context("loading local alignment adapter")?;
        Ok((adapter, runtime))
    }
}

#[cfg(unix)]
fn libraries(app: &Path, pack: &Path) -> Result<(Library, Library)> {
    #[cfg(target_os = "macos")]
    let runtime = pack.join("ctranslate2/libctranslate2.4.9.5.dylib");
    #[cfg(target_os = "linux")]
    let runtime = pack.join("ctranslate2/libctranslate2-8e20a9c9.so.4.9.5");
    let adapter = app.join(format!(
        "libShayFindWhisper{}",
        std::env::consts::DLL_SUFFIX
    ));
    ensure!(
        runtime.symlink_metadata()?.is_file() && adapter.symlink_metadata()?.is_file(),
        "expected local recording libraries"
    );
    // Only the pinned CTranslate2 library provides the adapter's C++ symbols.
    // Resolve everything immediately, failing cleanly on an incompatible pack.
    unsafe {
        let runtime =
            Library::open(Some(runtime), RTLD_NOW | RTLD_GLOBAL).context("loading CTranslate2")?;
        let adapter = Library::open(Some(adapter), RTLD_NOW | RTLD_LOCAL)
            .context("loading local alignment adapter")?;
        Ok((adapter, runtime))
    }
}

impl Whisper {
    pub fn open(app: &Path, pack: &Path) -> Result<Self> {
        ensure!(
            app.is_absolute() && pack.is_absolute(),
            "expected full model paths"
        );
        let folder = pack.join("whisper-base");
        let tokenizer = Tokenizer::from_file(folder.join("tokenizer.json"))
            .map_err(anyhow::Error::from_boxed)?;
        ensure!(
            tokenizer.token_to_id("<|endoftext|>") == Some(EOT),
            "unexpected tokenizer"
        );
        let dir = CString::new(folder.to_str().context("invalid local model path")?)?;
        // SAFETY: the installed, hash-verified native libraries use the C ABI
        // declared in adapter.cpp. Do not load dependencies from PATH or cwd.
        unsafe {
            let (adapter, runtime) = libraries(app, pack)?;
            let create = *adapter.get::<Create>(b"sf_create")?;
            let run = *adapter.get::<Generate>(b"sf_run")?;
            let destroy = *adapter.get::<Destroy>(b"sf_destroy")?;
            let model =
                NonNull::new(create(dir.as_ptr())).context("could not load Whisper base")?;
            Ok(Self {
                model,
                run,
                destroy,
                tokenizer,
                _adapter: adapter,
                _runtime: runtime,
            })
        }
    }

    pub fn transcribe(&mut self, audio: &[f32]) -> Result<Vec<Vec<Word>>> {
        let spec = features::whisper(audio);
        let size = spec.len() / 80;
        let mut start = 0;
        let mut result = Vec::new();
        let mut language = 0u32;
        let mut mel = vec![0.; 80 * 3000];
        let mut prev_end = 0.;
        while start + 1 < size {
            let len = (size - start - 1).min(3000);
            if len < 8 {
                break;
            }
            mel.fill(0.);
            for (src, dst) in spec.chunks_exact(size).zip(mel.as_chunks_mut::<3000>().0) {
                dst[..len].copy_from_slice(&src[start..start + len]);
            }
            let mut ids = [0u32; 448];
            let mut ticks = [0u32; 449];
            // SAFETY: 80x3000 floats, 448 token slots, 449 time boundaries and
            // one language slot are valid throughout this synchronous call.
            let n = unsafe {
                (self.run)(
                    self.model.as_ptr(),
                    mel.as_mut_ptr(),
                    len,
                    ids.as_mut_ptr(),
                    ticks.as_mut_ptr(),
                    &mut language,
                )
            };
            ensure!((0..=448).contains(&n), "Whisper inference failed ({n})");
            let ids = &ids[..n as usize];
            let offset = start as f64 / 100.;
            let lang = self.tokenizer.id_to_token(language).unwrap_or_default();
            let no_spaces = matches!(
                lang.as_str(),
                "<|zh|>" | "<|ja|>" | "<|th|>" | "<|lo|>" | "<|my|>" | "<|yue|>"
            );
            let single_end = matches!(ids,[..,a,b] if *a<TS && *b>=TS);
            let mut cut = Vec::new();
            for (i, pair) in ids.windows(2).enumerate() {
                if pair[0] >= TS && pair[1] >= TS {
                    cut.push(i + 1);
                }
            }
            if single_end || cut.is_empty() {
                cut.push(ids.len());
            }
            let mut a = 0;
            let mut token_pos = 0;
            let mut next = start + len;
            for &b in &cut {
                let segment = &ids[a..b];
                let text: Vec<_> = segment.iter().copied().filter(|&v| v < EOT).collect();
                let mut words = self.words(&text, &ticks[token_pos..], offset, no_spaces)?;
                token_pos += text.len();
                if !words.is_empty() {
                    let seconds = |id: u32| offset + f64::from(id.saturating_sub(TS)) / 50.;
                    let segment_start = seconds(segment[0]);
                    let segment_end = segment
                        .last()
                        .copied()
                        .filter(|&t| t > TS)
                        .map(seconds)
                        .unwrap_or(offset + len as f64 / 100.);
                    adjust(&mut words, segment_start, segment_end, prev_end);
                    prev_end = words.last().unwrap().end;
                    result.push(words);
                }
                a = b;
            }
            if !single_end && prev_end > offset {
                let boundary = (prev_end * 100.).round() as usize;
                if boundary >= start + 10 && boundary < next {
                    next = boundary;
                }
            }
            start = next;
        }
        Ok(result)
    }

    fn words(&self, ids: &[u32], ticks: &[u32], offset: f64, no_spaces: bool) -> Result<Vec<Word>> {
        let seconds = |i: usize| offset + f64::from(ticks[i]) / 50.;
        let mut first = 0;
        let mut words: Vec<Word> = vec![];
        for end in 1..=ids.len() {
            let text = self
                .tokenizer
                .decode(&ids[first..end], false)
                .map_err(anyhow::Error::from_boxed)?;
            if text.contains('\u{fffd}') && end < ids.len() {
                continue;
            }
            let punctuation =
                text.trim().len() == 1 && text.trim().as_bytes()[0].is_ascii_punctuation();
            if !no_spaces
                && !text.starts_with(' ')
                && !punctuation
                && let Some(w) = words.last_mut()
            {
                w.text.push_str(&text);
                w.end = seconds(end);
            } else {
                words.push(Word {
                    text,
                    start: seconds(first),
                    end: seconds(end),
                });
            }
            first = end;
        }
        Ok(words)
    }
}

fn adjust(words: &mut Vec<Word>, start: f64, end: f64, last: f64) {
    let mut times: Vec<f64> = words
        .iter()
        .map(|w| w.end - w.start)
        .filter(|d| *d > 0.)
        .collect();
    times.sort_unstable_by(f64::total_cmp);
    let mid = times.len() / 2;
    let median = if times.is_empty() {
        0.
    } else {
        ((times[mid] + times[(times.len() - 1) / 2]) / 2.).min(0.7)
    };
    let max = 2. * median;
    for i in 1..words.len() {
        if words[i].end - words[i].start > max {
            if ".。!！?？".contains(&words[i].text) {
                words[i].end = words[i].start + max;
            } else if ".。!！?？".contains(&words[i - 1].text) {
                words[i].start = words[i].end - max;
            }
        }
    }
    // Adjacent punctuation is part of a word's spelling, not extra speech.
    for i in (0..words.len().saturating_sub(1)).rev() {
        if words[i].text.starts_with(' ') && "\"'“¿([{-".contains(words[i].text.trim()) {
            let p = words.remove(i);
            words[i].text.insert_str(0, &p.text);
        }
    }
    let mut i = 1;
    while i < words.len() {
        if "\"'.。,，!！?？:：”)]}、".contains(&words[i].text) && !words[i - 1].text.ends_with(' ')
        {
            let p = words.remove(i);
            words[i - 1].text.push_str(&p.text);
        } else {
            i += 1;
        }
    }
    if words[0].end - last > median * 4.
        && (words[0].end - words[0].start > max
            || (words.len() > 1 && words[1].end - words[0].start > 2. * max))
    {
        if words.len() > 1 && words[1].end - words[1].start > max {
            words[1].start = (words[1].end / 2.).max(words[1].end - max);
            words[0].end = words[1].start;
        }
        words[0].start = (words[0].end - max).max(0.);
    }
    if start < words[0].end && start - 0.5 > words[0].start {
        words[0].start = start.min(words[0].end - median).max(0.);
    }
    let last = words.last_mut().unwrap();
    if end > last.start && end + 0.5 < last.end {
        last.end = end.max(last.start + median);
    }
}
