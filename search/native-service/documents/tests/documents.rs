use shay_documents::{extract, passages};
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::Path,
};
use zip::{ZipWriter, write::SimpleFileOptions};

/// Create and remove a unique generated archive under the crate's build tree.
fn read(ext: &str, entries: &[(&str, &str)]) -> anyhow::Result<Vec<shay_documents::Passage>> {
    let work = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    fs::create_dir_all(&work)?;
    let path = work.join(format!(
        "fixture-{}-{}.{ext}",
        std::process::id(),
        std::thread::current().name().unwrap()
    ));
    let mut writer = ZipWriter::new(File::create_new(&path)?);
    for (key, content) in entries {
        writer.start_file(*key, SimpleFileOptions::default())?;
        writer.write_all(content.as_bytes())?;
    }
    drop(writer.finish()?);
    let result = extract(&path, &work);
    fs::remove_file(path)?;
    result
}

#[test]
fn docx_and_open_document() -> anyhow::Result<()> {
    let document = r#"<w:document xmlns:w="urn:word"><w:p><w:r><w:t>A &amp; </w:t><w:t>旅行</w:t></w:r></w:p><w:p><w:t>Annual report</w:t></w:p></w:document>"#;
    let text = "<body><h>Meeting</h><p>Annual <span>review</span> meeting</p></body>";
    assert_eq!(
        read(
            "docx",
            &[
                ("word/document.xml", document),
                ("word/_rels/document.xml.rels", "ignored")
            ]
        )?,
        [("A & 旅行\nAnnual report".into(), None)]
    );
    assert_eq!(
        read("odt", &[("content.xml", text)])?,
        [("Meeting\nAnnual review meeting".into(), None)]
    );
    for (ext, tag) in [("ods", "table"), ("odp", "page")] {
        let content = format!("<root><{tag}>{text}</{tag}><{tag}><p>Next</p></{tag}></root>");
        assert_eq!(
            read(ext, &[("content.xml", &content)])?,
            [
                ("Meeting\nAnnual review meeting".into(), Some(1)),
                ("Next".into(), Some(2))
            ]
        );
    }
    Ok(())
}

#[test]
fn numeric_order_and_cell_kinds() -> anyhow::Result<()> {
    let slide = "<sld><p><r><t>Sample</t></r></p></sld>";
    assert_eq!(
        read(
            "pptx",
            &[
                ("ppt/slides/slide10.xml", slide),
                ("ppt/slides/slide2.xml", slide),
                ("ppt/slides/notes.xml", "ignored")
            ]
        )?,
        [("Sample".into(), Some(2)), ("Sample".into(), Some(10))]
    );
    let shared = "<sst><si><r><t>Ra</t></r><r><t>tes</t></r></si></sst>";
    let sheet = r#"<sheet><row><c t="s"><v>0</v></c><c><v>98</v></c></row><row><c t="inlineStr"><is><t>new</t></is></c><c t="s"><v>44</v></c></row></sheet>"#;
    assert_eq!(
        read(
            "xlsx",
            &[
                ("xl/sharedStrings.xml", shared),
                ("xl/worksheets/sheet3.xml", sheet)
            ]
        )?,
        [("Rates\t98\nnew\t44".into(), Some(3))]
    );
    Ok(())
}

#[test]
fn refuses_dtd_and_spreadsheet_amplification() {
    let entity =
        r#"<!DOCTYPE a [<!ENTITY x SYSTEM "file:///missing">]><body><p><t>&x;</t></p></body>"#;
    assert!(read("docx", &[("word/document.xml", entity)]).is_err());
    let shared = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(1 << 18));
    let sheet = format!(
        "<sheet><row>{}</row></sheet>",
        r#"<c t="s"><v>0</v></c>"#.repeat(64)
    );
    assert!(
        read(
            "xlsx",
            &[
                ("xl/sharedStrings.xml", &shared),
                ("xl/worksheets/sheet1.xml", &sheet)
            ]
        )
        .unwrap_err()
        .to_string()
        .contains("text budget")
    );
}

#[test]
fn splits_on_characters_and_prefers_newline() {
    let a = "🚀".repeat(480);
    let b = "赤".repeat(700);
    let text = format!("  {a}\n   {b} Some more words for the final line \n");
    assert_eq!(
        passages(&text, Some(13)),
        [
            (a, Some(13)),
            (format!("{b} Some more words for the final line"), Some(13))
        ]
    );
    assert_eq!(
        passages(&"a".repeat(1201), None),
        [("a".repeat(1200), None), ("a".into(), None)]
    );
    assert_eq!(passages(&"a ".repeat(600), None).len(), 1);
    assert!(passages(" \n\t", None).is_empty());
}

#[test]
#[ignore = "run with verify.py and a staged beta to provide the generated fixture"]
fn beta_fixture() -> anyhow::Result<()> {
    let dir =
        std::path::PathBuf::from(env::var_os("SHAY_DOCUMENTS_TEST").expect("run via verify.py"));
    let expected: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("expected.json"))?)?;
    for (name, parts) in expected["files"].as_object().unwrap() {
        let path = dir.join(name);
        let actual = extract(&path, &dir)?;
        assert_eq!(&serde_json::to_value(&actual)?, parts, "{name}");
        println!("{name}: {} matching passages", actual.len());
    }
    let rgb = fs::read(dir.join("table.rgb"))?;
    let text = shay_documents::ocr(&rgb, 650, 250)?;
    assert_eq!(text, expected["ocr"]);
    assert!(text.contains("Skyline\tTotal"));
    assert!(
        extract(&dir.join("bad.pdf"), &dir)
            .unwrap_err()
            .to_string()
            .contains("header")
    );
    assert!(
        extract(&dir.join("truncated.pdf"), &dir)
            .unwrap_err()
            .to_string()
            .contains("Unreadable")
    );
    Ok(())
}

/// Page 1 has a text layer. Page 2 draws the letters as paths only, so the
/// correct result requires rendering through PDFium and running local OCR.
#[cfg(unix)]
#[test]
#[ignore = "requires packaged PDFium and system Tesseract with English data"]
fn packaged_pdf() -> anyhow::Result<()> {
    use std::fmt::Write;
    let app = std::path::PathBuf::from(env::var_os("SHAY_DOCUMENTS_APP").unwrap());
    let line = "A boarding pass for the morning shuttle to the airport";
    let draw = "5 w 2 J
        38 80 m 68 80 l 53 80 m 53 40 l S
        81 80 m 81 40 l S
        127 75 m 119 84 96 84 96 60 c 96 36 119 36 127 45 c S
        143 80 m 143 40 l 143 56 m 169 80 l 153 65 m 171 40 l S
        212 80 m 185 80 l 185 40 l 212 40 l 185 61 m 208 61 l S
        225 80 m 255 80 l 240 80 m 240 40 l S";
    let stream = |s: &str| format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len());
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 300 120] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>"
            .into(),
        "<< /Type /Page /Parent 2 0 R /Resources << >> /Contents 7 0 R >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        stream(&format!("BT /F1 10 Tf 15 60 Td ({line}) Tj ET")),
        stream(draw),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let count = objects.len() + 1;
    let mut xref = format!("xref\n0 {count}\n0000000000 65535 f \n");
    for (i, object) in objects.iter().enumerate() {
        writeln!(xref, "{:010} 00000 n ", pdf.len())?;
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1)?;
    }
    let start = pdf.len();
    writeln!(
        pdf,
        "{xref}trailer\n<< /Root 1 0 R /Size {count} >>\nstartxref\n{start}\n%%EOF"
    )?;
    let path = env::temp_dir().join(format!("shayfind-docs-{}.pdf", std::process::id()));
    fs::File::create_new(&path)?.write_all(pdf.as_bytes())?;
    let result = extract(&path, &app);
    fs::remove_file(path)?;
    assert_eq!(
        result?,
        [(line.to_owned(), Some(1)), ("TICKET".to_owned(), Some(2))]
    );
    println!("Matched searchable text, OCR-only text and page numbers");
    Ok(())
}
