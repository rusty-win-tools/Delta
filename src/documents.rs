use crate::text::{self, TextView};
use anyhow::{Context, Result, ensure};
use roxmltree::{Document, ParsingOptions};
use std::{
    io::{Cursor, Read},
    path::Path,
};

const XML_LIMIT: u64 = 12 * 1024 * 1024;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const WORD_STRICT: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Word,
    OpenDocument,
}

pub fn format(path: &Path) -> Option<Format> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "docx" | "docm" => Some(Format::Word),
        "odt" => Some(Format::OpenDocument),
        _ => None,
    }
}

// Only the document part is read, in memory. Neither package paths nor
// relationships in the XML are ever resolved against the file system.
fn extract(data: &[u8], format: Format) -> Result<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data))
        .context("This document is not a readable ZIP package.")?;
    let part = match format {
        Format::Word => "word/document.xml",
        Format::OpenDocument => "content.xml",
    };
    let entry = archive
        .by_name(part)
        .with_context(|| format!("Missing document body: {part}"))?;
    ensure!(entry.size() <= XML_LIMIT, "Document body exceeds 12 MiB.");
    let mut xml = String::new();
    entry.take(XML_LIMIT + 1).read_to_string(&mut xml)?;
    ensure!(
        xml.len() as u64 <= XML_LIMIT,
        "Document body exceeds 12 MiB."
    );
    let xml = Document::parse_with_options(
        &xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 300_000,
        },
    )?;
    let body = xml
        .descendants()
        .find(|n| match format {
            Format::Word => n.has_tag_name((WORD, "body")) || n.has_tag_name((WORD_STRICT, "body")),
            Format::OpenDocument => n.has_tag_name((OFFICE, "text")),
        })
        .context("Missing document text body.")?;
    let mut text = String::new();
    let mut paragraphs = 0;
    let mut stack = vec![(body, true)];
    while let Some((node, entering)) = stack.pop() {
        if entering && node.is_element() {
            stack.push((node, false));
            stack.extend(node.children().rev().map(|child| (child, true)));
        }
        let tag = node.tag_name();
        if format == Format::Word && matches!(tag.namespace(), Some(WORD | WORD_STRICT)) {
            match (tag.name(), entering) {
                ("t", true) => text.push_str(node.text().unwrap_or_default()),
                ("tab", true) => text.push('\t'),
                ("br" | "cr", true) | ("p", false) => text.push('\n'),
                _ => {}
            }
        } else if format == Format::OpenDocument {
            if tag.namespace() == Some(TEXT) {
                match (tag.name(), entering) {
                    ("p" | "h", true) => paragraphs += 1,
                    ("p" | "h", false) => {
                        paragraphs -= 1;
                        text.push('\n');
                    }
                    ("tab", true) => text.push('\t'),
                    ("line-break", true) => text.push('\n'),
                    ("s", true) => {
                        let count: usize = node.attribute((TEXT, "c")).unwrap_or("1").parse()?;
                        ensure!(count <= 4096, "Excessive whitespace in ODT.");
                        text.extend(std::iter::repeat_n(' ', count));
                    }
                    _ => {}
                }
            } else if entering && node.is_text() && paragraphs > 0 {
                text.push_str(node.text().unwrap_or_default());
            }
        }
        ensure!(
            text.len() <= text::TEXT_LIMIT,
            "Extracted text exceeds 4 MiB."
        );
    }
    Ok(text)
}

pub fn compare(formats: [Option<Format>; 2], bytes: [&[u8]; 2]) -> Result<TextView> {
    let read = |i: usize| match formats[i] {
        Some(kind) => extract(bytes[i], kind),
        None => text::decode(bytes[i]).context("The other file is not Unicode text."),
    };
    TextView::new(
        [read(0)?, read(1)?],
        "Document body · formatting excluded".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package(path: &Path, part: &str, xml: &str) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(fs::File::create_new(path)?);
        zip.start_file(part, SimpleFileOptions::default())?;
        zip.write_all(xml.as_bytes())?;
        zip.finish()?;
        Ok(fs::read(path)?)
    }

    #[test]
    fn reads_real_word_and_odt_packages_including_runs_and_entities() -> Result<()> {
        let temp = crate::fixture()?;
        let word = package(
            &temp.path().join("letter.docx"),
            "word/document.xml",
            &format!(
                r#"<w:document xmlns:w="{WORD}"><w:body><w:p><w:r><w:t>A &amp; B</w:t><w:tab/></w:r><w:r><w:t>net</w:t></w:r></w:p><w:p><w:r><w:t>50</w:t></w:r></w:p></w:body></w:document>"#
            ),
        )?;
        let odt = package(
            &temp.path().join("letter.odt"),
            "content.xml",
            &format!(
                r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}"><o:body><o:text><t:p>A &amp; B<t:tab/><t:span>net</t:span></t:p><t:p>60</t:p></o:text></o:body></o:document-content>"#
            ),
        )?;
        assert_eq!(extract(&word, Format::Word)?, "A & B\tnet\n50\n");
        assert_eq!(extract(&odt, Format::OpenDocument)?, "A & B\tnet\n60\n");
        Ok(())
    }
}
