//! Release MiniLM search. Preserve the order of the beta's candidate dictionaries:
//! first passage wins a tie within a file, first file wins a tie in stable sorts.
use crate::{
    file_rank, files,
    names::{self, Query},
    neighbors::Neighbors,
    relevance,
};
use anyhow::{Context, Result, ensure};
use chrono::{Local, NaiveDate};
use regex::Regex;
use serde_json::{Value, json};
use shay_embedding::{Encoder, PhotoEncoder};
use shay_store::rusqlite::{self, Connection, Row, params, params_from_iter, types::Value as Sql};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::LazyLock,
};

const PART: &str = "f.*,p.start,p.page,p.words,p.body,p.id AS part";

#[derive(Clone, Default)]
pub struct Hit {
    pub id: i64,
    pub part: i64,
    pub path: String,
    pub name: String,
    pub folded: String,
    pub family: String,
    pub kind: String,
    pub ext: String,
    pub body: String,
    pub lexical: f64,
    pub semantic: f64,
    pub visual: f64,
    pub score: f64,
    pub body_terms: HashSet<String>,
    pub name_terms: HashSet<String>,
    start: Option<f64>,
    page: Option<i64>,
    words: Option<String>,
}

impl Hit {
    pub fn from_file(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            path: row.get("path")?,
            name: row.get("name")?,
            folded: row.get("folded")?,
            kind: row.get("kind")?,
            ext: row.get("ext")?,
            family: row.get("family")?,
            ..Self::default()
        })
    }
    fn passage(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            part: row.get("part")?,
            body: row.get("body")?,
            start: row.get("start")?,
            page: row.get("page")?,
            words: row.get("words")?,
            ..Self::from_file(row)?
        })
    }
    fn result(&self, terms: &[String]) -> Result<Value> {
        let mut start = self.start;
        if let Some(raw) = &self.words {
            for item in serde_json::from_str::<Vec<Value>>(raw)? {
                if names::words(&names::fold(item["word"].as_str().unwrap_or_default()))
                    .any(|w| terms.iter().any(|t| t == w))
                {
                    start = item["start"].as_f64();
                    break;
                }
            }
        }
        Ok(
            json!({"file":self.id,"path":self.path,"kind":self.kind,"snippet":brief(&self.body,terms),
            "start":start,"page":self.page}),
        )
    }
}

fn brief(body: &str, terms: &[String]) -> String {
    let text = body
        .split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let length = text.chars().count();
    if length <= 300 {
        return text;
    }
    let lower = text.to_lowercase();
    let hits: Vec<_> = terms
        .iter()
        .filter_map(|t| lower.find(t).map(|i| lower[..i].chars().count()))
        .collect();
    let (mut count, mut start) = (0, 0);
    for &pos in &hits {
        let cover = hits.iter().filter(|&&x| pos <= x && x < pos + 220).count();
        if cover > count {
            count = cover;
            start = pos.saturating_sub(55);
        }
    }
    let piece = text.chars().skip(start).take(290).collect::<String>();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        piece.trim(),
        if start + 290 < length { "…" } else { "" }
    )
}

fn intent(terms: &HashSet<&str>) -> &'static str {
    for (goal, words) in [
        ("test", "test tests check checks assertion"),
        ("data", "raw measurements dataset export json spreadsheet"),
        (
            "source",
            "native function functionality class method implementation implemented converter",
        ),
        ("script", "script runner utility"),
        (
            "guide",
            "reproduce guide explanation article documentation tutorial",
        ),
    ] {
        if words.split_whitespace().any(|w| terms.contains(w)) {
            return goal;
        }
    }
    ""
}

fn preference(goal: &str, h: &Hit) -> f64 {
    static TEST: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)test|check|spec").unwrap());
    let ext = h.ext.as_str();
    match goal {
        "test" if h.kind == "code" && TEST.is_match(&h.path) => 0.45,
        "data" if matches!(ext, "json" | "csv" | "xls" | "xlsx" | "tsv" | "jsonl") => 0.58,
        "source" if h.kind == "code" && !matches!(ext, "json" | "xml" | "ini" | "toml") => 0.4,
        "script" if matches!(ext, "py" | "ps1" | "bat" | "sh" | "js" | "rb") => 0.35,
        "guide" if h.kind == "document" => 0.35,
        _ => 0.0,
    }
}

fn language(q: &str) -> Option<&'static str> {
    [
        ("python", "py"),
        ("rust", "rs"),
        ("c#", "cs"),
        ("c++", "cpp"),
        ("json", "json"),
        ("javascript", "js"),
        ("pdf", "pdf"),
        ("markdown", "md"),
        ("excel", "xlsx"),
        ("powerpoint", "pptx"),
        ("csv", "csv"),
    ]
    .into_iter()
    .find_map(|(w, ext)| q.split_whitespace().any(|v| v == w).then_some(ext))
}

fn tokens(text: &str) -> HashSet<String> {
    names::words(&names::fold(&names::expand(text)))
        .map(str::to_owned)
        .collect()
}

fn lexical(db: &Connection, query: &Query, large: bool) -> Result<Vec<Hit>> {
    let (cond, args) = query.conditions();
    let terms = query
        .terms
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>();
    let mut ranked = Vec::new();
    let mut seen = HashSet::new();
    for (glue, rank) in [(" AND ", -1.0), (" OR ", -0.5)] {
        if !large && rank == -1.0 {
            continue;
        }
        let (sql, mut bindings) = if large {
            (
                format!(
                    "SELECT {PART},? rank FROM passages
              CROSS JOIN parts p ON p.id=passages.rowid CROSS JOIN files f ON f.id=p.file
              WHERE passages MATCH ? {cond} LIMIT 120"
                ),
                vec![Sql::Real(rank)],
            )
        } else {
            (
                format!(
                    "SELECT {PART},rank FROM passages JOIN parts p ON passages.rowid=p.id
              JOIN files f ON p.file=f.id WHERE passages MATCH ? {cond} ORDER BY rank LIMIT 150"
                ),
                vec![],
            )
        };
        bindings.push(Sql::Text(terms.join(glue)));
        bindings.extend_from_slice(&args);
        let mut st = db.prepare_cached(&sql)?;
        let mut rows = st.query(params_from_iter(bindings))?;
        while let Some(r) = rows.next()? {
            if seen.insert(r.get::<_, i64>("part")?) {
                let mut h = Hit::passage(r)?;
                h.lexical = r.get("rank")?;
                ranked.push(h);
                if large && ranked.len() >= 120 {
                    break;
                }
            }
        }
        if ranked.len() >= 90 || terms.len() == 1 {
            break;
        }
    }
    if let Some(first) = ranked.first() {
        let den = first.lexical.min(-0.00001);
        for (i, h) in ranked.iter_mut().enumerate() {
            h.lexical = 0.6 / (1.0 + i as f64 / 14.0) + 0.4 * h.lexical / den;
        }
    }
    Ok(ranked)
}

type CacheKey = (String, bool, NaiveDate);

#[derive(Default)]
pub struct Search {
    app: PathBuf,
    text_model: Option<PathBuf>,
    photo_model: Option<PathBuf>,
    encoder: Option<Encoder>,
    photo: Option<PhotoEncoder>,
    ann: Neighbors,
    rev: Option<(i64, i64)>,
    large: bool,
    wide: bool,
    cache: VecDeque<(CacheKey, Vec<Value>)>,
    token_cache: HashMap<i64, HashSet<String>>,
    context: file_rank::ContextCache,
}

impl Search {
    pub fn new(app: &Path, text_model: Option<PathBuf>, photo_model: Option<PathBuf>) -> Self {
        Self {
            app: app.to_owned(),
            text_model,
            photo_model,
            ..Self::default()
        }
    }

    fn refresh(&mut self, db: &Connection) -> Result<()> {
        // Sealing a routed range can change candidates without changing file
        // metadata. Observe generation before consulting the result cache.
        let (rev, large) = db.query_row(
            "SELECT revision,generation,passages>=65536 OR files>=65536 FROM state",
            [],
            |r| {
                Ok((
                    (r.get::<_, i64>(0)?, r.get::<_, i64>(1)?),
                    r.get::<_, bool>(2)?,
                ))
            },
        )?;
        self.large = large;
        if self.rev != Some(rev) {
            self.cache.clear();
            self.token_cache.clear();
            self.context = Default::default();
            self.rev = Some(rev);
        }
        if large && !self.wide {
            db.execute_batch("PRAGMA cache_size=-98304")?;
            self.wide = true
        }
        Ok(())
    }

    pub fn search(&mut self, db: &Connection, raw: &str, answer: bool) -> Result<Vec<Value>> {
        if raw.trim().is_empty() {
            return Ok(vec![]);
        }
        let tx = db.unchecked_transaction()?;
        self.refresh(&tx)?;
        let key = (raw.to_owned(), answer, Local::now().date_naive());
        if let Some((_, rows)) = self.cache.iter().find(|(k, _)| *k == key) {
            return Ok(rows.clone());
        }
        let mut query = names::parse(raw)?;
        if !query.terms.is_empty()
            && !names::fold(raw).contains("type:")
            && let Some(kind) = &query.kind
            && !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE kind=?)",
                [kind],
                |r| r.get::<_, bool>(0),
            )?
        {
            query.kind = None;
        }
        if self.large && query.filtered() {
            let (cond, args) = query.conditions();
            if !tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM files f WHERE 1 {cond})"),
                params_from_iter(args),
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(vec![]);
            }
        }
        let output = if query.terms.is_empty() {
            if answer {
                vec![]
            } else {
                names::search(&tx, raw, 20)?
            }
        } else {
            self.full(&tx, raw, &query, answer)?
        };
        tx.commit()?;
        if self.cache.len() >= 96 {
            self.cache.pop_front();
        }
        self.cache.push_back((key, output.clone()));
        Ok(output)
    }

    fn semantic(
        &mut self,
        db: &Connection,
        hits: &mut Vec<Hit>,
        space: &str,
        vector: &[f32],
        query: &Query,
    ) -> Result<()> {
        let count = match (self.large, query.filtered()) {
            (true, true) => 96,
            (true, false) => 32,
            (false, true) => 180,
            (false, false) => 90,
        };
        let scores = self
            .ann
            .search(db, space, vector, count)?
            .into_iter()
            .collect::<HashMap<_, _>>();
        if scores.is_empty() {
            return Ok(());
        }
        let (cond, mut args) = query.conditions();
        // IN is enumerated by rowid. Never use hash map iteration as a tie-break.
        let mut ids = scores.keys().copied().collect::<Vec<_>>();
        ids.sort_unstable();
        let marks = vec!["?"; ids.len()].join(",");
        let sql = format!(
            "SELECT {PART} FROM parts p JOIN files f ON p.file=f.id WHERE p.id IN ({marks}) {cond}"
        );
        let mut bindings = ids.into_iter().map(Sql::Integer).collect::<Vec<_>>();
        bindings.append(&mut args);
        let seen: HashMap<_, _> = hits.iter().enumerate().map(|(i, h)| (h.part, i)).collect();
        let mut st = db.prepare_cached(&sql)?;
        let mut rows = st.query(params_from_iter(bindings))?;
        while let Some(r) = rows.next()? {
            let id = r.get::<_, i64>("part")?;
            let h = if let Some(&i) = seen.get(&id) {
                &mut hits[i]
            } else {
                hits.push(Hit::passage(r)?);
                hits.last_mut().unwrap()
            };
            if space == "visual" {
                h.visual = scores[&id]
            } else {
                h.semantic = scores[&id]
            }
        }
        Ok(())
    }

    fn full(
        &mut self,
        db: &Connection,
        raw: &str,
        query: &Query,
        answer: bool,
    ) -> Result<Vec<Value>> {
        let q = &query.text;
        let terms = &query.terms;
        let mut hits = lexical(db, query, self.large)?;
        let available = |space: &str| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM vectors WHERE space=?)",
                [space],
                |r| r.get::<_, bool>(0),
            )
        };
        let vector = if let Some(model) = &self.text_model
            && available("text")?
        {
            if self.encoder.is_none() {
                self.encoder = Some(Encoder::new(model, &shay_embedding::runtime(&self.app))?)
            }
            let v = self
                .encoder
                .as_mut()
                .unwrap()
                .embed(std::slice::from_ref(q))?
                .pop()
                .context("missing text vector")?;
            self.semantic(db, &mut hits, "text", &v, query)?;
            Some(v)
        } else {
            None
        };
        if let Some(path) = &self.photo_model
            && available("visual")?
        {
            if self.photo.is_none() {
                self.photo = Some(PhotoEncoder::new(&self.app, path)?)
            }
            let v = self.photo.as_mut().unwrap().query(q)?;
            self.semantic(db, &mut hits, "visual", &v, query)?;
        }
        let mut direct =
            names::matches(db, query, if self.large { 24 } else { 40 }, Hit::from_file)?;
        let mut ids = direct.iter().map(|h| h.id).collect::<HashSet<_>>();
        if !answer {
            if !query.filtered() {
                for row in relevance::data_candidates(db, q, terms, &hits)? {
                    if ids.insert(row.id) {
                        direct.push(row)
                    }
                }
            }
            hits.extend(direct);
        }
        let mut st = db.prepare_cached("SELECT file,votes FROM feedback WHERE query=?")?;
        let votes = st
            .query_map([&files::identity(raw)[..]], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        let lang = language(q);
        let target = terms.iter().map(String::as_str).collect::<HashSet<_>>();
        let goal = intent(&target);
        let ratio = |tokens: &HashSet<String>| {
            target.iter().filter(|&&w| tokens.contains(w)).count() as f64 / terms.len() as f64
        };
        let mut best = Vec::<usize>::new();
        let mut by_id = HashMap::<i64, usize>::new();
        for (i, h) in hits.iter_mut().enumerate() {
            if self.token_cache.len() >= 4096 {
                self.token_cache.clear()
            }
            h.name_terms = self
                .token_cache
                .entry(-h.id)
                .or_insert_with(|| tokens(&h.name))
                .clone();
            if !h.body.is_empty() {
                h.body_terms = self
                    .token_cache
                    .entry(h.part)
                    .or_insert_with(|| tokens(&h.body))
                    .clone();
            }
            let overlap = ratio(&h.body_terms);
            let coverage = ratio(&h.name_terms);
            let named = ids.contains(&h.id);
            if answer && (h.body.is_empty() || overlap == 0.0 && h.semantic < 0.48) {
                continue;
            }
            if h.lexical == 0.0
                && !named
                && overlap == 0.0
                && h.semantic < (if terms.len() == 1 { 0.43 } else { 0.35 })
                && h.visual < 0.225
            {
                continue;
            }
            h.score = h.lexical * 0.59
                + (h.semantic - 0.19).max(0.0) * 2.1
                + overlap * 0.49
                + (h.visual - 0.17).max(0.0) * 8.0
                + coverage * 0.68
                + 0.35 * f64::from(Some(h.ext.as_str()) == lang)
                + 0.21 * f64::from(named)
                + 0.78 * f64::from(h.folded.contains(q))
                + 0.9 * f64::from(h.folded == *q)
                + 0.85f64.min(*votes.get(&h.id).unwrap_or(&0) as f64 * 0.24);
            h.score += preference(goal, h);
            if let std::collections::hash_map::Entry::Vacant(entry) = by_id.entry(h.id) {
                entry.insert(best.len());
                best.push(i);
            }
        }
        // Keep the best passage for each file, preserving the first accepted
        // file's position on ties. Rejected hits still inform document evidence.
        for (i, h) in hits.iter().enumerate() {
            if let Some(&j) = by_id.get(&h.id)
                && h.score > hits[best[j]].score
            {
                best[j] = i
            }
        }
        let mut ranked = best
            .into_iter()
            .map(|i| hits[i].clone())
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
        if !ranked.is_empty() {
            relevance::rerank(db, q, terms, &hits, &mut ranked)?;
            ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
            if !answer && !query.filtered() {
                file_rank::apply(
                    db,
                    raw,
                    query,
                    &hits,
                    &mut ranked,
                    vector.as_deref(),
                    &mut self.context,
                )?;
            }
        }
        ranked
            .iter()
            .take(if answer { 3 } else { 20 })
            .map(|h| h.result(terms))
            .collect()
    }
}

impl Search {
    pub fn related(&mut self, db: &Connection, fid: i64) -> Result<(Vec<Value>, String)> {
        let tx = db.unchecked_transaction()?;
        self.refresh(&tx)?;
        let (path, family, digest): (String, String, Option<Vec<u8>>) = tx.query_row(
            "SELECT path,family,digest FROM files WHERE id=?",
            [fid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut out = Vec::new();
        let mut used = HashSet::from([fid]);
        {
            let mut st=tx.prepare_cached("SELECT f.* FROM files f WHERE f.id<>? AND
                    (f.digest=? OR (f.family=? AND f.family<>'')) ORDER BY f.digest=? DESC LIMIT 20")?;
            let mut rows = st.query(params![fid, digest, family, digest])?;
            while let Some(r) = rows.next()? {
                let h = Hit::from_file(r)?;
                let mut result = h.result(&[])?;
                let identical =
                    digest.is_some() && r.get::<_, Option<Vec<u8>>>("digest")? == digest;
                result["snippet"] = json!(if identical {
                    "Identical content"
                } else {
                    "Similar filename"
                });
                used.insert(h.id);
                out.push(result);
            }
        }
        let text = tx
            .prepare_cached("SELECT body FROM parts WHERE file=? ORDER BY id LIMIT 12")?
            .query_map([fid], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !text.is_empty() {
            for space in ["visual", "text"] {
                let mut sum = Vec::<f32>::new();
                let mut n = 0;
                let mut st = tx.prepare_cached(
                    "SELECT vec FROM vectors WHERE space=? AND part IN
                    (SELECT id FROM parts WHERE file=? LIMIT 12)",
                )?;
                let mut rows = st.query(params![space, fid])?;
                while let Some(r) = rows.next()? {
                    let data = r.get_ref(0)?.as_blob()?;
                    if n == 0 {
                        sum.resize(data.len() / 4, 0.0)
                    }
                    ensure!(sum.len() * 4 == data.len(), "invalid vector");
                    for (x, bytes) in sum.iter_mut().zip(data.chunks_exact(4)) {
                        *x += f32::from_le_bytes(bytes.try_into().unwrap());
                    }
                    n += 1;
                }
                if n == 0 {
                    continue;
                }
                for v in &mut sum {
                    *v /= n as f32
                }
                let norm = sum.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-9);
                for x in &mut sum {
                    *x /= norm
                }
                let mut hits = Vec::new();
                self.semantic(&tx, &mut hits, space, &sum, &Query::default())?;
                let score = |h: &Hit| h.visual.max(h.semantic);
                hits.sort_by(|a, b| score(b).total_cmp(&score(a)));
                for h in hits {
                    if out.len() == 20 {
                        break;
                    }
                    if score(&h) > 0.57 && used.insert(h.id) {
                        out.push(h.result(&[])?);
                    }
                }
            }
        }
        tx.commit()?;
        static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\pL\pN_-]+").unwrap());
        let description = text
            .iter()
            .find(|s| !s.trim().is_empty())
            .unwrap_or(&family);
        let label = LABEL
            .find_iter(description)
            .take(8)
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(72)
            .collect::<String>();
        let ext = Path::new(&path)
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy()))
            .unwrap_or_default();
        let label = if label.trim().is_empty() {
            "Untitled"
        } else {
            label.trim()
        };
        Ok((out, format!("{label}{ext}")))
    }

    pub fn example(&mut self, db: &Connection, path: &Path, vec: &[f32]) -> Result<Vec<Value>> {
        ensure!(
            vec.len() == 512 && vec.iter().all(|x| x.is_finite()),
            "invalid example vector"
        );
        let tx = db.unchecked_transaction()?;
        self.refresh(&tx)?;
        let mut hits = Vec::new();
        self.semantic(&tx, &mut hits, "visual", vec, &Query::default())?;
        tx.commit()?;
        hits.sort_by(|a, b| b.visual.total_cmp(&a.visual));
        let mut seen = HashSet::new();
        hits.iter()
            .filter(|h| !h.path.eq_ignore_ascii_case(&path.to_string_lossy()) && seen.insert(h.id))
            .take(20)
            .map(|h| h.result(&[]))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snippets_count_characters_and_preserve_earliest_ties() {
        assert_eq!(brief("spring\x1c\x1esummer", &[]), "spring summer");
        let body = format!(
            "{}\r\nnaïve\t{}\n\norchard {}",
            "春".repeat(100),
            "a".repeat(240),
            "c".repeat(300)
        );
        let text = brief(&body, &["naïve".into(), "orchard".into()]);
        assert!(text.starts_with(&format!("…{} naïve ", "春".repeat(54))));
        assert!(text.ends_with('…'));
        assert_eq!(text.chars().count(), 292);
    }
    #[test]
    fn route_generation_invalidates_the_response_cache() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE state(revision,generation,passages,files);
            INSERT INTO state VALUES(1,2,70000,100);",
        )?;
        let mut search = Search::default();
        search.refresh(&db)?;
        search
            .cache
            .push_back((("example".into(), false, Local::now().date_naive()), vec![]));
        search.refresh(&db)?;
        assert_eq!(search.cache.len(), 1);
        db.execute("UPDATE state SET generation=generation+1", [])?;
        search.refresh(&db)?;
        assert!(search.cache.is_empty());
        Ok(())
    }
    #[test]
    fn speech_matches_word_start() -> Result<()> {
        let h = Hit {
            words: Some(r#"[{"word":"CAFÉ","start":3.75}]"#.into()),
            start: Some(1.0),
            ..Hit::default()
        };
        assert_eq!(h.result(&["café".into()])?["start"], 3.75);
        assert_eq!(h.result(&[])?["start"], 1.0);
        Ok(())
    }
}
