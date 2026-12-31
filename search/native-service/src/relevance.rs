//! File-level relevance from already retrieved passages. Keep the signals and
//! their order in sync with relevance.py. Document links are lexical evidence
//! only: they never cause any filesystem access.
use crate::{engine::Hit, names::fold};
use anyhow::Result;
use regex::Regex;
use shay_store::rusqlite::{Connection, params_from_iter};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

type Terms<'a> = HashSet<&'a str>;
type Variants<'a> = HashMap<String, &'a str>;

pub(crate) fn is_data(ext: &str) -> bool {
    matches!(
        ext,
        "csv" | "tsv" | "json" | "jsonl" | "xls" | "xlsx" | "parquet"
    )
}

pub(crate) fn is_config(ext: &str) -> bool {
    matches!(
        ext,
        "ini" | "xml" | "toml" | "yaml" | "yml" | "cfg" | "config" | "gradle" | "sln"
    )
}

pub(crate) fn media(h: &Hit) -> bool {
    h.visual != 0.0 || matches!(h.kind.as_str(), "video" | "audio" | "image")
}

pub(crate) fn language(q: &str) -> Option<&'static str> {
    q.split_whitespace().find_map(|word| match word {
        "python" => Some("py"),
        "rust" => Some("rs"),
        "c#" => Some("cs"),
        "c++" => Some("cpp"),
        "javascript" => Some("js"),
        "java" => Some("java"),
        "ruby" => Some("rb"),
        "kotlin" => Some("kt"),
        "typescript" => Some("ts"),
        "swift" => Some("swift"),
        "golang" => Some("go"),
        _ => None,
    })
}

pub(crate) fn number(word: &str) -> Option<&'static str> {
    match word {
        "zero" => Some("0"),
        "one" => Some("1"),
        "two" => Some("2"),
        "three" => Some("3"),
        "four" => Some("4"),
        "five" => Some("5"),
        "six" => Some("6"),
        "seven" => Some("7"),
        "eight" => Some("8"),
        "nine" => Some("9"),
        "ten" => Some("10"),
        "eleven" => Some("11"),
        "twelve" => Some("12"),
        _ => None,
    }
}

const GENERIC: &str = "test tests code script check checks python rust function method how use uses text class json file only just this existing another do into before after where that set list";
const DESCRIBE: &str = "guide documentation instructions explanation walkthrough report article writeup procedure rules tutorial manual";
const IMPLEMENT: &str = "class methods method function code implementation implements implemented symbols symbol native library script utility runner converter source algorithm kernel kernels parser modules constant parse intercepts rust python";
const ACTION: &str = "generate rank compute intercept draw sort compile convert parse build render";
const SETUP: &str = "setup prepare install bootstrap download initialize init";
const DECLARATIONS: &str =
    "fn def function class struct enum interface const void int bool float string mod record";

static TEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:^|[/\\_.-])(?:tests|specs|checks|testing)(?:$|[/\\_.-])",
        r"|(?:tests?|checks?)\.|[/\\]test_",
    ))
    .unwrap()
});
static TEST_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^test[_-]|tests?\.|checks?\.|specs?\.)").unwrap());
static TEST_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[/\\](?:tests|specs|testing)[/\\]").unwrap());
pub(crate) static TOOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[/\\](?:bin|tools?|util(?:itie)?s?|commands?|scripts?|cli)[/\\]").unwrap()
});
pub(crate) static REPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[/\\](?:analys[ie]s|reports?|results?|benchmarks?|measurements?)[/\\]")
        .unwrap()
});

// Here the beta separates decimal digits from other alphanumerics and
// treats '_' as punctuation. This differs from its ordinary query tokenizer.
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\pL\p{Nl}\p{No}]+|\d+").unwrap());
static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^#{1,6} (.+)").unwrap());
static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:fn|def|function|class|struct|enum|interface|const|void|int|bool",
        r"|float|string|mod|record)\s+([\pL\pN_]+)",
    ))
    .unwrap()
});
static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[([^\]\n]{1,100})\]\(([^()\n]{1,180})\)").unwrap());
static MAIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bmain\s*\(|\b__main__\b").unwrap());
static IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[\pL\pN_]+_[\pL\pN_]+\b").unwrap());
// CPython 3.12 str.isdigit accepts some non-decimal digits, too.
static DIGIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^[\d²³¹\u{1369}-\u{1371}\u{19DA}\u{2070}\u{2074}-\u{2079}\u{2080}-\u{2089}",
        r"\u{2460}-\u{2468}\u{2474}-\u{247C}\u{2488}-\u{2490}\u{24EA}\u{24F5}-\u{24FD}",
        r"\u{24FF}\u{2776}-\u{277E}\u{2780}-\u{2788}\u{278A}-\u{2792}\u{10A40}-\u{10A43}",
        r"\u{10E60}-\u{10E68}\u{11052}-\u{1105A}\u{1F100}-\u{1F10A}]+$",
    ))
    .unwrap()
});

fn parts(value: &str) -> impl Iterator<Item = &str> {
    WORD.find_iter(value).map(|m| m.as_str())
}

fn any(set: &Terms<'_>, candidates: &str) -> bool {
    candidates.split_ascii_whitespace().any(|s| set.contains(s))
}

fn variants(mut terms: Vec<&str>) -> Variants<'_> {
    terms.sort_unstable();
    let mut out = HashMap::new();
    for &word in &terms {
        if let Some(digit) = number(word) {
            out.insert(digit.to_owned(), word);
        }
        let short = match word {
            "minimum" => "min",
            "maximum" => "max",
            "average" => "avg",
            "number" => "num",
            "configuration" => "config",
            "arguments" => "args",
            "initialize" => "init",
            "modules" => "mod",
            "function" => "fn",
            "dependencies" => "deps",
            _ => "",
        };
        if !short.is_empty() {
            out.insert(short.to_owned(), word);
        }
        if word.chars().count() >= 4 {
            out.insert(word.strip_suffix('s').unwrap_or(word).to_owned(), word);
            out.insert(format!("{word}s"), word);
            for suffix in ["ing", "ed", "es", "er"] {
                if let Some(root) = word.strip_suffix(suffix)
                    && root.chars().count() >= 3
                {
                    out.insert(root.to_owned(), word);
                    out.insert(format!("{root}e"), word);
                }
            }
        }
    }
    for word in terms {
        out.insert(word.to_owned(), word);
    }
    out
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Goal {
    Project,
    Config,
    Test,
    Data,
    Guide,
    Source,
    Other,
}

fn purpose(q: &str, terms: &Terms<'_>) -> Goal {
    let first = q.split(' ').next().unwrap_or_default();
    if terms.contains("project")
        && (q.split_whitespace().any(|s| s == "file")
            || terms.contains("test")
            || q.starts_with("which project"))
    {
        Goal::Project
    } else if any(terms, "dependencies manifest configuration features") {
        Goal::Config
    } else if any(terms, "test tests assertion regression unittest specs")
        || q.starts_with("check that")
    {
        Goal::Test
    } else if any(
        terms,
        "json measurements dataset spreadsheet raw export results timings",
    ) {
        Goal::Data
    } else if any(terms, DESCRIBE)
        || ["how to ", "how do i ", "why "]
            .iter()
            .any(|s| q.starts_with(s))
        || terms.contains("shortcut")
    {
        Goal::Guide
    } else if any(terms, IMPLEMENT)
        || ACTION.split_ascii_whitespace().any(|s| first == s)
        || [
            "where do ",
            "where is ",
            "where does ",
            "how does ",
            "how do we ",
            "how are ",
            "how is ",
        ]
        .iter()
        .any(|s| q.starts_with(s))
        || q.contains('_')
    {
        Goal::Source
    } else {
        Goal::Other
    }
}

fn flag(value: bool) -> f64 {
    if value { 1.0 } else { 0.0 }
}

fn affinity(goal: Goal, h: &Hit, terms: &Terms<'_>) -> f64 {
    let path = &h.path;
    let ext = h.ext.as_str();
    let project = ext.ends_with("proj") || ext == "sln";
    let config = project || is_config(ext);
    let source = h.kind == "code" && !config && !is_data(ext);
    let test = source && TEST.is_match(path);
    let explicit = test
        && (TEST_NAME.is_match(path.rsplit(['/', '\\']).next().unwrap_or(""))
            || TEST_DIR.is_match(path));
    match goal {
        Goal::Project if project => {
            1.24 - 0.32 * flag(TEST.is_match(path) != terms.contains("test"))
        }
        Goal::Config if config || ext == "json" => 0.86,
        Goal::Guide if h.kind == "document" => {
            0.56 + 0.35
                * flag(
                    REPORT.is_match(path)
                        && any(terms, "report procedure study results trials experiment"),
                )
        }
        Goal::Test if test => 0.55 + 0.24 * flag(explicit),
        Goal::Data if is_data(ext) => 1.07,
        Goal::Source if source => {
            let native = matches!(ext, "c" | "cpp" | "cc" | "cxx" | "h" | "hpp" | "rs");
            let mut score = 0.68 + 0.29 * flag(terms.contains("native") && native);
            if test {
                score -= if explicit { 0.48 } else { 0.03 }
            }
            if any(terms, "script utility runner tool converter cli") && TOOL.is_match(path) {
                score += 0.42
            }
            if terms.contains("function") && !TOOL.is_match(path) {
                score += 0.3
            }
            score
        }
        Goal::Other if test && !terms.contains("tested") => -0.2,
        _ => 0.0,
    }
}

fn dirname(path: &str) -> &str {
    path.rsplit_once(['/', '\\']).map_or("", |(dir, _)| dir)
}

fn normcase(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

// Join a relative Markdown link to an indexed Windows path, without touching
// the target. Collapse '.' and '..' as ntpath.normpath would on a local drive.
fn link_path(source: &str, reference: &str) -> Option<String> {
    if reference.contains(':') || reference.starts_with(['/', '\\']) {
        return None;
    }
    let folder = dirname(source);
    let mut items: Vec<_> = folder
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    let anchor = usize::from(items.first().is_some_and(|s| s.ends_with(':')));
    let file = reference.split('#').next()?;
    for item in file.split(['/', '\\']) {
        match item {
            "" | "." => (),
            ".." if items.len() > anchor && items.last() != Some(&"..") => {
                items.pop();
            }
            ".." if anchor != 0 => (),
            _ => items.push(item),
        }
    }
    Some(items.join("\\").to_lowercase())
}

/// Data exports can contain little text of their own. Check indexed siblings
/// of matching reports and indexed names only. Called for unfiltered file queries.
pub fn data_candidates(
    db: &Connection,
    q: &str,
    terms: &[String],
    hits: &[Hit],
) -> Result<Vec<Hit>> {
    if purpose(q, &terms.iter().map(String::as_str).collect()) != Goal::Data {
        return Ok(Vec::new());
    }
    let mut paths: HashMap<&str, HashSet<String>> = HashMap::new();
    let mut families = Vec::new();
    for h in hits {
        if h.kind == "document" && !h.family.is_empty() && (h.lexical != 0.0 || h.semantic >= 0.4) {
            let folders = paths.entry(h.family.as_str()).or_insert_with(|| {
                families.push(h.family.as_str());
                HashSet::new()
            });
            folders.insert(normcase(dirname(&h.path)));
            if paths.len() >= 12 {
                break;
            }
        }
    }
    let mut candidates = Vec::new();
    if !paths.is_empty() {
        let params = vec!["?"; paths.len()].join(",");
        let mut stmt = db.prepare_cached(&format!(
            "SELECT f.* FROM files f WHERE family IN ({params}) LIMIT 100"
        ))?;
        let rows = stmt.query_map(params_from_iter(families), Hit::from_file)?;
        for row in rows {
            let h = row?;
            if is_data(&h.ext) && paths[h.family.as_str()].contains(&normcase(dirname(&h.path))) {
                candidates.push(h);
            }
        }
    }
    let words: Vec<_> = terms
        .iter()
        .filter(|s| s.chars().count() > 2 && !is_data(s))
        .map(|s| format!("\"{s}\""))
        .collect();
    if !words.is_empty() {
        let expr = format!("name:({})", words.join(" OR "));
        let mut stmt = db.prepare_cached(
            "SELECT f.* FROM names CROSS JOIN files f ON f.id=names.rowid
             WHERE names MATCH ? LIMIT 50",
        )?;
        for row in stmt.query_map([expr], Hit::from_file)? {
            let h = row?;
            if is_data(&h.ext) {
                candidates.push(h)
            }
        }
    }
    Ok(candidates)
}

struct Query<'a> {
    target: Terms<'a>,
    goal: Goal,
    forms: Variants<'a>,
    subjects: f64,
    lang: Option<&'static str>,
    identifiers: Vec<&'a str>,
    call: Option<Regex>,
    numbered: HashSet<(&'a str, &'a str)>,
    check_entry: bool,
    check_procedure: bool,
}

impl<'a> Query<'a> {
    fn new(q: &'a str, terms: &'a [String]) -> Result<Self> {
        let target: Terms<'_> = terms.iter().map(String::as_str).collect();
        let goal = purpose(q, &target);
        let mut subjects: Vec<_> = target
            .iter()
            .copied()
            .filter(|s| !GENERIC.split_ascii_whitespace().any(|t| t == *s))
            .collect();
        if subjects.is_empty() {
            subjects.extend(target.iter().copied())
        }
        let identifiers: Vec<_> = IDENTIFIER.find_iter(q).map(|m| m.as_str()).collect();
        let call = if identifiers.is_empty() {
            None
        } else {
            let names = identifiers
                .iter()
                .map(|s| regex::escape(s))
                .collect::<Vec<_>>()
                .join("|");
            Some(Regex::new(&format!(r"(?i)\b(?:{names})\s*\("))?)
        };
        let numbered = terms
            .windows(2)
            .filter_map(|w| {
                let next = w[1].as_str();
                let value = number(next).or_else(|| DIGIT.is_match(next).then_some(next))?;
                Some((w[0].as_str(), value))
            })
            .collect();
        let check_entry =
            goal == Goal::Source && (q.contains("command line") || any(&target, "cli flag flags"));
        let check_procedure =
            goal == Goal::Guide && any(&target, "instructions reproduce procedure steps");
        Ok(Self {
            goal,
            target,
            subjects: subjects.len() as f64,
            forms: variants(subjects),
            lang: language(q),
            identifiers,
            call,
            numbered,
            check_entry,
            check_procedure,
        })
    }

    fn linked(&self) -> bool {
        matches!(self.goal, Goal::Data | Goal::Source | Goal::Test)
    }

    fn matched<'s>(&self, words: impl Iterator<Item = &'s str>) -> Terms<'a> {
        words.filter_map(|w| self.forms.get(w).copied()).collect()
    }

    fn numbered_pair(&self, text: &str) -> bool {
        if self.numbered.is_empty() {
            return false;
        }
        let mut words = parts(text);
        let Some(mut last) = words.next() else {
            return false;
        };
        for word in words {
            if self.numbered.contains(&(last, word)) {
                return true;
            }
            last = word;
        }
        false
    }
}

#[derive(Default)]
struct Links {
    files: HashMap<String, i64>,
    anchors: HashMap<i64, usize>,
}

impl Links {
    fn record(&mut self, q: &Query<'_>, h: &Hit) {
        for link in LINK.captures_iter(&h.body) {
            let Some(path) = link_path(&h.path, &link[2]) else {
                continue;
            };
            if let Some(&id) = self.files.get(&path) {
                let n = q.matched(parts(&fold(&link[1]))).len();
                let best = self.anchors.entry(id).or_default();
                *best = (*best).max(n);
            }
        }
    }
}

#[derive(Default)]
struct Evidence<'a> {
    union: Terms<'a>,
    peak: usize,
    labels: Terms<'a>,
    semantic: f64,
    lexical: f64,
    symbol_hit: bool,
    numbered_heading: bool,
    entry_point: bool,
    procedural_heading: bool,
}

impl<'a> Evidence<'a> {
    fn record(&mut self, q: &Query<'a>, h: &Hit, inspect_declarations: bool, links: &mut Links) {
        self.semantic = self.semantic.max(h.semantic);
        self.lexical = self.lexical.max(h.lexical);
        let body = &h.body;
        if q.check_entry && !self.entry_point {
            self.entry_point = MAIN.is_match(body)
        }
        let matched = q.matched(h.body_terms.iter().map(String::as_str));
        if matched.is_empty() {
            return;
        }
        self.peak = self.peak.max(matched.len());
        self.union.extend(matched);
        if !q.identifiers.is_empty() && !self.symbol_hit {
            let folded = fold(body);
            self.symbol_hit = q.identifiers.iter().any(|w| folded.contains(w));
        }
        if q.linked() && h.ext == "md" && body.contains("](") {
            links.record(q, h);
        }
        if h.ext == "md" && body.contains('#') {
            for heading in HEADING.captures_iter(body) {
                let title = fold(&heading[1]);
                if q.check_procedure
                    && parts(&title).any(|w| {
                        matches!(
                            w,
                            "reproduce" | "procedure" | "instructions" | "steps" | "reproduction"
                        )
                    })
                {
                    self.procedural_heading = true;
                }
                self.labels.extend(q.matched(parts(&title)));
                self.numbered_heading |= q.numbered_pair(&title);
            }
        } else if inspect_declarations
            && h.kind == "code"
            && q.goal != Goal::Data
            && DECLARATIONS
                .split_ascii_whitespace()
                .any(|word| h.body_terms.contains(word))
        {
            for symbol in SYMBOL.captures_iter(body) {
                self.labels.extend(q.matched(parts(&fold(&symbol[1]))));
            }
        }
    }

    fn adjustment(
        &self,
        q: &Query<'a>,
        h: &Hit,
        rarity: &HashMap<&str, f64>,
        links: &Links,
    ) -> f64 {
        let stem = h
            .folded
            .rsplit_once('.')
            .map_or(h.folded.as_str(), |(s, _)| s);
        let mut title: Terms<'_> = parts(stem).collect();
        title.extend(h.name_terms.iter().map(String::as_str));
        title.remove(h.ext.as_str());
        let overlap = q.matched(title.iter().copied());
        let mut score = affinity(q.goal, h, &q.target);
        if q.goal == Goal::Data && is_data(&h.ext) {
            score += 0.35 * flag(!overlap.is_empty());
            score += 0.55
                * flag(
                    any(&title, "baseline initial original")
                        && any(&q.target, "baseline first initial original"),
                );
            score += 0.55 * flag(q.numbered_pair(&h.folded));
        }
        if self.entry_point {
            score += 0.45
        }
        if self.procedural_heading {
            score += 0.4
        }
        if !title.is_empty() && title.iter().all(|w| q.forms.contains_key(*w)) {
            score += 0.17
        }
        if self.numbered_heading {
            score += 0.9
        }
        if any(&title, SETUP) && any(&q.target, SETUP) {
            score += 0.35
        }
        if q.call.as_ref().is_some_and(|re| re.is_match(&h.body)) {
            score += 0.17
        }
        score += 0.4 * flag(q.lang == Some(h.ext.as_str())) + 0.65 * flag(self.symbol_hit);
        // A stable summation order prevents hash seeds from breaking ties.
        let mut concepts: Vec<_> = self.union.iter().copied().collect();
        concepts.sort_unstable();
        let rare = concepts.iter().map(|w| rarity[*w]).sum::<f64>();
        let n = q.subjects;
        score += 0.13 * self.union.len() as f64 / n + 0.23 * self.peak as f64 / n + 0.16 * rare / n;
        score += 0.33 * overlap.len() as f64 / (title.len().max(1) as f64).sqrt()
            + 0.38 * self.labels.len() as f64 / n.sqrt();
        score += 0.30 * (self.semantic - h.semantic) + 0.18 * (self.lexical - h.lexical);
        if q.linked() {
            score += 0.46 * links.anchors.get(&h.id).copied().unwrap_or(0).min(2) as f64;
        }
        score
    }
}

/// Aggregate every matching passage for the top 50 files. Count document
/// frequency once per file, without changing the winning display passage.
pub fn rerank(
    _db: &Connection,
    q: &str,
    terms: &[String],
    hits: &[Hit],
    ranked: &mut [Hit],
) -> Result<()> {
    if terms.is_empty() || ranked.len() < 2 || ranked.iter().take(5).any(media) {
        return Ok(());
    }
    let query = Query::new(q, terms)?;
    let mut links = Links::default();
    let mut docs = HashMap::<i64, Vec<&Hit>>::new();
    for h in ranked.iter().take(50).filter(|h| !media(h)) {
        if query.linked() {
            links.files.insert(normcase(&h.path), h.id);
        }
        docs.entry(h.id).or_default();
    }
    for h in hits {
        if let Some(rows) = docs.get_mut(&h.id) {
            rows.push(h);
        }
    }

    let mut stats = HashMap::new();
    let mut df = HashMap::new();
    for (position, file) in ranked.iter().take(50).filter(|h| !media(h)).enumerate() {
        let mut evidence = Evidence::default();
        for (idx, h) in docs[&file.id].iter().enumerate() {
            evidence.record(&query, h, position < 15 && idx < 4, &mut links);
        }
        for &w in &evidence.union {
            *df.entry(w).or_insert(0usize) += 1;
        }
        stats.insert(file.id, evidence);
    }
    let rarity: HashMap<_, _> = df
        .into_iter()
        .map(|(w, n)| (w, ((stats.len() + 1) as f64 / (n + 1) as f64).ln()))
        .collect();
    for h in ranked.iter_mut().take(50) {
        if let Some(evidence) = stats.get(&h.id) {
            h.score += evidence.adjustment(&query, h, &rarity, &links);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_data_and_supporting_passages() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            r"
            CREATE TABLE files(id INTEGER PRIMARY KEY,path,name,folded,kind,ext,family);
            CREATE VIRTUAL TABLE names USING fts5(name,path);
            INSERT INTO files VALUES
             (1,'C:\docs\coast.md','coast.md','coast.md','document','md','coast'),
             (2,'C:\docs\coast.csv','coast.csv','coast.csv','spreadsheet','csv','coast'),
             (3,'C:\else\coast.csv','coast.csv','coast.csv','spreadsheet','csv','coast'),
             (4,'C:\docs\trial.tsv','trial.tsv','trial.tsv','spreadsheet','tsv','trial');
            INSERT INTO names(rowid,name,path) SELECT id,name,path FROM files;",
        )?;
        let mut report = db.query_row("SELECT * FROM files WHERE id=1", [], Hit::from_file)?;
        report.lexical = 0.1;
        report.body = "preface".to_owned();
        report.body_terms.insert("preface".to_owned());
        let q = "trial two results";
        let terms = q.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let mut ranked = vec![report.clone()];
        ranked.extend(data_candidates(&db, q, &terms, &ranked)?);
        assert_eq!(ranked.iter().map(|h| h.id).collect::<Vec<_>>(), [1, 2, 4]);
        let mut hits = ranked.clone();
        report.body = "# Trial 2\n[Trial 2](coast.csv)".to_owned();
        report.body_terms = parts(&fold(&report.body)).map(str::to_owned).collect();
        hits.push(report);
        rerank(&db, q, &terms, &hits, &mut ranked)?;
        // Frozen beta scores. A later passage contributes heading and link
        // evidence, without replacing the passage selected for display.
        for (h, score) in ranked.iter().zip([1.6527219038438432, 1.99, 1.92]) {
            assert!((h.score - score).abs() < 1e-12);
        }
        assert_eq!(ranked[0].body, "preface");
        Ok(())
    }

    #[test]
    fn inflections_and_exact_terms() -> Result<()> {
        let words = "function write writing reader configuration readers"
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let q = Query::new(
            "function write writing reader configuration readers",
            &words,
        )?;
        assert_eq!(q.subjects, 5.0);
        assert_eq!(q.goal, Goal::Config);
        assert_eq!(q.forms["read"], "reader");
        assert_eq!(q.forms["readers"], "readers");
        assert_eq!(q.forms["write"], "write");
        assert_eq!(
            q.matched(parts("reader read reader config")),
            Terms::from(["reader", "configuration"])
        );
        Ok(())
    }

    #[test]
    fn tokens_and_identifiers() -> Result<()> {
        let words = "export trial two log_count"
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let q = Query::new("export trial two log_count", &words)?;
        assert!(q.numbered_pair("trial_2.xlsx"));
        assert!(!q.numbered_pair("trial_3.xlsx"));
        assert!(q.call.as_ref().unwrap().is_match("LOG_COUNT (data)"));
        assert_eq!(language("swift kotlin"), Some("swift"));
        assert!(MAIN.is_match("if __name__ == '__main__':"));
        assert_eq!(
            &SYMBOL.captures("pub fn print_count() -> u64").unwrap()[1],
            "print_count"
        );
        assert!(REPORT.is_match(r"C:\Analysis\report.md"));
        assert!(TOOL.is_match(r"D:\Utilities\Tool.rs"));
        assert!(TEST.is_match("pkg/tests/test_foo.py"));
        Ok(())
    }

    #[test]
    fn links_use_local_indexed_names_only() {
        let report = r"C:\work\Docs\notes.md";
        let link = LINK
            .captures("[Trial 2](../results/trial2.json#data)")
            .unwrap();
        assert_eq!(
            link_path(report, &link[2]),
            Some(r"c:\work\results\trial2.json".to_owned())
        );
        for s in [
            "http://example.com",
            r"C:\unrelated",
            r"\\host\share",
            "/foo",
        ] {
            assert!(link_path(report, s).is_none());
        }
    }
}
