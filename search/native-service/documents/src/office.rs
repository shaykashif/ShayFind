//! OOXML and OpenDocument text parts only. Never follow relationships, fetch
//! referenced resources, execute code, or extract an archive to disk.
use crate::{Passage, passages};
use anyhow::{Context, Result, ensure};
use roxmltree::{Document, Node, ParsingOptions};
use std::{fs::File, io::Read, path::Path};
use zip::ZipArchive;

const PART_LIMIT: usize = 32 << 20;
const PACKAGE_LIMIT: usize = 96 << 20;
const SHEET_CHARS: usize = 16 << 20;

struct Package {
    archive: ZipArchive<File>,
    remaining: usize,
}

impl Package {
    fn xml<T>(&mut self, name: &str, parse: impl FnOnce(Node<'_, '_>) -> Result<T>) -> Result<T> {
        let entry = self.archive.by_name(name)?;
        let size = usize::try_from(entry.size())?;
        ensure!(
            size <= self.remaining.min(PART_LIMIT),
            "Office XML exceeds the decompression budget"
        );
        let mut bytes = Vec::with_capacity(size);
        // The size from the directory is untrusted. Limit actual output too.
        entry.take(size as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() == size, "Incorrect Office XML length");
        self.remaining -= size;
        let xml = decode(bytes)?;
        let options = ParsingOptions {
            allow_dtd: false,
            nodes_limit: 2_000_000,
            ..Default::default()
        };
        let document = Document::parse_with_options(&xml, options)?;
        parse(document.root_element())
    }

    fn numbered(&self, prefix: &str) -> Result<Vec<(i64, String)>> {
        let mut files = Vec::new();
        for name in self.archive.file_names() {
            if let Some(digits) = name
                .strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(".xml"))
                && !digits.is_empty()
                && digits.bytes().all(|ch| ch.is_ascii_digit())
            {
                files.push((digits.parse()?, name.to_owned()));
            }
        }
        files.sort_unstable();
        Ok(files)
    }
}

fn decode(bytes: Vec<u8>) -> Result<String> {
    let (data, little) = if let Some(data) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (data, true)
    } else if let Some(data) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (data, false)
    } else if bytes.starts_with(b"<\0") || bytes.starts_with(b"\0<") {
        (&bytes[..], bytes[0] == b'<')
    } else {
        return Ok(String::from_utf8(bytes)?);
    };
    ensure!(data.len().is_multiple_of(2), "Truncated UTF-16 XML");
    let units = data.chunks_exact(2).map(|pair| {
        if little {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        }
    });
    Ok(char::decode_utf16(units).collect::<Result<String, _>>()?)
}

fn is(node: Node<'_, '_>, tag: &str) -> bool {
    node.is_element() && node.tag_name().name() == tag
}

fn strings(node: Node<'_, '_>) -> String {
    node.descendants()
        .skip(1)
        .filter(|n| is(*n, "t"))
        .filter_map(|n| n.text())
        .collect()
}

// The output limit also bounds expansion from malformed nested paragraphs.
fn paragraphs(section: Node<'_, '_>, odf: bool, remaining: &mut usize) -> Result<String> {
    let mut body = String::new();
    for (i, paragraph) in section
        .descendants()
        .filter(|n| is(*n, "p") || (odf && is(*n, "h")))
        .enumerate()
    {
        let text = if odf {
            paragraph
                .descendants()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect()
        } else {
            strings(paragraph)
        };
        *remaining = remaining
            .checked_sub(text.len() + 1)
            .context("Office text exceeds output budget")?;
        if i != 0 {
            body.push('\n');
        }
        body.push_str(&text);
    }
    Ok(body)
}

fn sheet(sheet: Node<'_, '_>, shared: &[(String, usize)], remaining: &mut usize) -> Result<String> {
    let mut output = String::new();
    for (i, row) in sheet.descendants().filter(|n| is(*n, "row")).enumerate() {
        if i != 0 {
            output.push('\n');
        }
        for (j, cell) in row.children().filter(|n| is(*n, "c")).enumerate() {
            if j != 0 {
                output.push('\t');
            }
            let raw = cell
                .children()
                .find(|n| is(*n, "v"))
                .and_then(|n| n.text())
                .unwrap_or_default();
            let inline;
            let (value, len) = match cell.attribute("t") {
                Some("inlineStr") => {
                    inline = strings(cell);
                    (inline.as_str(), inline.chars().count())
                }
                Some("s")
                    if raw.bytes().all(|c| c.is_ascii_digit())
                        && let Some((s, n)) = raw
                            .parse::<usize>()
                            .ok()
                            .and_then(|index| shared.get(index)) =>
                {
                    (s.as_str(), *n)
                }
                _ => (raw, raw.chars().count()),
            };
            // A short shared string reference can expand into an entire document.
            *remaining = remaining
                .checked_sub(len + 1)
                .context("Spreadsheet exceeds the text budget")?;
            output.push_str(value);
        }
    }
    Ok(output)
}

pub fn extract(path: &Path, extension: &str) -> Result<Vec<Passage>> {
    let mut package = Package {
        archive: ZipArchive::new(File::open(path)?)?,
        remaining: PACKAGE_LIMIT,
    };
    let mut output = Vec::new();
    let mut remaining = PACKAGE_LIMIT;
    match extension {
        "odt" | "ods" | "odp" => package.xml("content.xml", |body| {
            if extension == "odt" {
                output.extend(passages(&paragraphs(body, true, &mut remaining)?, None));
            } else {
                let name = if extension == "odp" { "page" } else { "table" };
                for (i, section) in body
                    .descendants()
                    .skip(1)
                    .filter(|n| is(*n, name))
                    .enumerate()
                {
                    output.extend(passages(
                        &paragraphs(section, true, &mut remaining)?,
                        Some(i as i64 + 1),
                    ));
                }
            }
            Ok(())
        })?,
        "xlsx" => {
            let mut remaining = SHEET_CHARS;
            let shared = if package
                .archive
                .index_for_name("xl/sharedStrings.xml")
                .is_some()
            {
                package.xml("xl/sharedStrings.xml", |root| {
                    Ok(root
                        .children()
                        .filter(|n| is(*n, "si"))
                        .map(|n| {
                            let s = strings(n);
                            let len = s.chars().count();
                            (s, len)
                        })
                        .collect::<Vec<_>>())
                })?
            } else {
                Vec::new()
            };
            for (number, file) in package.numbered("xl/worksheets/sheet")? {
                let body = package.xml(&file, |node| sheet(node, &shared, &mut remaining))?;
                output.extend(passages(&body, Some(number)));
            }
        }
        "docx" => {
            let body = package.xml("word/document.xml", |node| {
                paragraphs(node, false, &mut remaining)
            })?;
            output.extend(passages(&body, None));
        }
        "pptx" => {
            for (number, file) in package.numbered("ppt/slides/slide")? {
                let body = package.xml(&file, |node| paragraphs(node, false, &mut remaining))?;
                output.extend(passages(&body, Some(number)));
            }
        }
        _ => anyhow::bail!("Unsupported document extension"),
    }
    Ok(output)
}
