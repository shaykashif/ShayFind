//! Filename lane and indexing metadata. Keep in sync with engine.py and ingest.py.
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Result, anyhow};
use chrono::{Datelike, Days, Local, NaiveDate, TimeZone};
use regex::Regex;
use serde_json::{Value, json};
use shay_store::rusqlite::{Connection, params_from_iter, types::Value as Sql};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

const CODE: &str = "rs py pyw pyi cpp cc h hpp c cxx cs csproj js jsx ts tsx java kt swift \
    go php rb lua scala json jsonl xml toml ini cfg conf yml yaml bat ps1 sh sql htm \
    html css scss svg r mjs vue dart pl vb cjs ipynb fs gradle svelte xaml axaml razor \
    cshtml sln fsproj vbproj vcxproj props targets";
const TEXT: &str = "md markdown txt rst org tex log csv tsv srt vtt ass";
const IMAGES: &str = "arw cr2 cr3 dng nef nrw orf pef raf raw rw2 srw 3fr rwl sr2 png jpg jpe jpeg jfif gif bmp tiff tif webp heic heif avif";
const VIDEOS: &str = "mp4 mov mkv avi webm m4v mts m2ts mpg mpeg wmv ts flv 3gp";
const AUDIO: &str = "wav flac mp3 m4a aac opus ogg oga aif aiff wma m4b";
const STOP: &str = "the a an and or of to for is did does do which were was has had have we are us me my \
    our you i this it that in at into by on from where how when why what who find show get about \
    file files please looking with like can could would as if there those some";

fn contains(set: &str, item: &str) -> bool {
    set.split_ascii_whitespace().any(|s| s == item)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn no_extension_text(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
        ["readme", "makefile", "license", "dockerfile"]
            .iter()
            .any(|special| s.eq_ignore_ascii_case(special))
    })
}

pub fn plain(path: &Path) -> bool {
    let ext = extension(path);
    contains(CODE, &ext) || contains(TEXT, &ext) || no_extension_text(path)
}

pub fn kind(path: &Path) -> &'static str {
    let ext = extension(path);
    if contains(CODE, &ext) {
        "code"
    } else if contains(IMAGES, &ext) {
        "image"
    } else if contains(VIDEOS, &ext) {
        "video"
    } else if contains(AUDIO, &ext) {
        "audio"
    } else if contains("pptx ppt odp keynote", &ext) {
        "presentation"
    } else if contains("xlsx xls ods csv tsv", &ext) {
        "spreadsheet"
    } else if contains(TEXT, &ext)
        || contains("pdf doc docx odt rtf", &ext)
        || no_extension_text(path)
    {
        "document"
    } else {
        "other"
    }
}

pub fn fold(value: &str) -> String {
    if value.is_ascii() {
        value.to_ascii_lowercase()
    } else {
        // unicode-casefold 0.2 uses Unicode 9. CPython 3.12 uses Unicode 15.
        // The intervening 129 new mappings are all single lowercase letters.
        // Restrict to those additions so newer Rust toolchains don't change
        // the spelling of keys stored by the beta.
        value
            .case_fold()
            .map(|c| match c as u32 {
                0x1c90..=0x1cba
                | 0x1cbd..=0x1cbf
                | 0x2c2f
                | 0xa7b8
                | 0xa7ba
                | 0xa7bc
                | 0xa7be
                | 0xa7c0
                | 0xa7c2
                | 0xa7c4..=0xa7c7
                | 0xa7c9
                | 0xa7d0
                | 0xa7d6
                | 0xa7d8
                | 0xa7f5
                | 0x10570..=0x1057a
                | 0x1057c..=0x1058a
                | 0x1058c..=0x10592
                | 0x10594..=0x10595
                | 0x16e40..=0x16e5f => c.to_lowercase().next().unwrap(),
                _ => c,
            })
            .collect()
    }
}

// Split camelCase and acronym runs at ASCII transitions only.
pub fn expand(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    for (i, ch) in text.char_indices() {
        if i > 0 && ch.is_ascii_uppercase() {
            let prev = bytes[i - 1];
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase()
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase))
            {
                out.push(' ');
            }
        }
        out.push(if ch == '_' { ' ' } else { ch });
    }
    out
}

pub(crate) fn words(value: &str) -> impl Iterator<Item = &str> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
    WORD.find_iter(value).map(|m| m.as_str())
}

pub fn family(name: &str) -> String {
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:[\s_.-]+(?:copy|final|draft|edited|export|v(?:ersion)?\s*\d+)|\s*\(\d+\))+$",
        )
        .unwrap()
    });
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    words(&SUFFIX.replace(&fold(stem), ""))
        .collect::<Vec<_>>()
        .join(" ")
}

fn type_name(value: &str) -> Option<&'static str> {
    Some(match value {
        "image" | "photo" | "picture" | "photos" | "pictures" | "images" | "screenshot"
        | "screenshots" => "image",
        "video" | "videos" | "clip" | "movie" | "movies" => "video",
        "presentation" | "presentations" | "slides" | "deck" => "presentation",
        "document" | "documents" | "docs" => "document",
        "audio" | "music" | "recording" => "audio",
        "spreadsheet" | "spreadsheets" => "spreadsheet",
        "code" => "code",
        "other" => "other",
        _ => return None,
    })
}

#[derive(Debug, Default)]
pub struct Query {
    pub text: String,
    pub terms: Vec<String>,
    pub kind: Option<String>,
    pub ext: Option<String>,
    pub after: Option<i64>,
    pub before: Option<i64>,
}

fn date_error() -> anyhow::Error {
    anyhow!("Dates use YYYY-MM-DD.")
}

fn epoch(day: NaiveDate) -> Result<i64> {
    Local
        .from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap())
        .earliest()
        .and_then(|t| t.timestamp_nanos_opt())
        .ok_or_else(date_error)
}

fn iso(value: &str) -> Result<i64> {
    // Python date.fromisoformat accepts both extended and basic ISO dates.
    let fmt = match value.len() {
        8 => "%Y%m%d",
        10 => "%Y-%m-%d",
        _ => return Err(date_error()),
    };
    epoch(NaiveDate::parse_from_str(value, fmt).map_err(|_| date_error())?)
}

pub fn parse(raw: &str) -> Result<Query> {
    parse_on(raw, Local::now().date_naive())
}

fn parse_on(raw: &str, today: NaiveDate) -> Result<Query> {
    static EXPLICIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(type|after|before):(\S+)").unwrap());
    static MONTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b(?:(?:from|in|during)\s+)?(?:(last|this)\s+)?(",
            "january|february|march|april|may|june|july|august|september|october|november|december",
            r")\b(?:\s+(19\d\d|20\d\d))?"
        ))
        .unwrap()
    });
    static PERIOD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(yesterday|today|last week|last month)\b").unwrap());
    static CATEGORY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:find|show)\s+)?(?:me\s+)?(?:(?:a|the|my)\s+)?(?:pitch\s+)?([a-z]+)\b")
            .unwrap()
    });
    let mut query = Query::default();
    let normalized = raw.chars().take(500).nfkc().collect::<String>();
    let folded = fold(normalized.trim());

    for m in EXPLICIT.captures_iter(&folded) {
        let value = &m[2];
        match &m[1] {
            "type" => match type_name(value) {
                Some(s) => query.kind = Some(s.into()),
                None => query.ext = Some(value.trim_start_matches('.').into()),
            },
            "before" => query.before = Some(iso(value)?),
            _ => query.after = Some(iso(value)?),
        }
    }
    let explicit = EXPLICIT.replace_all(&folded, " ");
    let mut text = String::new();
    let mut pos = 0;
    for m in MONTH.captures_iter(&explicit) {
        if m[0] == m[2] {
            continue;
        }
        let number = NaiveDate::parse_from_str(&format!("{} 1 2000", &m[2]), "%B %e %Y")
            .map_err(|_| date_error())?
            .month();
        let relative = m.get(1).map(|x| x.as_str());
        let earlier = relative != Some("this")
            && (number > today.month() || (relative == Some("last") && number == today.month()));
        let year = if let Some(s) = m.get(3) {
            s.as_str().parse::<i32>().map_err(|_| date_error())?
        } else {
            today.year() - i32::from(earlier)
        };
        let start = NaiveDate::from_ymd_opt(year, number, 1).ok_or_else(date_error)?;
        query.after = Some(epoch(start)?);
        query.before = Some(epoch(
            start
                .checked_add_months(chrono::Months::new(1))
                .ok_or_else(date_error)?,
        )?);
        text.push_str(&explicit[pos..m.get(0).unwrap().start()]);
        text.push(' ');
        pos = m.get(0).unwrap().end();
    }
    text.push_str(&explicit[pos..]);
    if let Some(period) = PERIOD.find_iter(&text).last() {
        let days = match period.as_str() {
            "today" => 0,
            "yesterday" => 1,
            "last week" => 7,
            _ => 30,
        };
        query.after = Some(epoch(today - Days::new(days))?);
        query.before = Some(epoch(today + Days::new(u64::from(days == 0)))?);
    }
    let mut text = PERIOD.replace_all(&text, " ");
    if query.kind.is_none()
        && query.ext.is_none()
        && let Some(m) = CATEGORY.captures(&text)
        && let Some(group) = m.get(1)
        && !text[group.end()..].starts_with('.')
        && let Some(category) = type_name(group.as_str())
        && !matches!(category, "code" | "other")
    {
        query.kind = Some(category.into());
        let range = group.range();
        text.to_mut().replace_range(range, "");
    }
    query.text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for term in words(&query.text) {
        if !contains(STOP, term) && !query.terms.iter().any(|s| s == term) {
            query.terms.push(term.to_owned());
            if query.terms.len() == 18 {
                break;
            }
        }
    }
    if query.terms.is_empty() && !query.filtered() {
        query.terms = words(&query.text).take(8).map(str::to_owned).collect();
    }
    Ok(query)
}

impl Query {
    pub fn filtered(&self) -> bool {
        self.kind.is_some() || self.ext.is_some() || self.before.is_some() || self.after.is_some()
    }

    pub fn conditions(&self) -> (String, Vec<Sql>) {
        let mut cond = String::new();
        let mut params = Vec::new();
        for (field, value) in [
            ("kind=?", self.kind.clone().map(Sql::Text)),
            ("ext=?", self.ext.clone().map(Sql::Text)),
            ("modified>=?", self.after.map(Sql::Integer)),
            ("modified<?", self.before.map(Sql::Integer)),
        ] {
            if let Some(v) = value {
                cond.push_str(" AND f.");
                cond.push_str(field);
                params.push(v);
            }
        }
        (cond, params)
    }
}

/// The beta prioritizes folded prefixes, then trigram substrings, then FTS
/// prefixes. Large indexes use token lookups before considering trigrams.
pub fn search(conn: &Connection, query: &str, limit: usize) -> Result<Vec<Value>> {
    if query.trim().is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    matches(conn, &parse(query)?, limit, |r| {
        Ok(
            json!({"file":r.get::<_,i64>("id")?,"path":r.get::<_,String>("path")?,
            "snippet":"","kind":r.get::<_,String>("kind")?,"start":null,"page":null}),
        )
    })
}

pub fn matches<T>(
    conn: &Connection,
    parsed: &Query,
    limit: usize,
    map: impl Fn(&shay_store::rusqlite::Row<'_>) -> shay_store::rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let tx = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let large = conn.query_row(
        "SELECT passages>=65536 OR files>=65536 FROM state",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let (cond, args) = parsed.conditions();
    let mut results = Vec::new();
    if large && parsed.filtered() {
        let sql = format!("SELECT EXISTS(SELECT 1 FROM files f WHERE 1 {cond})");
        if !conn.query_row(&sql, params_from_iter(args.iter()), |row| {
            row.get::<_, bool>(0)
        })? {
            return Ok(results);
        }
    }
    let mut seen = Vec::new();
    let mut push =
        |results: &mut Vec<T>, from: &str, suffix: &str, mut params: Vec<Sql>| -> Result<()> {
            let sql = format!("SELECT f.* FROM {from} {cond} {suffix} LIMIT ?");
            params.extend_from_slice(&args);
            params.push(Sql::Integer(i64::try_from(limit)?));
            let mut stmt = conn.prepare_cached(&sql)?;
            let mut rows = stmt.query(params_from_iter(params))?;
            while results.len() < limit {
                let Some(r) = rows.next()? else { break };
                let id = r.get::<_, i64>("id")?;
                if !seen.contains(&id) {
                    seen.push(id);
                    results.push(map(r)?);
                }
            }
            Ok(())
        };
    let q = &parsed.text;
    let terms = &parsed.terms;
    if terms.is_empty() {
        push(
            &mut results,
            "files f WHERE 1",
            "ORDER BY f.modified DESC",
            vec![],
        )?;
    } else {
        push(
            &mut results,
            "files f WHERE folded>=? AND folded<?",
            "ORDER BY folded",
            vec![q.clone().into(), format!("{q}\u{10ffff}").into()],
        )?;
        if large && results.len() < limit {
            const TOKEN: &str = "names CROSS JOIN files f ON f.id=names.rowid WHERE names MATCH ?";
            let tokens = terms
                .iter()
                .map(|w| format!("\"{w}\""))
                .collect::<Vec<_>>()
                .join(" AND ");
            push(&mut results, TOKEN, "", vec![tokens.clone().into()])?;
            if results.is_empty() {
                push(&mut results, TOKEN, "", vec![format!("{tokens}*").into()])?;
            }
        }
        if results.len() < limit
            && q.chars().count() >= 3
            && (!large || terms.len() == 1 && results.is_empty())
        {
            let literal = format!("\"{}\"", q.replace('"', "\"\""));
            push(
                &mut results,
                "substrings JOIN files f ON f.id=substrings.rowid WHERE substrings MATCH ?",
                "",
                vec![literal.into()],
            )?;
        }
        if !large && results.len() < limit {
            let prefixes = terms
                .iter()
                .map(|w| format!("\"{w}\"*"))
                .collect::<Vec<_>>()
                .join(" AND ");
            push(
                &mut results,
                "names JOIN files f ON f.id=names.rowid WHERE names MATCH ?",
                "",
                vec![prefixes.into()],
            )?;
        }
    }
    if let Some(tx) = tx {
        tx.commit()?
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_and_terms() {
        for (file, expected, readable) in [
            ("Panel.XAML", "code", true),
            ("main.ts", "code", true),
            ("LICENSE", "document", true),
            ("chart.csv", "spreadsheet", true),
            ("chart.xlsx", "spreadsheet", false),
            ("photo.heic", "image", false),
            ("slides.ppt", "presentation", false),
            ("notes.unknown", "other", false),
        ] {
            assert_eq!(kind(Path::new(file)), expected);
            assert_eq!(plain(Path::new(file)), readable);
        }
        assert_eq!(fold("Straße École Ჯ"), "strasse école ჯ");
        assert_eq!(family("QUARTZ-File_final-v12 (1).txt"), "quartz file");
        assert_eq!(expand("HTTPServer_name3Case"), "HTTP Server name3 Case");
        assert_eq!(expand("東京のUTF8Reader"), "東京のUTF8 Reader");
    }

    #[test]
    fn dates_and_filters() -> Result<()> {
        let today = NaiveDate::from_ymd_opt(2026, 1, 12).unwrap();
        let q = parse_on("the pitch deck from last March", today)?;
        assert_eq!(q.kind.as_deref(), Some("presentation"));
        assert_eq!(q.after, Some(iso("2025-03-01")?));
        assert_eq!(q.before, Some(iso("2025-04-01")?));
        assert_eq!(parse_on("march", today)?.text, "march");
        assert_eq!(
            parse_on("last month", today)?.after,
            Some(iso("2025-12-13")?)
        );
        assert_eq!(parse("photo.png")?.kind, None);
        assert_eq!(
            parse("type:.MD type:code Projects")?.ext.as_deref(),
            Some("md")
        );
        assert_eq!(
            parse("ＦＩＬＥＳ project Notes project")?.terms,
            ["project", "notes"]
        );
        assert!(parse("before:yesterday").is_err());
        Ok(())
    }

    #[test]
    fn ordered_fts_and_substrings() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "
          CREATE TABLE state(files,passages);
          INSERT INTO state VALUES(3,3);
          CREATE TABLE files(id INTEGER PRIMARY KEY, path, folded, kind, ext, modified);
          INSERT INTO files VALUES (1,'Roadmap.md','roadmap.md','document','md',3),
                                   (2,'Map.csv','map.csv','spreadsheet','csv',1),
                                   (3,'Désign.md','désign.md','document','md',2);
          CREATE VIRTUAL TABLE names USING fts5(name,path);
          INSERT INTO names(rowid,name,path) SELECT id,folded,path FROM files;
          CREATE VIRTUAL TABLE substrings USING fts5(name,tokenize='trigram');
          INSERT INTO substrings(rowid,name) SELECT id,folded FROM files;
        ",
        )?;
        for size in [3, 65536] {
            db.execute("UPDATE state SET files=?", [size])?;
            let ids = |input: &str| -> Result<Vec<i64>> {
                Ok(search(&db, input, 5)?
                    .iter()
                    .map(|r| r["file"].as_i64().unwrap())
                    .collect())
            };
            assert_eq!(ids("type:md")?, [1, 3]);
            assert_eq!(ids("design")?, [3]);
            assert_eq!(ids("type:md oad")?, [1]);
            assert_eq!(ids("map")?, if size == 3 { vec![2, 1] } else { vec![2] });
            assert!(ids("type:video")?.is_empty());
            assert!(ids("   ")?.is_empty());
            assert_eq!(search(&db, "map", 1)?.len(), 1);
        }
        Ok(())
    }
}
