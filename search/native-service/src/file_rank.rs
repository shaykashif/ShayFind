//! The beta's file-level ranker. Only the first 50 files get feature weights.
//! Never reopen the user's files. Context comes from the encrypted catalog.
use crate::{
    engine::Hit,
    names::fold,
    relevance::{REPORT, TOOL, is_config, is_data, language, media, number},
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::Value;
use shay_store::rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::LazyLock,
};

const TEST_REQUEST: &str = "test tests testing tested unittest assert assertions regression fixture mock simulate checks verify verifies";
const CODE_REQUEST: &str = "implement implemented implementation code method function class routine algorithm module parser command worker wrapper library source lookup calculates parse format converts";
const GUIDE_REQUEST: &str = "guide instructions manual writeup notes article note explanation explain explains rationale documentation documented document procedure recommendation report tutorial overview";
const DATA_REQUEST: &str =
    "measurements timings dataset export spreadsheet json xlsx csv tsv raw entries totals rows";
const SCRIPT_REQUEST: &str = "script scripts utility tool runner generator installer converter setup cli command download downloads installs";
const BUILD: &str = "project manifest dependencies compiler build configuration settings compile packing packaging links features binary target executable runtime console targets version";
const GUIDES: &str =
    "explain explains explanation writeup documentation guide interpretation instructions";
const MEASURES: &str =
    "results impact score percent changed worse better deadline goal performance minimum";
const VALUES: &str =
    "data measured measurements timings json raw times csv dataset spreadsheet tsv";
const USAGE: &str = "usage instructions tutorial walkthrough install installation";
const CODE_TERMS: &str = "token tokens digits model models callback cache timeout keyboard runtime memory app window install buffer entry table worker process thread request server client api database class object array module package function compiler input output key error flag";
const PERSONAL: &[&str] = &[
    "who ",
    "when ",
    "how many ",
    "how much ",
    "how did ",
    "what did ",
    "where did ",
    "where is my ",
    "where are my ",
];
const TECH: &[&str] = &[
    "how does ",
    "where do ",
    "where does ",
    "where are ",
    "where is ",
    "how do we ",
    "why does ",
    "how is ",
    "how are ",
    "why is ",
    "why are ",
    "why do ",
];

macro_rules! pattern {
    ($s:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($s).unwrap());
        &*RE
    }};
}

fn test_name(path: &str) -> bool {
    pattern!(r"(?i)(?:^|[\\/_\-.])(?:test|tests|testing|spec|specs)(?:[\\/_\-.]|$)|(?:tests?|checks?|specs?)\.\w+$").is_match(path)
}

fn number_value(s: &str) -> &str {
    number(s).unwrap_or(match s {
        "thirteen" => "13",
        "fourteen" => "14",
        "fifteen" => "15",
        "sixteen" => "16",
        "seventeen" => "17",
        "eighteen" => "18",
        "nineteen" => "19",
        "twenty" => "20",
        other => other,
    })
}

fn folder(path: &str) -> String {
    path.rsplit_once(['\\', '/'])
        .map_or_else(String::new, |(dir, _)| {
            dir.replace('/', "\\").to_lowercase()
        })
}

fn one_of(s: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|p| s.starts_with(p))
}

fn narrative(ext: &str) -> bool {
    matches!(ext, "md" | "rst" | "adoc" | "docx" | "pdf" | "odt")
}

fn scripting(ext: &str) -> bool {
    matches!(ext, "py" | "sh" | "ps1" | "bat" | "rb" | "js")
}

fn source(h: &Hit) -> bool {
    h.kind == "code" && !is_config(&h.ext) && !h.ext.ends_with("proj") && !is_data(&h.ext)
}

struct Roles {
    source: bool,
    test: bool,
    script: bool,
    guide: bool,
    prose: bool,
    category: Option<usize>,
}

fn roles(h: &Hit) -> Roles {
    let ext = h.ext.as_str();
    let config = is_config(ext) || ext.ends_with("proj");
    let data = is_data(ext) || h.kind == "spreadsheet";
    let source = source(h);
    let guide = h.kind == "document" && !matches!(ext, "txt" | "log" | "srt");
    // Indices address CATEGORIES, in the same order as the projection matrix.
    let category = if config {
        Some(0)
    } else if data {
        Some(1)
    } else if h.kind == "document" || matches!(ext, "html" | "htm") {
        Some(2)
    } else if source {
        Some(if scripting(ext) { 3 } else { 4 })
    } else {
        None
    };
    Roles {
        source,
        test: (source || config) && test_name(&h.path),
        script: source && (TOOL.is_match(&h.path) || matches!(ext, "bat" | "ps1" | "sh")),
        guide,
        prose: h.kind == "document" && !guide && !data,
        category,
    }
}

struct Request<'a> {
    q: &'a str,
    terms: &'a [String],
    keys: HashSet<&'a str>,
    languages: HashSet<&'static str>,
    compounds: HashSet<&'a str>,
}

impl<'a> Request<'a> {
    fn new(q: &'a str, terms: &'a [String]) -> Self {
        Self {
            q,
            terms,
            keys: terms.iter().map(String::as_str).collect(),
            languages: q.split_whitespace().filter_map(language).collect(),
            compounds: pattern!(r"\b\w+_\w+\b")
                .find_iter(q)
                .map(|m| m.as_str())
                .collect(),
        }
    }

    fn any(&self, list: &str) -> bool {
        list.split_ascii_whitespace().any(|k| self.keys.contains(k))
    }

    fn describe(&self) -> impl Fn(&Roles) -> [bool; 8] {
        let q = self.q;
        let code = self.any(CODE_REQUEST) || !self.languages.is_empty() || q.contains('_');
        let test = self.any(TEST_REQUEST);
        let script = self.any(SCRIPT_REQUEST);
        let guide = self.any(GUIDE_REQUEST) || one_of(q, &["how to ", "how do i ", "why did "]);
        let technical = !one_of(q, PERSONAL)
            && one_of(
                q,
                &[
                    "where do ",
                    "where does ",
                    "where are ",
                    "where is ",
                    "how does ",
                    "why does ",
                    "how are ",
                    "how do we ",
                    "what stops ",
                    "how is ",
                ],
            );
        let personal = one_of(
            q,
            &[
                "who ",
                "when ",
                "how many ",
                "how much ",
                "where was ",
                "what did ",
                "when did ",
                "where did ",
            ],
        ) || self.any("message letter email meeting tomorrow yesterday");
        let data = self.any(DATA_REQUEST) || q.contains("machine readable");
        let prose = !(technical || code || guide || data || test || script || self.any(BUILD));
        move |r: &Roles| {
            [
                script && r.script,
                code && r.source,
                technical && r.source,
                technical && r.guide,
                personal && r.prose,
                prose && r.prose,
                test && r.test,
                guide && r.guide,
            ]
        }
    }

    fn series_ends(&self, ranked: &[Hit]) -> HashSet<i64> {
        let first = self.any("original initial first earliest oldest");
        let last = self.any("latest last newest recent final");
        let mut ends = HashSet::new();
        if first == last
            || !(self.any(VALUES)
                || self.any("version versions release draft results revision export"))
        {
            return ends;
        }
        let mut series = HashMap::new();
        for h in ranked {
            if let Some(c) =
                pattern!(r"^(.+?)[ ._-]*v?(\d+)(?:[ ._-].*)?\.[a-z0-9]+$").captures(&h.folded)
            {
                let group = (folder(&h.path), c.get(1).unwrap().as_str(), h.ext.as_str());
                // Compare by digit count then by text, avoiding integer overflow.
                let digits = c.get(2).unwrap().as_str().trim_start_matches('0');
                series
                    .entry(group)
                    .or_insert_with(Vec::new)
                    .push((h.id, (digits.len(), digits)));
            }
        }
        for files in series.values() {
            let min = files.iter().map(|r| r.1).min().unwrap();
            let max = files.iter().map(|r| r.1).max().unwrap();
            let wanted = if first { min } else { max };
            if min != max {
                ends.extend(files.iter().filter(|(_, v)| *v == wanted).map(|r| r.0));
            }
        }
        ends
    }
}

// The beta's lookbehind on switches and lookahead on quotes are expressed
// without backtracking. Capture just the switch, preserving its leading "--".
fn switches(text: &str) -> impl Iterator<Item = &str> {
    pattern!(r"(?:^|[^\w])(--[a-z][a-z0-9-]*\b)")
        .captures_iter(text)
        .map(|c| c.get(1).unwrap().as_str())
}
fn quotes(text: &str) -> impl Iterator<Item = &str> {
    pattern!(r#"(?:^|[\s(])['"\x60]([^'"\x60\n]{4,72})['"\x60]"#)
        .captures_iter(text)
        .filter(move |c| !pattern!(r"^[\p{L}\p{N}_]").is_match(&text[c.get(0).unwrap().end()..]))
        .map(|c| c.get(1).unwrap().as_str())
}

type Evidence = HashMap<i64, String>;

fn structure(raw: &str, req: &Request<'_>, records: &Evidence, ranked: &mut [Hit]) -> Result<()> {
    let q = req.q;
    let project = req.any("executable compiler compile build desktop net dll project solution")
        && req.any(
            "settings console windowed links warnings harness copies targets targeting references",
        );
    let manifest = req
        .any("enabling optional dependencies requires features manifest dependency package")
        && req
            .any("apis compiler package libraries build dependency modules packages dependencies");
    let measures = req.any(MEASURES);
    let guide = req.any(GUIDES)
        || req.any(USAGE)
        || q.ends_with(" manual")
        || q.starts_with("manual ")
        || ((q.starts_with("why ") || req.any("note notes report")) && measures);
    let values = (req.any(VALUES)
        || q.contains("machine readable")
        || q.contains("did we record")
        || (q.contains('_') && req.keys.contains("values"))
        || (req.any("results percentiles run replay")
            && req.any("minutes seconds trials original thread")))
        && (!guide || req.any("data json raw csv"));
    let wants_test = req.any("tests testing test checks check harness");
    let mut identifiers: HashSet<String> = pattern!(r"\b\w*[a-z]\w*[a-z][A-Z]\w+\b")
        .find_iter(&raw.chars().take(500).collect::<String>())
        .map(|m| fold(m.as_str()))
        .collect();
    identifiers.extend(req.compounds.iter().map(|s| s.to_string()));
    let quoted: Vec<_> = quotes(q).collect();
    let flags: HashSet<_> = switches(q).collect();
    let ends = req.series_ends(ranked);
    if !(project || manifest || guide || values)
        && identifiers.is_empty()
        && quoted.is_empty()
        && flags.is_empty()
        && ends.is_empty()
    {
        return Ok(());
    }
    let reports: HashMap<_, _> = ranked
        .iter()
        .filter(|h| narrative(&h.ext))
        .map(|h| ((folder(&h.path), h.family.clone()), h.score))
        .collect();
    let pieces = q.replace('-', " ");
    let phrases: HashSet<_> = pieces
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|p| p[0].chars().count() + p[1].chars().count() > 7)
        .map(|p| p.join(" "))
        .collect();
    let mut unit_values = Vec::new();
    let mut large_numbers = Vec::new();
    if values {
        for c in pattern!(
            r"\b(\w+)\s+(milliseconds|seconds|minutes|hours|days|bytes|kilobytes|megabytes)\b"
        )
        .captures_iter(q)
        {
            let value = number_value(&c[1]);
            if pattern!(r"^\d+$").is_match(value) {
                unit_values.push(Regex::new(&format!(
                    r#"\b\w*{}"\s*:\s*{}\b"#,
                    &c[2], value
                ))?);
            }
        }
        for w in req.terms {
            if pattern!(r"^\d{3,}$").is_match(w) {
                large_numbers.push(Regex::new(&format!(r"\b{w}\b"))?);
            }
        }
    }
    let usage = req.any(USAGE) || req.keys.contains("manual");
    for h in ranked {
        let text = &records[&h.id];
        let ext = &h.ext;
        let mut add = if ends.contains(&h.id) { 0.85 } else { 0.0 };
        if project && ext.ends_with("proj") {
            add += 2.0
                + if wants_test == test_name(&h.path) {
                    1.2
                } else {
                    0.0
                };
        } else if manifest && is_config(ext) {
            let count = req
                .terms
                .iter()
                .filter(|word| text.contains(word.as_str()))
                .count();
            add += 1.5 + (count as f64 * 0.3).min(1.4);
        } else if guide && narrative(ext) {
            add += 0.95;
            if usage && !measures {
                if h.family
                    .split_whitespace()
                    .any(|w| matches!(w, "readme" | "usage" | "guide" | "manual" | "install"))
                {
                    add += 0.65
                }
            } else if REPORT.is_match(&h.path) {
                add += 0.55
            }
            if req.keys.contains("percent") && pattern!(r"\b\d+\.\d+\s+percentage").is_match(text) {
                add += 0.4
            }
        } else if values && is_data(ext) {
            add += 0.85;
            if !req.keys.contains("json")
                && let Some(sibling) = reports.get(&(folder(&h.path), h.family.clone()))
            {
                add += 0.35 * sibling.min(3.5);
            }
            if req
                .compounds
                .iter()
                .any(|w| text.contains(&format!("\"{w}\"")))
            {
                add += 1.4
            }
            for test in &unit_values {
                if test.is_match(text) {
                    add += 1.65
                }
            }
            if req.any("data json record") {
                let normalized = text.replace(['-', '_'], " ");
                add += 0.8
                    * phrases
                        .iter()
                        .filter(|p| normalized.contains(p.as_str()))
                        .take(2)
                        .count() as f64;
            }
            for test in &large_numbers {
                if test.is_match(text) {
                    add += 1.25
                }
            }
        }
        if quoted.iter().any(|s| text.contains(s)) {
            add += 1.5
        }
        if !flags.is_empty() && switches(text).any(|s| flags.contains(s)) {
            add += 1.0
        }
        add += identifiers
            .iter()
            .filter(|word| text.contains(word.as_str()))
            .take(2)
            .count() as f64
            * 0.7;
        h.score += add;
    }
    Ok(())
}

fn numeric_evidence(q: &str) -> Result<Vec<(Regex, f64)>> {
    let mut units = HashSet::new();
    for cap in
        pattern!(r"\b(\w+)[- ](second|minute|day|hour|millisecond|byte)s?\b").captures_iter(q)
    {
        let value = number_value(&cap[1]);
        if pattern!(r"^\d+$").is_match(value) {
            units.insert(value.to_owned());
            if &cap[2] == "second" {
                let raw = value.trim_start_matches('0');
                units.insert(if raw.is_empty() {
                    "0".to_owned()
                } else {
                    format!("{raw}000")
                });
            }
        }
    }
    let mut numbers = units.clone();
    numbers.extend(
        pattern!(r"\b\d{2,}\b")
            .find_iter(q)
            .map(|m| m.as_str().to_owned()),
    );
    numbers
        .into_iter()
        .map(|s| {
            let digits = s
                .chars()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join("_?");
            Ok((
                Regex::new(&format!(r"\b{digits}\b"))?,
                if units.contains(&s) { 1.9 } else { 0.8 },
            ))
        })
        .collect()
}

fn source_evidence(req: &Request<'_>, records: &Evidence, ranked: &mut [Hit]) -> Result<()> {
    let q = req.q;
    let script = req.any("script scripts generator utility installer converter runner");
    let test = req.any(TEST_REQUEST);
    let tech = one_of(q, TECH);
    let report = req.any(GUIDES)
        || req.any("language manual results raw times timings spreadsheet measurements");
    let explicit = req.any(CODE_REQUEST)
        || req.any("formatted print calculate check checks assert verify")
        || q.contains('_');
    let verify = req
        .any("verify assert assertion fails fail failure checks check simulate regression error");
    let has_languages = !req.languages.is_empty();
    let build = req.any("module modules library") && has_languages;
    let output = (tech
        && req
            .any("output formatted print writes generated generates calculates generator dataset"))
        || (q.contains('_')
            && !one_of(q, &["json", "raw"])
            && req.any("includes writes outputs generates creates populates"));
    let want_source = script || explicit || ((tech || has_languages) && !report);
    if !(want_source || test || output)
        || !(explicit || script || test || verify || has_languages || output || req.any(CODE_TERMS))
        || one_of(q,PERSONAL)
        || req.any("project manifest dependencies compiler executable command configuration console instructions")
        || !ranked.iter().any(source) {
        return Ok(());
    }
    let constants = numeric_evidence(q)?;
    for h in ranked {
        let role = roles(h);
        if !role.source {
            if (output || script) && is_data(&h.ext) && req.any(VALUES) {
                h.score -= 1.75;
            }
            continue;
        }
        let body = &records[&h.id];
        let mut add = 0.0;
        if output {
            if req.compounds.is_empty() {
                add += 1.35
            } else if req.compounds.iter().any(|w| body.contains(w)) {
                add += 3.85
            }
        }
        if want_source {
            if tech && !report {
                add += 1.05
            }
            if req.languages.len() == 1 && req.languages.contains(h.ext.as_str()) && !report {
                add += 0.75
            }
            if script && role.script {
                add += 1.5
            }
            if script && scripting(&h.ext) {
                add += 0.75
            }
            if script && body.contains("__main__") {
                add += 0.4
            }
            add += constants
                .iter()
                .filter(|(pattern, _)| pattern.is_match(body))
                .map(|(_, value)| *value)
                .fold(0.0, f64::max);
        }
        if verify
            && !script
            && pattern!(r"\bassert(?:[!.( _]|ion)|\b(?:throw|raise)\s+|\b(?:ensure|bail|panic)!")
                .is_match(body)
        {
            add += 0.45
        }
        if build
            && pattern!(r"\bmod\s+\w+;|\bexport\s+(?:\*|\{|default)|\b__all__\s*=").is_match(body)
        {
            add += 1.0
        }
        if test && !script {
            if pattern!(r"#\[test\]|\[fact\]|@test|def test_|\bassert[!( _]|\bexpect\(")
                .is_match(body)
            {
                add += 0.98
            } else if role.test {
                add += 0.5
            }
            if role.test && !has_languages && req.any("verify simulate checks regression") {
                add += 1.25
            }
        } else if want_source && !script && role.test {
            add -= 0.25
        }
        h.score += add;
    }
    Ok(())
}

const DIM: usize = 384;
const CATEGORIES: [&str; 5] = ["config", "data", "document", "script", "source"];
const FEATURES: [&str; 8] = [
    "script",
    "source",
    "source_question",
    "source_guide",
    "letter",
    "prose",
    "test_request",
    "guide",
];

struct Model {
    weights: [f64; 8],
    mean: [f32; DIM],
    projection: [[f32; DIM]; 5],
}

fn as_vector(value: &Value) -> Result<[f32; DIM]> {
    let data = value.as_array().context("missing role vector")?;
    ensure!(data.len() == DIM, "unexpected role vector width");
    let mut vector = [0.0; DIM];
    for (out, x) in vector.iter_mut().zip(data) {
        *out = x.as_f64().context("invalid projection component")? as f32;
        ensure!(out.is_finite(), "non-finite role vector");
    }
    Ok(vector)
}

impl Model {
    fn load() -> Result<Self> {
        let json: Value = serde_json::from_str(include_str!("../../file_rank.json"))?;
        let features = json["weights"]
            .as_object()
            .context("missing ranker features")?;
        ensure!(
            json["version"] == 1 && features.len() == FEATURES.len(),
            "unexpected file ranker version"
        );
        let mut weights = [0.0; 8];
        for (out, key) in weights.iter_mut().zip(FEATURES) {
            *out = features
                .get(key)
                .and_then(Value::as_f64)
                .context("missing ranker weight")?;
            ensure!(out.is_finite(), "non-finite weight");
        }
        let mean = as_vector(&json["mean"])?;
        let mut projection = [[0.0; DIM]; 5];
        for (out, role) in projection.iter_mut().zip(CATEGORIES) {
            *out = as_vector(&json["roles"][role])?;
        }
        Ok(Self {
            weights,
            mean,
            projection,
        })
    }
    fn affinities(&self, vector: Option<&[f32]>) -> [f64; 5] {
        let Some(vector) = vector else {
            return [0.0; 5];
        };
        let centered: [f32; DIM] = std::array::from_fn(|i| vector[i] - self.mean[i]);
        std::array::from_fn(|i| 0.5 * f64::from(dot(&self.projection[i], &centered)).max(0.0))
    }
}

// Matrix projections and contextual similarities use float32. Promotion to
// f64 happens only at the same score update boundaries as in file_rank.py.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), DIM);
    debug_assert_eq!(b.len(), DIM);
    let mut lanes = [0.0f32; 8];
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            lanes[i] += x[i] * y[i];
        }
    }
    let [a, b, c, d, e, f, g, h] = lanes;
    ((a + e) + (c + g)) + ((b + f) + (d + h))
}

// NumPy's pairwise sum uses eight accumulators for up to 128 values.
fn mean_passage_score(scores: &[f32]) -> f32 {
    let mut sum = 0.0;
    let mut groups = scores.chunks_exact(8);
    if let Some(first) = groups.next() {
        let mut lanes = [0.0f32; 8];
        lanes.copy_from_slice(first);
        for x in &mut groups {
            for i in 0..8 {
                lanes[i] += x[i]
            }
        }
        let [a, b, c, d, e, f, g, h] = lanes;
        sum = ((a + b) + (c + d)) + ((e + f) + (g + h));
    }
    for x in groups.remainder() {
        sum += x
    }
    sum / (scores.len() as f32)
}

const PASSAGES: usize = 128;
const CACHE_FILES: usize = 96;

/// Owned by one reader and cleared by the engine when the revision changes.
/// No data survives the reader. Maximum vector storage is 18 MiB.
#[derive(Default)]
pub struct ContextCache(VecDeque<(i64, Vec<[f32; DIM]>)>);

impl ContextCache {
    fn vectors(&mut self, db: &Connection, fid: i64) -> Result<&[[f32; DIM]]> {
        if let Some(pos) = self.0.iter().position(|(key, _)| *key == fid) {
            let entry = self.0.remove(pos).unwrap();
            self.0.push_back(entry);
        } else {
            let mut statement = db.prepare_cached(
                "SELECT v.vec FROM parts p CROSS JOIN vectors v ON v.part=p.id
                 WHERE p.file=? AND v.space='text' ORDER BY p.id LIMIT ?",
            )?;
            let mut rows = statement.query([fid, PASSAGES as i64])?;
            let mut matrix = Vec::new();
            while let Some(row) = rows.next()? {
                let bytes = row.get_ref(0)?.as_blob()?;
                if bytes.len() == 4 * DIM {
                    matrix.push(std::array::from_fn(|i| {
                        f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())
                    }));
                }
            }
            if self.0.len() == CACHE_FILES {
                self.0.pop_front();
            }
            self.0.push_back((fid, matrix));
        }
        Ok(&self.0.back().unwrap().1)
    }
}

fn sort_shortlist(ranked: &mut [Hit], discounts: &HashMap<i64, f64>) {
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    let priority = |h: &Hit| discounts.get(&h.id).copied().unwrap_or(0.0) - h.score;
    let n = ranked.len().min(5);
    ranked[..n].sort_by(|a, b| priority(a).total_cmp(&priority(b)));
}

fn refine(
    db: &Connection,
    cache: &mut ContextCache,
    ranked: &mut [Hit],
    vector: &[f32],
    discounts: &HashMap<i64, f64>,
) -> Result<()> {
    if ranked.len() < 5 || !ranked[..5].iter().all(source) {
        return Ok(());
    }
    let n = ranked.len().min(20);
    let group = &mut ranked[..n];
    let same_type = group.iter().all(|h| source(h) && h.ext == group[0].ext);
    for h in group.iter_mut().filter(|h| source(h)) {
        let matrix = cache.vectors(db, h.id)?;
        if matrix.is_empty() {
            continue;
        }
        let mut scores = [0.0; PASSAGES];
        let mut max = f32::NEG_INFINITY;
        for (row, s) in matrix.iter().zip(&mut scores) {
            *s = dot(row, vector);
            max = max.max(*s);
        }
        if same_type {
            h.score += 3.0 * f64::from(max + mean_passage_score(&scores[..matrix.len()]));
        } else {
            let mut center = [0.0f32; DIM];
            for row in matrix {
                for (x, y) in center.iter_mut().zip(row) {
                    *x += *y
                }
            }
            for x in &mut center {
                *x /= matrix.len() as f32
            }
            let similarity =
                f64::from(dot(&center, vector)) / f64::from(dot(&center, &center).sqrt()).max(1e-8);
            h.score += 1.5 * (f64::from(max) + similarity);
        }
    }
    sort_shortlist(group, discounts);
    Ok(())
}

pub fn apply(
    db: &Connection,
    raw: &str,
    query: &crate::names::Query,
    hits: &[Hit],
    ranked: &mut [Hit],
    vector: Option<&[f32]>,
    cache: &mut ContextCache,
) -> Result<()> {
    let (q, terms) = (query.text.as_str(), query.terms.as_slice());
    if ranked.len() <= 1
        || ranked.iter().take(5).any(media)
        || ranked.iter().take(50).any(|h| h.folded == q)
    {
        return Ok(());
    }
    ensure!(
        vector.is_none_or(|v| v.len() == DIM),
        "expected MiniLM query width"
    );
    // This is the frozen beta projection, embedded directly from the source asset.
    static MODEL: LazyLock<Model> =
        LazyLock::new(|| Model::load().expect("invalid built-in file ranker"));
    let affinities = MODEL.affinities(vector);
    let req = Request::new(q, terms);
    let describe = req.describe();
    let n = ranked.len().min(50);
    let top = &mut ranked[..n];
    let mut records: Evidence = top.iter().map(|h| (h.id, String::new())).collect();
    for h in hits {
        if let Some(record) = records.get_mut(&h.id) {
            if !record.is_empty() {
                record.push('\n')
            }
            record.push_str(&fold(&h.body));
        }
    }
    structure(raw, &req, &records, top)?;
    let before: Vec<_> = top.iter().map(|h| h.score).collect();
    source_evidence(&req, &records, top)?;
    let mut discounts = HashMap::new();
    for (h, prior) in top.iter_mut().zip(before) {
        // Only the source-evidence increment is discounted in the first five.
        discounts.insert(h.id, 0.75 * (h.score - prior));
        let role = roles(h);
        let features = describe(&role);
        let bonus: f64 = MODEL
            .weights
            .iter()
            .zip(features)
            .filter_map(|(w, on)| on.then_some(*w))
            .sum();
        h.score += bonus + role.category.map_or(0.0, |i| affinities[i]);
    }
    sort_shortlist(ranked, &discounts);
    if let Some(vector) = vector {
        refine(db, cache, ranked, vector, &discounts)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_model_has_expected_shape_and_affinities() -> Result<()> {
        let model = Model::load()?;
        assert_eq!(model.affinities(Some(&model.mean)), [0.0; 5]);
        assert_eq!(model.affinities(None), [0.0; 5]);
        assert!(model.weights.iter().all(|v| v.is_finite()));
        let delta = [1.0f32; DIM];
        assert_eq!(dot(&delta, &delta), DIM as f32);
        for n in 1..=128 {
            assert_eq!(mean_passage_score(&delta[..n]), 1.0);
        }
        Ok(())
    }

    #[test]
    fn quoted_identifiers_and_numeric_literals() -> Result<()> {
        assert_eq!(
            quotes("search 'lamp shade' \"trailing\"s").collect::<Vec<_>>(),
            ["lamp shade"]
        );
        assert_eq!(
            switches("use --report-file or x--ignored").collect::<Vec<_>>(),
            ["--report-file"]
        );
        let evidence = numeric_evidence("delay seventeen seconds, use 47")?;
        assert!(
            evidence
                .iter()
                .any(|(re, v)| *v == 1.9 && re.is_match("wait(17_000);"))
        );
        assert!(
            evidence
                .iter()
                .any(|(re, v)| *v == 0.8 && re.is_match("length = 47;"))
        );
        assert!(test_name("dir/UnitTests.cs"));
        Ok(())
    }

    #[test]
    fn context_cache_bounds_and_malformed_rows() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE parts(id INTEGER PRIMARY KEY,file INTEGER);
        CREATE TABLE vectors(part INTEGER,space TEXT,vec BLOB);
        INSERT INTO parts VALUES (1,1),(2,1),(3,1);
        INSERT INTO vectors VALUES (1,'visual',zeroblob(1536)),(2,'text',zeroblob(3)),(3,'text',zeroblob(1536));")?;
        let mut cache = ContextCache::default();
        assert_eq!(cache.vectors(&db, 1)?.len(), 1);
        for i in 2..=96 {
            assert!(cache.vectors(&db, i)?.is_empty())
        }
        assert_eq!(cache.vectors(&db, 1)?.len(), 1);
        cache.vectors(&db, 97)?;
        assert_eq!(cache.0.len(), CACHE_FILES);
        assert_eq!(cache.0.front().unwrap().0, 3);
        Ok(())
    }
}
