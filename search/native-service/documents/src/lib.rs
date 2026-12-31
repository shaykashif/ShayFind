//! Local Office, OpenDocument, PDF and OCR readers.
use anyhow::Result;
use std::path::Path;
mod ocr;
mod office;
mod pdf;
pub use ocr::ocr;

pub type Passage = (String, Option<i64>);

/// Caller checks that `path` points to an allowed local file. `app` must be
/// the absolute trusted application folder containing the verified PDFium library.
pub fn extract(path: &Path, app: &Path) -> Result<Vec<Passage>> {
    let extension = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "pdf" {
        return pdf::extract(path, app);
    }
    office::extract(path, &extension)
}

pub fn passages(text: &str, page: Option<i64>) -> Vec<Passage> {
    // Follow str.isspace() and slice by Unicode scalar count. The split
    // prefers a line break in [480, 1200), then a space, then a hard cut.
    let whitespace = |c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c);
    let mut rest = text.trim_matches(whitespace);
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let mut indexes = rest.char_indices();
        let lo = indexes.nth(480);
        let end = match (lo, indexes.nth(1200 - 480 - 1)) {
            (Some((start, _)), Some((end, _))) => {
                let window = &rest[start..end];
                window
                    .rfind('\n')
                    .or_else(|| window.rfind(' '))
                    .map_or(end, |position| start + position)
            }
            _ => rest.len(),
        };
        parts.push((rest[..end].into(), page));
        rest = rest[end..].trim_start_matches(whitespace);
    }
    parts
}
