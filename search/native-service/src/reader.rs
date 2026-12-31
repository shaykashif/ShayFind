//! Dedicated local search child, including optional model calls.
use crate::{assistant, engine::Search, host::send, media::Media, names, packs, walker};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use shay_store::rusqlite::{Connection, OptionalExtension, params};
use std::{
    io::{self, BufRead},
    path::Path,
    time::Instant,
};

struct Reader<'a> {
    app: &'a Path,
    media: Media<'a>,
    db: Connection,
    engine: Search,
    assistant: Option<std::path::PathBuf>,
    photos: bool,
}

fn previews(db: &Connection, results: &mut [Value]) -> Result<()> {
    for row in results {
        if matches!(row["kind"].as_str(), Some("image" | "video")) {
            let thumbnail: Option<Vec<u8>> = db
                .prepare_cached(
                    "SELECT jpeg FROM parts p JOIN previews t ON p.id=t.part
                 WHERE p.file=? ORDER BY abs(coalesce(p.start,0)-?) LIMIT 1",
                )?
                .query_row(
                    params![
                        row["file"].as_i64(),
                        row["start"].as_f64().unwrap_or_default()
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(bytes) = thumbnail {
                row["thumbnail"] = json!(STANDARD.encode(bytes));
            }
        }
    }
    Ok(())
}

fn filename(text: &str, suffix: &str) -> String {
    let suffix = if suffix.len() <= 16
        && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
        && !suffix.is_empty()
    {
        format!(".{suffix}")
    } else {
        String::new()
    };
    let short = text.chars().take(500).collect::<String>();
    let candidate = names::words(&short)
        .take(7)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(72)
        .collect::<String>();
    let stem = if candidate.trim().is_empty() {
        "Untitled"
    } else {
        candidate.trim()
    };
    let upper = stem.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "NUL" | "AUX")
        || matches!(
            upper
                .strip_prefix("COM")
                .or_else(|| upper.strip_prefix("LPT")),
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        );
    format!("{}{stem}{suffix}", if reserved { "File " } else { "" })
}

impl Reader<'_> {
    fn request(&mut self, req: &Value) -> Result<Value> {
        let start = Instant::now();
        let q = req["query"].as_str().unwrap_or_default();
        let fid = || req["file"].as_i64().context("missing file");
        let mut suggestion = None;
        let mut fallback = false;
        let mut rows = match req["op"].as_str() {
            Some("search") => self.engine.search(&self.db, q, false)?,
            Some("answer") => self.engine.search(&self.db, q, true)?,
            Some("quote") => {
                let sources = self.engine.search(&self.db, q, true)?;
                let result = if let Some(model) = &self.assistant {
                    assistant::choose(self.app, model, q, &sources)
                } else {
                    sources.clone()
                };
                fallback = !result.is_empty() && result == sources;
                result
            }
            Some("related") => {
                let (results, name) = self.engine.related(&self.db, fid()?)?;
                suggestion = Some(name);
                results
            }
            Some("suggest") => {
                let (path, body): (String, Option<String>) = self.db.query_row(
                    "SELECT f.path,p.body FROM files f LEFT JOIN parts p ON p.file=f.id
                     AND p.body<>'' WHERE f.id=? ORDER BY p.id LIMIT 1",
                    [fid()?],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let path = Path::new(&path);
                let text = body.as_deref().unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                });
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                let suggested = self
                    .assistant
                    .as_ref()
                    .and_then(|model| assistant::title(self.app, model, text));
                suggestion = Some(filename(suggested.as_deref().unwrap_or(text), ext));
                vec![]
            }
            Some("example") => {
                ensure!(self.photos, "missing Photos");
                let p = Path::new(req["path"].as_str().context("missing path")?);
                let path = walker::safe_file(p).context("unavailable photo")?;
                ensure!(
                    matches!(names::kind(&path), "image" | "video"),
                    "unsupported image"
                );
                let vec = self.media.example(&path)?;
                self.engine.example(&self.db, &path, &vec)?
            }
            _ => bail!("unknown operation"),
        };
        previews(&self.db, &mut rows)?;
        Ok(
            json!({"id":req["id"],"ok":true,"results":rows,"suggestion":suggestion,"fallback":fallback,
                  "ms":start.elapsed().as_secs_f64()*1000.0}),
        )
    }
}

pub fn serve(app: &Path, home: &Path) -> Result<()> {
    let photo_path = packs::location(home, app, "photos").map(|p| p.join("clip-vit"));
    let db = shay_store::connect(home, false)?;
    let model = crate::index::text_model(&db, home, app)?;
    let mut reader = Reader {
        app,
        media: Media::new(home, app),
        db,
        photos: photo_path.is_some(),
        assistant: packs::location(home, app, "assistant"),
        engine: Search::new(app, model, photo_path),
    };
    for line in io::stdin().lock().lines() {
        let req = serde_json::from_str::<Value>(&line?)?;
        match reader.request(&req) {
            Ok(v) => send(v),
            Err(err) => {
                if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                    eprintln!("{err:#}")
                }
                let msg = if req["op"] == "example" && !reader.photos {
                    "Install Photos from Models first."
                } else if err.to_string() == "Dates use YYYY-MM-DD." {
                    "Dates use YYYY-MM-DD."
                } else {
                    "Could not complete this search. Check your local files and models."
                };
                send(json!({"id":req["id"],"ok":false,"error":msg}))
            }
        }
    }
    Ok(())
}
