//! Plain-text worker for the ShayFind benchmark. The host must apply the
//! existing file policy and select only plain-text formats before calling.
//! Each request is one JSON path; reply with a JSON array, or null on error.
use std::fs::File;
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::path::Path;

#[path = "../text/word.rs"]
mod word;

const LIMIT: usize = 720;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

fn word_char(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    let point = u32::from(c);
    let i = word::RANGES.partition_point(|&(_, end)| end < point);
    word::RANGES
        .get(i)
        .is_some_and(|&(start, _)| start <= point)
}

// Match ingest.BOUNDARY without a regex engine in the text worker.
fn boundary(line: &str) -> bool {
    let line = line.trim_start_matches(whitespace);
    if line.starts_with('#') {
        let rest = line.trim_start_matches('#');
        return line.len() - rest.len() <= 6 && rest.starts_with(whitespace);
    }
    let mut rest = line;
    while let Some(suffix) = [
        "pub ", "public ", "private ", "static ", "async ", "export ",
    ]
    .iter()
    .find_map(|p| rest.strip_prefix(p))
    {
        rest = suffix;
    }
    if [
        "class",
        "def",
        "fn",
        "function",
        "struct",
        "impl",
        "enum",
        "interface",
        "trait",
    ]
    .iter()
    .any(|p| {
        rest.strip_prefix(p)
            .is_some_and(|s| s.starts_with(whitespace))
    }) {
        return true;
    }
    // A pair of words followed by an argument list, optionally opening a block.
    let first = line.trim_start_matches(word_char);
    if first.len() == line.len() || !first.starts_with([' ', '\t']) {
        return false;
    }
    let second = first.trim_start_matches([' ', '\t']);
    let args = second.trim_start_matches(word_char);
    if second.len() == args.len() || !args.starts_with('(') {
        return false;
    }
    let end = args.trim_end_matches(whitespace);
    let end = end
        .strip_suffix('{')
        .unwrap_or(end)
        .trim_end_matches(whitespace);
    end.ends_with(')') && !end.contains(';')
}

// Find a byte offset for str.rfind(" ", LIMIT/2, LIMIT), counting Unicode
// scalar values. Keep the breaking space on the next line as in ingest.split.
fn wrap(line: &str, chars: usize) -> (usize, usize) {
    if line.len() == chars {
        let cut = line[LIMIT / 2..LIMIT]
            .rfind(' ')
            .map_or(LIMIT, |i| LIMIT / 2 + i);
        return (cut, cut);
    }
    let mut space = None;
    for (i, (offset, c)) in line.char_indices().enumerate() {
        if i == LIMIT {
            return space.unwrap_or((offset, i));
        }
        if i >= LIMIT / 2 && c == ' ' {
            space = Some((offset, i));
        }
    }
    unreachable!("wrap is called only for lines longer than LIMIT");
}

fn emit(chunks: &mut Vec<String>, group: &str) {
    let chunk = group.trim_matches(whitespace);
    if !chunk.is_empty() {
        chunks.push(chunk.to_owned());
    }
}

pub fn split(body: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let (mut start, mut cursor, mut pending) = (0, 0, 0);
    while cursor < body.len() {
        let mut count = 0;
        let mut end = cursor;
        // str.splitlines(keepends=True) accepts more than LF and CRLF.
        for c in body[cursor..].chars() {
            end += c.len_utf8();
            count += 1;
            if matches!(c, '\n'..='\r' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}') {
                if c == '\r' && body[end..].starts_with('\n') {
                    end += 1;
                    count += 1;
                }
                break;
            }
        }
        if pending > 0
            && (pending + count > LIMIT || (pending > 150 && boundary(&body[cursor..end])))
        {
            emit(&mut chunks, &body[start..cursor]);
            start = cursor;
            pending = 0;
        }
        while count > LIMIT {
            let (bytes, chars) = wrap(&body[start..end], count);
            // Forced long-line cuts intentionally preserve whitespace.
            chunks.push(body[start..start + bytes].to_owned());
            start += bytes;
            count -= chars;
        }
        pending += count;
        cursor = end;
    }
    emit(&mut chunks, &body[start..]);
    chunks
}

pub fn decode(data: &[u8]) -> Vec<String> {
    if data.starts_with(b"\xff\xfe") || data.starts_with(b"\xfe\xff") {
        let unit = if data[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let units = data[2..]
            .chunks_exact(2)
            .map(|pair| unit([pair[0], pair[1]]));
        let mut body: String = char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
        // Python replaces an incomplete surrogate pair and its dangling
        // final byte together, otherwise an odd final byte has its own U+FFFD.
        let n = data.len();
        if n % 2 == 1 && !matches!(unit([data[n - 3], data[n - 2]]), 0xd800..=0xdbff) {
            body.push(char::REPLACEMENT_CHARACTER);
        }
        split(&body)
    } else if data.contains(&0) {
        Vec::new()
    } else {
        split(&String::from_utf8_lossy(
            data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data),
        ))
    }
}

pub fn read_chunks(path: &Path) -> io::Result<Vec<String>> {
    if !path.is_absolute() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut data = Vec::with_capacity(8192);
    File::open(path)?.take(MAX_BYTES).read_to_end(&mut data)?;
    Ok(decode(&data))
}

fn main() -> io::Result<()> {
    let mut output = BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let chunks = serde_json::from_str::<String>(&line?)
            .ok()
            .and_then(|path| read_chunks(Path::new(&path)).ok());
        serde_json::to_writer(&mut output, &chunks)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_boundaries() {
        for line in [
            "  ## title",
            "async def f",
            "pub static impl T",
            "int\tadd() {\r\n",
            "文字 名前(値)",
            "interface\n",
        ] {
            assert!(boundary(line), "{line:?}");
        }
        for line in [
            "####### h",
            "pub  fn f",
            "foo test();",
            "int f(a;b)",
            "e\u{301} f()",
            "hello there",
            "class",
        ] {
            assert!(!boundary(line), "{line:?}");
        }
    }
    #[test]
    fn wrapping_and_trimming() {
        let chars = "🚲".repeat(360);
        assert_eq!(split(&format!("{chars} {chars}")), [chars.clone(), chars]);
        assert_eq!(
            split(&format!("{}# x", " ".repeat(720))),
            [" ".repeat(719), "# x".to_owned()]
        );
        assert_eq!(
            split(&format!("{}\u{2028}class Z", "a".repeat(150))),
            ["a".repeat(150), "class Z".to_owned()]
        );
        assert_eq!(split(&format!("{}\r\n# x", "a".repeat(148))).len(), 1);
        assert_eq!(split("\x1c x\x1f"), ["x"]);
    }
    #[test]
    fn byte_decoding() {
        assert_eq!(decode(b"\xff\xfeA\x00\x00\xd8\x00"), ["A�"]);
        assert_eq!(decode(b"\xfe\xff\x00A\x00"), ["A�"]);
        assert_eq!(decode(b"\xef\xbb\xbfA\xff"), ["A�"]);
        assert!(decode(b"A\0B").is_empty());
    }
}
